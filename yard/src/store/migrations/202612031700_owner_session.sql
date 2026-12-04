-- An owner answer recorded from a role's session: decision kind
-- `owner_session` (`docs/design/identities.md`, section 4a). Its subject is a
-- ticket or a board topic, so `ticket_id` may be null when `topic` is set; `n`
-- counts per ticket, or per topic for a decision with no ticket. It carries
-- the role that recorded it, when the owner said it, whether the record that
-- wrote it unparked its ticket, and its retraction. SQLite cannot change a
-- CHECK or a key, so the table is rebuilt with a rowid.
CREATE TABLE decisions_new (
    id           INTEGER PRIMARY KEY,
    ticket_id    INTEGER REFERENCES tickets (id),
    topic        INTEGER REFERENCES posts (id),
    n            INTEGER NOT NULL,
    kind         TEXT    NOT NULL
                 CHECK (kind IN ('owner', 'team', 'role', 'owner_session')),
    text         TEXT    NOT NULL,
    doc          TEXT,
    ratified_by  TEXT,
    at           INTEGER NOT NULL,
    decided_by   TEXT,
    ratified_at  INTEGER,
    after_seq    INTEGER,
    recorded_by  TEXT,
    said_at      INTEGER,
    unparked     INTEGER NOT NULL DEFAULT 0,
    retracted_at INTEGER,
    retracted_by TEXT,
    CHECK (ticket_id IS NOT NULL OR topic IS NOT NULL),
    CHECK ((kind = 'owner_session') = (recorded_by IS NOT NULL AND said_at IS NOT NULL))
) STRICT;
INSERT INTO decisions_new
    (ticket_id, n, kind, text, doc, ratified_by, at, decided_by, ratified_at, after_seq)
SELECT ticket_id, n, kind, text, doc, ratified_by, at, decided_by, ratified_at, after_seq
FROM decisions ORDER BY ticket_id, n;
DROP TABLE decisions;
ALTER TABLE decisions_new RENAME TO decisions;
CREATE UNIQUE INDEX decisions_ticket_n ON decisions (ticket_id, n) WHERE ticket_id IS NOT NULL;
CREATE UNIQUE INDEX decisions_topic_n ON decisions (topic, n) WHERE ticket_id IS NULL;
