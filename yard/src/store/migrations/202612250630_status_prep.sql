-- t-1772: the run a role gets before its repo's status note
-- (docs/design/roles.md, section 3, "The status note").
--
-- One row per preparation run: `note` is the note queued when it ended, null
-- until then. An ended run whose `note` is null gets its note at the next
-- activations tick.
CREATE TABLE status_preps (
    id    INTEGER PRIMARY KEY,
    repo  TEXT    NOT NULL,
    role  TEXT    NOT NULL,
    by    TEXT    NOT NULL,
    at    INTEGER NOT NULL,
    note  INTEGER REFERENCES status_notes (id)
) STRICT;
CREATE INDEX status_preps_open ON status_preps (repo) WHERE note IS NULL;

-- The subject_kind CHECK gains 'status_prep', which SQLite cannot alter: the
-- table is made again with its rows, ids and references.
PRAGMA defer_foreign_keys = ON;
CREATE TEMP TABLE activations_aside AS SELECT * FROM activations;
DROP TABLE activations;
CREATE TABLE activations (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    subject_kind TEXT NOT NULL CHECK (subject_kind IN ('topic', 'post', 'park', 'due', 'improve', 'status', 'alerts', 'status_prep')),
    subject_id TEXT,
    ticket INTEGER REFERENCES tickets(id),
    resumes INTEGER REFERENCES activations(id),
    resumed INTEGER NOT NULL DEFAULT 0 CHECK (resumed IN (0, 1)),
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'ended')),
    end_reason TEXT CHECK (end_reason IN ('settled', 'waiting', 'unsettled', 'timeout', 'failed', 'stopped', 'compacted', 'interrupted')),
    key TEXT UNIQUE,
    handle TEXT,
    model TEXT,
    family TEXT,
    brief_bytes INTEGER,
    stable_bytes INTEGER,
    stable_hash TEXT,
    lessons_applied TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(lessons_applied)),
    lessons_left_out TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(lessons_left_out)),
    seen_at INTEGER,
    queued_at INTEGER NOT NULL,
    started_at INTEGER,
    ended_at INTEGER,
    tokens_in INTEGER,
    cache_read INTEGER,
    cache_write INTEGER,
    tokens_out INTEGER,
    wall_ms INTEGER,
    log TEXT,
    tokens INTEGER,
    usage_unknown INTEGER NOT NULL DEFAULT 0 CHECK (usage_unknown IN (0, 1)),
    retry_of INTEGER REFERENCES activations(id),
    again INTEGER NOT NULL DEFAULT 0 CHECK (again IN (0, 1)),
    uncapped INTEGER NOT NULL DEFAULT 0 CHECK (uncapped IN (0, 1)),
    started_by TEXT NOT NULL DEFAULT 'yardd',
    stop_requested_at INTEGER,
    cost_usd REAL,
    cost_per_session INTEGER CHECK (cost_per_session IN (0, 1)),
    session_id INTEGER REFERENCES sessions(id),
    standup INTEGER REFERENCES standups(id),
    last_context INTEGER,
    pass_post INTEGER,
    wait_ticket INTEGER,
    wait_why TEXT,
    declared TEXT CHECK (declared IN ('settled', 'waiting')),
    declared_on TEXT,
    declared_why TEXT,
    declared_at INTEGER,
    call1_input INTEGER,
    call1_cache_write INTEGER,
    call1_cache_read INTEGER,
    for_kept INTEGER NOT NULL DEFAULT 0 CHECK (for_kept IN (0, 1)),
    prompt_cache TEXT CHECK (prompt_cache IS NULL OR prompt_cache IN ('5m', '1h')),
    owner_caused INTEGER NOT NULL DEFAULT 0 CHECK (owner_caused IN (0, 1)),
    owner_again INTEGER NOT NULL DEFAULT 0 CHECK (owner_again IN (0, 1)),
    CHECK ((state = 'ended') = (end_reason IS NOT NULL))
) STRICT;
INSERT INTO activations SELECT * FROM activations_aside;
DROP TABLE activations_aside;
CREATE INDEX activations_role_state ON activations(role, state);
CREATE INDEX activations_subject ON activations(role, subject_kind, subject_id);
CREATE INDEX activations_ticket ON activations(ticket);
CREATE INDEX activations_session ON activations(session_id, id);
CREATE INDEX activations_wait_ticket ON activations(wait_ticket) WHERE wait_ticket IS NOT NULL;
CREATE INDEX activations_role_ended ON activations(role, ended_at) WHERE state = 'ended';
CREATE INDEX activations_role_queued ON activations(role, queued_at) WHERE state = 'queued';

-- The newest event when a question or a commitment was written, so that
-- whether it was made after a park's release is told by write order, not by
-- the millisecond. A row written before this table has none and is ordered
-- by its time.
CREATE TABLE wait_sequences (
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'commitment')),
    ref       INTEGER NOT NULL,
    after_seq INTEGER NOT NULL,
    PRIMARY KEY (kind, ref)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER wait_sequences_question AFTER INSERT ON posts
WHEN NEW.kind = 'question' BEGIN
    INSERT INTO wait_sequences (kind, ref, after_seq)
    SELECT 'question', NEW.id, COALESCE(MAX(seq), 0) FROM events;
END;
CREATE TRIGGER wait_sequences_commitment AFTER INSERT ON commitments BEGIN
    INSERT INTO wait_sequences (kind, ref, after_seq)
    SELECT 'commitment', NEW.id, COALESCE(MAX(seq), 0) FROM events;
END;
