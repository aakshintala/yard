-- A merge call in flight (docs/design/move.md, section 3, Merge holds): a
-- ticket's pass writes this row, after its last read of the merge hold and
-- before the merge call, so a hold set meanwhile is refused instead of
-- landing after the read. One per ticket. The row has no expiry: the call
-- can outlast any lease, so it ends with `end_merge`, with the close of the
-- ticket, or when a later pass claims the ticket, which only happens once
-- the pass that wrote it is gone.
CREATE TABLE merge_attempts (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id)
) STRICT;
