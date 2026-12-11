-- A merge call in flight (docs/design/move.md, section 3, Merge holds): a
-- ticket's pass writes this row, after its last read of the merge hold and
-- before the merge call, so a hold set meanwhile is refused instead of
-- landing after the read. One per ticket. The row has no expiry: the call
-- can outlast any lease, so a new claim does not clear it. It ends with
-- `end_merge` (the call's end, or its pass's end), with the close of the
-- ticket, or with a new run of yardd, which has no pass left running.
CREATE TABLE merge_attempts (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id)
) STRICT;
