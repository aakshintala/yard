-- A merge call in flight (docs/design/move.md, section 3, Merge holds): a
-- ticket's pass writes this row, after its last read of the merge hold and
-- before the merge call, so a hold set meanwhile is refused instead of
-- landing after the read. One per ticket; the row is stale at `until` (ms),
-- the end of the claim's lease, should the pass die with the call.
CREATE TABLE merge_attempts (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id),
    until     INTEGER NOT NULL
) STRICT;
