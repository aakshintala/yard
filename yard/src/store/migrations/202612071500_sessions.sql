-- Sessions, and the write log their prompts read from
-- (`docs/design/roles.md`, section 10; ticket R15).
--
-- A session is a role's memory of one subject: one harness conversation
-- that every activation on that subject resumes. `key` names the subject
-- by the table of section 10: `ticket:<id>` for any subject with a ticket,
-- `topic:<root>` or `post:<id>` for a topic or post with none (one subject:
-- a topic's root is both), `dm:<role>` for the standing topic, and
-- `activation:<id>` for a subject that is its own session (each firing of a
-- commitment or `wake_on` match with no ticket, each `improve` run). `job`
-- is the handle of the harness conversation, NULL before the first
-- activation and after `yard session reset`. `fixed_hash` is the stable
-- part the session last saw; `shown_seq` the `writes` sequence number its
-- last prompt read the store at.
CREATE TABLE sessions (
    id            INTEGER PRIMARY KEY,
    role          TEXT    NOT NULL,
    kind          TEXT    NOT NULL
                  CHECK (kind IN ('ticket', 'topic', 'post', 'dm', 'due', 'improve')),
    key           TEXT    NOT NULL,
    job           TEXT,
    fixed_hash    TEXT,
    shown_seq     INTEGER,
    last_ended_at INTEGER,
    compactions   INTEGER NOT NULL DEFAULT 0,
    reset_at      INTEGER,
    reset_by      TEXT,
    reset_why     TEXT,
    created_at    INTEGER NOT NULL,
    UNIQUE (role, key)
) STRICT;

ALTER TABLE activations ADD COLUMN session_id INTEGER REFERENCES sessions (id);
CREATE INDEX activations_session ON activations (session_id, id);

-- One row per write a prompt reports, in the order the store took them:
-- `seq` is the sequence number a prompt reads the store at. `kind` is the
-- table (`post`, `decision`, `journal`, `commitment`, `lesson`) and `ref`
-- its row; `op` is `new`, or `done`, `dropped` or `retired` for a closing
-- update; `activation` the activation whose token made the write, or NULL.
-- Filled by the triggers below, so no write path can leave one out.
CREATE TABLE writes (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    kind       TEXT    NOT NULL
               CHECK (kind IN ('post', 'decision', 'journal', 'commitment', 'lesson')),
    ref        INTEGER NOT NULL,
    op         TEXT    NOT NULL CHECK (op IN ('new', 'done', 'dropped', 'retired')),
    activation INTEGER,
    at         INTEGER NOT NULL
) STRICT;
CREATE INDEX writes_activation ON writes (activation, seq);
CREATE INDEX writes_ref ON writes (kind, ref);

-- What the store held before: every record, oldest first, so a full brief's
-- headlines and `yard read --by` reach back past this migration.
INSERT INTO writes (kind, ref, op, activation, at)
SELECT kind, ref, op, activation, at FROM (
    SELECT 'post' AS kind, id AS ref, 'new' AS op, activation, at FROM posts
    UNION ALL
    SELECT 'decision', id, 'new', activation, at FROM decisions
    UNION ALL
    SELECT 'journal', id, 'new', activation, at FROM journal
    UNION ALL
    SELECT 'commitment', id, 'new', activation, created_at FROM commitments
    UNION ALL
    SELECT 'commitment', id, state, closed_activation, closed_at FROM commitments
    WHERE state IN ('done', 'dropped') AND closed_at IS NOT NULL
    UNION ALL
    SELECT 'lesson', id, 'new', activation, created_at FROM lessons
    UNION ALL
    SELECT 'lesson', id, 'retired', retired_activation, retired_at FROM lessons
    WHERE retired_at IS NOT NULL
)
ORDER BY at, kind, ref;

CREATE TRIGGER writes_post AFTER INSERT ON posts BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('post', NEW.id, 'new', NEW.activation, NEW.at);
END;
CREATE TRIGGER writes_decision AFTER INSERT ON decisions BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('decision', NEW.id, 'new', NEW.activation, NEW.at);
END;
CREATE TRIGGER writes_journal AFTER INSERT ON journal BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('journal', NEW.id, 'new', NEW.activation, NEW.at);
END;
CREATE TRIGGER writes_commitment AFTER INSERT ON commitments BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('commitment', NEW.id, 'new', NEW.activation, NEW.created_at);
END;
CREATE TRIGGER writes_commitment_closed AFTER UPDATE OF state ON commitments
WHEN NEW.state IN ('done', 'dropped') AND OLD.state NOT IN ('done', 'dropped') BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('commitment', NEW.id, NEW.state, NEW.closed_activation,
            COALESCE(NEW.closed_at, 0));
END;
CREATE TRIGGER writes_lesson AFTER INSERT ON lessons BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('lesson', NEW.id, 'new', NEW.activation, NEW.created_at);
END;
CREATE TRIGGER writes_lesson_retired AFTER UPDATE OF retired_at ON lessons
WHEN OLD.retired_at IS NULL AND NEW.retired_at IS NOT NULL BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('lesson', NEW.id, 'retired', NEW.retired_activation, NEW.retired_at);
END;

-- Every activation so far gets its session by the same table. Each
-- ticketless post or topic subject is keyed by its first activation's
-- kind, so a post and the topic it opened share one session.
CREATE TEMP TABLE session_keys AS
SELECT id, role, queued_at, ended_at, started_at, handle, stable_hash, subject_kind, subject_id,
       CASE WHEN ticket IS NOT NULL THEN 'ticket:' || ticket
            WHEN subject_kind IN ('post', 'topic') THEN 'pt:' || subject_id
            ELSE 'activation:' || id END AS grp
FROM activations;

INSERT INTO sessions (role, kind, key, job, fixed_hash, last_ended_at, created_at)
SELECT first.role,
       CASE WHEN first.grp LIKE 'ticket:%' THEN 'ticket'
            WHEN first.grp LIKE 'pt:%' THEN first.subject_kind
            WHEN first.subject_kind = 'improve' THEN 'improve'
            ELSE 'due' END,
       CASE WHEN first.grp LIKE 'pt:%' THEN first.subject_kind || ':' || first.subject_id
            ELSE first.grp END,
       (SELECT handle FROM session_keys AS n
        WHERE n.role = first.role AND n.grp = first.grp ORDER BY n.id DESC LIMIT 1),
       (SELECT stable_hash FROM session_keys AS n
        WHERE n.role = first.role AND n.grp = first.grp ORDER BY n.id DESC LIMIT 1),
       (SELECT MAX(ended_at) FROM session_keys AS n
        WHERE n.role = first.role AND n.grp = first.grp),
       first.queued_at
FROM session_keys AS first
WHERE first.id = (SELECT MIN(id) FROM session_keys AS m
                  WHERE m.role = first.role AND m.grp = first.grp);

UPDATE activations SET session_id = (
    SELECT s.id FROM session_keys AS k
    JOIN session_keys AS first
      ON first.role = k.role AND first.grp = k.grp
     AND first.id = (SELECT MIN(id) FROM session_keys AS m
                     WHERE m.role = k.role AND m.grp = k.grp)
    JOIN sessions AS s
      ON s.role = k.role
     AND s.key = CASE WHEN k.grp LIKE 'pt:%' THEN first.subject_kind || ':' || first.subject_id
                      ELSE k.grp END
    WHERE k.id = activations.id
);

-- A session that ran before has read the store up to its last start.
UPDATE sessions SET shown_seq = (
    SELECT MAX(seq) FROM writes
    WHERE at <= (SELECT MAX(started_at) FROM activations WHERE session_id = sessions.id)
);

DROP TABLE session_keys;
