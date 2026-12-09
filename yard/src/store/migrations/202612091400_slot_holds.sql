-- The build slots a host holds (repos.md section 3), kept so a restart of
-- yardd finds each again: a check's slot and a `yard slot run`'s, with the
-- number it holds and what it was promised. A row is written as the slot is
-- taken and deleted as it is freed. `until_ms`, set for a slot run, is when
-- its guard has killed the command at the latest: a hold found past it after
-- a restart is dropped.
CREATE TABLE slot_holds (
    key      TEXT    PRIMARY KEY,
    host     TEXT    NOT NULL,
    ticket   INTEGER,
    repo     TEXT    NOT NULL,
    slot     INTEGER NOT NULL CHECK (slot >= 1),
    builds   INTEGER,
    mem_mb   INTEGER NOT NULL,
    disk_gb  INTEGER NOT NULL,
    until_ms INTEGER
) STRICT;
