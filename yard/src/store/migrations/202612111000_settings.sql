-- The values `yard set` stores (`docs/design/settings.md`, "`yard set`"):
-- one row per key. `ignored` holds the reason a start or a reload did not
-- use the value, because the file no longer allows it.
CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    set_by TEXT NOT NULL,
    why TEXT NOT NULL,
    at INTEGER NOT NULL,
    ignored TEXT
);
