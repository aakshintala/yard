-- Decisions on a ticket, quoted in its resolution note. `n` counts from 1 per
-- ticket, so a decision is named D-<ticket>-<n>. `kind` is `owner` (an owner
-- answer) or `team` (a team decision, acted on once `ratified_by` is set).
CREATE TABLE decisions (
    ticket_id   INTEGER NOT NULL REFERENCES tickets (id),
    n           INTEGER NOT NULL,
    kind        TEXT    NOT NULL CHECK (kind IN ('owner', 'team')),
    text        TEXT    NOT NULL,
    -- The doc or ADR that holds the reason, if any.
    doc         TEXT,
    ratified_by TEXT,
    at          INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, n)
) STRICT, WITHOUT ROWID;
