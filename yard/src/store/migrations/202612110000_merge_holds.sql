-- A merge hold (docs/design/move.md, section 3, Merge holds): the ticket's
-- work goes on and its merge waits until the hold is cleared. One per
-- ticket; `by` set it, for `why`, at `since` (ms).
CREATE TABLE merge_holds (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id),
    by        TEXT    NOT NULL,
    why       TEXT    NOT NULL,
    since     INTEGER NOT NULL
) STRICT;
