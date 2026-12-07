-- A picture per name: a role's or the owner's (docs/design/console-api.md,
-- Amendment 2026-12-05 (6), ticket 32). The bytes as sent, with the type
-- read from their leading bytes, their size, their SHA-256 in hex and when
-- they were set. One row per name; setting replaces, clearing deletes.
CREATE TABLE pictures (
    name  TEXT    PRIMARY KEY,
    type  TEXT    NOT NULL,
    bytes BLOB    NOT NULL,
    size  INTEGER NOT NULL,
    hash  TEXT    NOT NULL,
    at    INTEGER NOT NULL
) STRICT;
