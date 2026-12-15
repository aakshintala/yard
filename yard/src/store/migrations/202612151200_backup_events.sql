-- contracts.md, the store (t-818): each destination's off-host push of a
-- backup records `backup_pushed`, `{destination, file, ok, error}`, at the
-- time the push started. The nightly row and its trouble are read from it.
CREATE TABLE backup_events (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    name    TEXT    NOT NULL CHECK (name IN ('backup_pushed')),
    payload TEXT    NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;

CREATE TRIGGER backup_events_no_update BEFORE UPDATE ON backup_events
BEGIN
    SELECT RAISE(ABORT, 'backup_events is append-only');
END;
