-- Role asks share the frozen sweep; keep membership order and old records.
CREATE TABLE role_batch_members_new (
    batch INTEGER NOT NULL REFERENCES role_batches(id),
    kind TEXT NOT NULL CHECK (kind IN ('reminder', 'fire', 'alert', 'stop', 'post')),
    item INTEGER NOT NULL,
    waiting_since INTEGER NOT NULL,
    handed INTEGER NOT NULL DEFAULT 0 CHECK (handed IN (0, 1)),
    launched INTEGER NOT NULL DEFAULT 0 CHECK (launched IN (0, 1)),
    PRIMARY KEY (batch, kind, item)
) STRICT;
INSERT INTO role_batch_members_new
    (rowid, batch, kind, item, waiting_since, handed, launched)
    SELECT rowid, batch, kind, item, waiting_since, handed, launched
    FROM role_batch_members;
DROP TABLE role_batch_members;
ALTER TABLE role_batch_members_new RENAME TO role_batch_members;
CREATE INDEX role_batch_members_item ON role_batch_members (kind, item);
CREATE TABLE post_waits (
    role TEXT NOT NULL,
    post INTEGER NOT NULL REFERENCES posts(id),
    waiting_since INTEGER NOT NULL,
    PRIMARY KEY (role, post)
) STRICT;
