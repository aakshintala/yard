-- t-2202: with `[roles] sweep_minutes` set, a role's waiting reminders and
-- alerts go to one frozen batch per boundary, in parts one run each takes
-- (docs/design/roles.md section 3, "The shared sweep").
-- `normal`: the part runs on the role's own model. `members`: how many its
-- run was started with, NULL until it is. `handed_why`: why a
-- cheaper run handed these members up. `clean`: the run ended cleanly.
CREATE TABLE role_batches (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    sweep_at INTEGER NOT NULL CHECK (sweep_at % 60000 = 0),
    part INTEGER NOT NULL CHECK (part >= 1),
    normal INTEGER NOT NULL DEFAULT 0 CHECK (normal IN (0, 1)),
    members INTEGER CHECK (members >= 0),
    handed_why TEXT,
    clean INTEGER NOT NULL DEFAULT 0 CHECK (clean IN (0, 1)),
    ended_at INTEGER,
    UNIQUE (role, sweep_at, part)
) STRICT;
-- `item`: a `reminder`'s commitment, or the post of a `fire` of a repeating
-- event trigger or of an `alert`. `handed`: its run handed it to a later part.
-- `launched`: it was open when the part's run was started.
CREATE TABLE role_batch_members (
    batch INTEGER NOT NULL REFERENCES role_batches(id),
    kind TEXT NOT NULL CHECK (kind IN ('reminder', 'fire', 'alert')),
    item INTEGER NOT NULL,
    waiting_since INTEGER NOT NULL,
    handed INTEGER NOT NULL DEFAULT 0 CHECK (handed IN (0, 1)),
    launched INTEGER NOT NULL DEFAULT 0 CHECK (launched IN (0, 1)),
    PRIMARY KEY (batch, kind, item)
) STRICT;
CREATE INDEX role_batch_members_item ON role_batch_members (kind, item);
-- Each fire of a repeating event trigger that waits for the sweep, by its
-- `due` post.
CREATE TABLE fire_waits (
    post INTEGER PRIMARY KEY REFERENCES posts(id),
    waiting_since INTEGER NOT NULL
) STRICT;
