-- A run is one conductor invocation on a ticket. A job is one piece of work
-- the run started through the job runner. A job's row is written before the
-- runner is asked to start it: `key` names the attempt to the runner, and
-- `handle` is empty until the runner's name for the job is known.
CREATE TABLE runs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    host       TEXT    NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER,
    outcome    TEXT
) STRICT;

CREATE INDEX runs_ticket ON runs (ticket_id);

CREATE TABLE jobs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id     INTEGER NOT NULL REFERENCES runs (id),
    kind       TEXT    NOT NULL,
    key        TEXT    NOT NULL UNIQUE,
    handle     TEXT,
    state      TEXT,
    log        TEXT,
    tokens     INTEGER,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER
) STRICT;

CREATE INDEX jobs_run ON jobs (run_id);
