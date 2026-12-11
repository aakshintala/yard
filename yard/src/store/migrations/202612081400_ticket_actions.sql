-- The ticket actions an activation took (`docs/design/roles.md`, section
-- 10; ticket R16): one row per event it appended to a ticket (a priority, an
-- edit, an unpark, a close request, ...) and per label, milestone, hold or
-- block change, with the activation whose token made it. `writes` holds
-- none of these, and the alert of a compacted activation lists them beside
-- its writes, since each may have been made after the compaction.
CREATE TABLE ticket_actions (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    action     TEXT    NOT NULL,
    activation INTEGER NOT NULL REFERENCES activations (id),
    at         INTEGER NOT NULL
) STRICT;
CREATE INDEX ticket_actions_activation ON ticket_actions (activation, seq);
