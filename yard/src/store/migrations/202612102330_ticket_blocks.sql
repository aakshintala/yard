-- Blocked time, by the ticket that blocks (docs/design/parks.md, section 5a):
-- one row per stretch a ticket spent blocked by another, opened when the edge
-- is added with both tickets open and ended when either closes or the edge
-- is removed. An edge has at most one open row (`ended_at` null). The rows
-- for edges that exist now are written by the store as this migration is
-- applied, starting at that time (`Store::backfill_blocks`).
CREATE TABLE ticket_blocks (
    id         INTEGER PRIMARY KEY,
    ticket     INTEGER NOT NULL,
    blocked_by INTEGER NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER
) STRICT;

CREATE UNIQUE INDEX ticket_blocks_open ON ticket_blocks (ticket, blocked_by) WHERE ended_at IS NULL;
CREATE INDEX ticket_blocks_ended ON ticket_blocks (ended_at);

-- Where the record of `ticket_blocks` starts: the time this migration ran,
-- moved forward by the daily delete's cut and never back. One row.
CREATE TABLE ticket_blocks_from (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    from_at INTEGER NOT NULL
) STRICT;
