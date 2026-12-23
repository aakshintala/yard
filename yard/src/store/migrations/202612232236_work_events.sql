-- A channel's name, scope and keeper can be changed (console-api.md,
-- "Channels"); each change is kept with who made it. Append-only.
CREATE TABLE work_events (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    work    INTEGER NOT NULL REFERENCES works(id),
    name    TEXT NOT NULL,
    payload TEXT NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;

CREATE TRIGGER work_events_no_update BEFORE UPDATE ON work_events
BEGIN
    SELECT RAISE(ABORT, 'work_events is append-only');
END;

CREATE TRIGGER work_events_no_delete BEFORE DELETE ON work_events
BEGIN
    SELECT RAISE(ABORT, 'work_events is append-only');
END;
