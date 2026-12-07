-- The session log (docs/design/harness.md, section 3): one row per run of a
-- session, and its events in order, with secrets removed on the host that
-- ran it. `job` is the job's key, which a worker's `log.append` names.
-- `events` is how many events were stored, so the number the next batch
-- must start at; it stays when the events are deleted by age. `pruned_at`
-- is when they were.
CREATE TABLE session_runs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    job        TEXT    NOT NULL UNIQUE,
    session_id TEXT,
    ticket     INTEGER,
    role       TEXT,
    kind       TEXT    NOT NULL,
    side       TEXT,
    outside    INTEGER NOT NULL DEFAULT 0,
    harness    TEXT,
    model      TEXT,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER,
    removed    INTEGER NOT NULL DEFAULT 0,
    events     INTEGER NOT NULL DEFAULT 0,
    pruned_at  INTEGER
) STRICT;

CREATE INDEX session_runs_ticket ON session_runs (ticket);

-- `text` is what the event says (a tool's input for a `tool`); `meta` the
-- rest, as JSON: a tool's name, the first lines of its result, whether it
-- failed, the bytes left out, the removals.
CREATE TABLE session_events (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    run  INTEGER NOT NULL REFERENCES session_runs (id),
    n    INTEGER NOT NULL,
    at   INTEGER NOT NULL,
    kind TEXT    NOT NULL,
    text TEXT    NOT NULL,
    meta TEXT    NOT NULL CHECK (json_valid(meta)),
    UNIQUE (run, n)
) STRICT;

-- The full-text index: each event's text, and a tool's result apart, so a
-- search can leave results out. Its rowid is the event's id.
CREATE VIRTUAL TABLE session_events_fts USING fts5 (text, result);
