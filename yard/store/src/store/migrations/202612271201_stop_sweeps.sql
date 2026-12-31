-- Stopped tickets in the shared role sweep (docs/design/roles.md section 3,
-- "The shared sweep"; t-2203). SQLite cannot change a CHECK in place, so the
-- members move to a table that takes the kind `stop`, whose item is the
-- stop's event. A part lists its members by rowid, so that is kept.

CREATE TABLE role_batch_members_new (
    batch         INTEGER NOT NULL REFERENCES role_batches(id),
    kind          TEXT NOT NULL CHECK (kind IN ('reminder', 'fire', 'alert', 'stop')),
    item          INTEGER NOT NULL,
    waiting_since INTEGER NOT NULL,
    handed        INTEGER NOT NULL DEFAULT 0 CHECK (handed IN (0, 1)),
    launched      INTEGER NOT NULL DEFAULT 0 CHECK (launched IN (0, 1)),
    PRIMARY KEY (batch, kind, item)
) STRICT;
INSERT INTO role_batch_members_new
    (rowid, batch, kind, item, waiting_since, handed, launched)
    SELECT rowid, batch, kind, item, waiting_since, handed, launched
    FROM role_batch_members;
DROP TABLE role_batch_members;
ALTER TABLE role_batch_members_new RENAME TO role_batch_members;
CREATE INDEX role_batch_members_item ON role_batch_members (kind, item);

-- The stop each parked ticket waits for its taker's next sweep with: the
-- `parked` or `spend.stopped` event, the taker, and since when.
CREATE TABLE stop_waits (
    ticket        INTEGER PRIMARY KEY REFERENCES tickets(id),
    stop          INTEGER NOT NULL,
    role          TEXT NOT NULL,
    waiting_since INTEGER NOT NULL
) STRICT;
