-- Dispatch stops (docs/design/models.md, amendment 2026-12-11): after
-- `dispatch_stop_after` jobs of one step on one host fail in a row before
-- any model turn, with the same error, yardd stops dispatching that step
-- there until a person or a role resumes it. A step is the pipeline node
-- and the model entry.
--
-- `dispatch_streaks` holds the run of identical instant failures counted so
-- far, one row per host, node and model. `key` is the failure's whole text
-- with ids and numbers stripped, which two failures must share to be one
-- run; `error` is its first line, for the stop to show. `job` is the last
-- job counted, so one job is never counted twice. A success, a failure that
-- reached a model, or a different error ends or restarts the run.
CREATE TABLE dispatch_streaks (
    host  TEXT    NOT NULL,
    node  TEXT    NOT NULL,
    model TEXT    NOT NULL,
    key   TEXT    NOT NULL,
    error TEXT    NOT NULL,
    job   INTEGER NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY (host, node, model)
) STRICT;

-- One row per stop. Open while `resumed_at` is NULL; nothing closes it but
-- `yard host resume`. `alert` is the post that told the role.
CREATE TABLE dispatch_stops (
    id         INTEGER PRIMARY KEY,
    host       TEXT    NOT NULL,
    node       TEXT    NOT NULL,
    model      TEXT    NOT NULL,
    error      TEXT    NOT NULL,
    count      INTEGER NOT NULL,
    at         INTEGER NOT NULL,
    alert      INTEGER REFERENCES posts (id),
    resumed_by TEXT,
    resumed_at INTEGER
) STRICT;

CREATE UNIQUE INDEX dispatch_stops_open ON dispatch_stops (host, node, model)
    WHERE resumed_at IS NULL;

-- `dispatch.stopped` and `dispatch.resumed`: store-wide events with no
-- ticket. Append-only.
CREATE TABLE dispatch_events (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    name    TEXT    NOT NULL CHECK (name IN ('dispatch.stopped', 'dispatch.resumed')),
    payload TEXT    NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;

CREATE TRIGGER dispatch_events_no_update BEFORE UPDATE ON dispatch_events
BEGIN
    SELECT RAISE(ABORT, 'dispatch_events is append-only');
END;

CREATE TRIGGER dispatch_events_no_delete BEFORE DELETE ON dispatch_events
BEGIN
    SELECT RAISE(ABORT, 'dispatch_events is append-only');
END;
