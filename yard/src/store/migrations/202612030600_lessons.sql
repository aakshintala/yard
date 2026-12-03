-- Lessons, misses and session usage (docs/design/roles.md, sections 2c, 9
-- and 6).
--
-- A lesson is one short operational fact a role learned. It is never
-- edited: `--replaces` and `rescope` write a new row and retire the old one.
-- `evidence` is `P-<id>`, `E-<seq>` or `M-<id>`; `retired_evidence` is the
-- one `yard lesson retire --evidence` names.
CREATE TABLE lessons (
    id                      INTEGER PRIMARY KEY,
    role                    TEXT    NOT NULL,
    kind                    TEXT    NOT NULL CHECK (kind IN ('command', 'quirk', 'fact')),
    text                    TEXT    NOT NULL CHECK (length(CAST(text AS BLOB)) <= 400),
    evidence                TEXT    NOT NULL,
    created_at              INTEGER NOT NULL,
    created_by              TEXT    NOT NULL,
    activation              INTEGER,
    last_applied_at         INTEGER,
    last_applied_activation INTEGER,
    replaces                INTEGER REFERENCES lessons (id),
    retired_at              INTEGER,
    retired_by              TEXT,
    retired_why             TEXT,
    retired_evidence        TEXT
) STRICT;

CREATE INDEX lessons_role ON lessons (role, retired_at);

-- One row per scope, written with the lesson and never changed.
CREATE TABLE lesson_scopes (
    lesson INTEGER NOT NULL REFERENCES lessons (id),
    scope  TEXT    NOT NULL,
    PRIMARY KEY (lesson, scope)
) STRICT;

-- A post marked as missing context or a commitment (`yard miss`).
CREATE TABLE misses (
    id      INTEGER PRIMARY KEY,
    post_id INTEGER NOT NULL REFERENCES posts (id),
    kind    TEXT    NOT NULL CHECK (kind IN ('context', 'commitment')),
    by      TEXT    NOT NULL,
    why     TEXT    NOT NULL,
    at      INTEGER NOT NULL
) STRICT;

-- A long session's usage for one day, measured from its transcript and
-- recorded with `yard session record`. Recording a day again replaces it.
CREATE TABLE session_days (
    role        TEXT    NOT NULL,
    day         TEXT    NOT NULL CHECK (date(day) IS day),
    tokens_in   INTEGER NOT NULL CHECK (tokens_in >= 0),
    cache_read  INTEGER NOT NULL CHECK (cache_read >= 0),
    cache_write INTEGER NOT NULL CHECK (cache_write >= 0),
    tokens_out  INTEGER NOT NULL CHECK (tokens_out >= 0),
    wall_ms     INTEGER NOT NULL CHECK (wall_ms >= 0),
    turns       INTEGER NOT NULL CHECK (turns >= 0),
    recorded_by TEXT    NOT NULL,
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY (role, day)
) STRICT;
