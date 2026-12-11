-- One merge at a time per repo that sets `merge_check` (contracts.md, the
-- merge step; t-473): the ticket whose pass holds the repo's merge lock, and
-- until when. A row whose `expires_at` has passed is dead, as a claim's is:
-- readers ignore it and the next take overwrites it.
CREATE TABLE merge_locks (
    repo       TEXT    PRIMARY KEY,
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    holder     TEXT    NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;
