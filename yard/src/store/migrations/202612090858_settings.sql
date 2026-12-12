-- Operating settings set by `yard set` (docs/design/settings.md): one row per
-- key, the value in force over the file's.
CREATE TABLE settings (
    key     TEXT    PRIMARY KEY,
    -- The value as TOML text: `3`, `"x"`, `["a", "b"]`.
    value   TEXT    NOT NULL,
    by      TEXT    NOT NULL,
    why     TEXT    NOT NULL,
    at      INTEGER NOT NULL,
    -- Why the file no longer allows the value, when start found it so: the
    -- file's value is in force instead. NULL while the value is used.
    ignored TEXT
) STRICT;

-- `setting.changed` and `setting.ignored`: store-wide events with no
-- ticket. Append-only.
CREATE TABLE setting_events (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    name    TEXT    NOT NULL,
    payload TEXT    NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;

CREATE TRIGGER setting_events_no_update BEFORE UPDATE ON setting_events
BEGIN
    SELECT RAISE(ABORT, 'setting_events is append-only');
END;

CREATE TRIGGER setting_events_no_delete BEFORE DELETE ON setting_events
BEGIN
    SELECT RAISE(ABORT, 'setting_events is append-only');
END;
