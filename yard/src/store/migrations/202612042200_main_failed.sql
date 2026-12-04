-- The failed checks of a red main, as `yardd` last read them
-- (docs/design/parks.md, section 1), kept whether or not a ticket waits on it:
-- an activation's brief names them with no `main:<repo>` condition open. One
-- row per red repo; the row goes when main is green.
CREATE TABLE main_failed (
    repo   TEXT PRIMARY KEY,
    detail TEXT NOT NULL
) STRICT;
