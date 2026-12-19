-- t-1114: an activation yardd finds still running when it starts, whose
-- job its restart cut off (`exit` is `lost`), ends `interrupted`
-- (roles.md, How an activation ends; D-1114-1). The end_reason CHECK
-- changes, which SQLite cannot alter: the table is rebuilt, keeping every
-- row, id and column.
--
-- Many tables refer to `activations`: the checks on those references wait
-- for the commit, by which time the new table holds every id again.
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE activations_aside AS SELECT * FROM activations;

DROP TABLE activations;

CREATE TABLE activations (
    id                 INTEGER PRIMARY KEY,
    role               TEXT    NOT NULL,
    subject_kind       TEXT    NOT NULL CHECK (subject_kind IN ('topic', 'post', 'park', 'due', 'improve')),
    subject_id         TEXT,
    ticket             INTEGER REFERENCES tickets (id),
    resumes            INTEGER REFERENCES activations (id),
    resumed            INTEGER NOT NULL DEFAULT 0 CHECK (resumed IN (0, 1)),
    state              TEXT    NOT NULL CHECK (state IN ('queued', 'running', 'ended')),
    end_reason         TEXT    CHECK (end_reason IN ('settled', 'waiting', 'unsettled', 'timeout', 'failed', 'stopped', 'compacted', 'interrupted')),
    key                TEXT    UNIQUE,
    handle             TEXT,
    model              TEXT,
    family             TEXT,
    brief_bytes        INTEGER,
    stable_bytes       INTEGER,
    stable_hash        TEXT,
    lessons_applied    TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(lessons_applied)),
    lessons_left_out   TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(lessons_left_out)),
    seen_at            INTEGER,
    queued_at          INTEGER NOT NULL,
    started_at         INTEGER,
    ended_at           INTEGER,
    tokens_in          INTEGER,
    cache_read         INTEGER,
    cache_write        INTEGER,
    tokens_out         INTEGER,
    wall_ms            INTEGER,
    log                TEXT,
    tokens             INTEGER,
    usage_unknown      INTEGER NOT NULL DEFAULT 0 CHECK (usage_unknown IN (0, 1)),
    retry_of           INTEGER REFERENCES activations (id),
    again              INTEGER NOT NULL DEFAULT 0 CHECK (again IN (0, 1)),
    uncapped           INTEGER NOT NULL DEFAULT 0 CHECK (uncapped IN (0, 1)),
    started_by         TEXT    NOT NULL DEFAULT 'yardd',
    stop_requested_at  INTEGER, cost_usd REAL, cost_per_session INTEGER CHECK (cost_per_session IN (0, 1)), session_id INTEGER REFERENCES sessions (id), standup INTEGER REFERENCES standups(id), permissions_refused INTEGER NOT NULL DEFAULT 0, last_context INTEGER,
    CHECK ((state = 'ended') = (end_reason IS NOT NULL))
) STRICT;

INSERT INTO activations SELECT * FROM activations_aside;

DROP TABLE activations_aside;

CREATE INDEX activations_role_state ON activations (role, state);
CREATE INDEX activations_subject ON activations (role, subject_kind, subject_id);
CREATE INDEX activations_ticket ON activations (ticket);
CREATE INDEX activations_session ON activations (session_id, id);
