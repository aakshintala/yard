-- The owner's yes to a merge (docs/design/repo-policy.md section 4). One row
-- per merge card; a ticket has at most one open row.
CREATE TABLE merge_approvals (
    id       INTEGER PRIMARY KEY,
    ticket   INTEGER NOT NULL REFERENCES tickets (id),
    pr       INTEGER NOT NULL,
    question INTEGER NOT NULL UNIQUE REFERENCES posts (id),
    head     TEXT    NOT NULL,
    -- The head the card names, which a carry leaves alone.
    asked_head TEXT  NOT NULL,
    asked_at INTEGER NOT NULL,
    state    TEXT    NOT NULL CHECK (state IN ('open', 'approved', 'declined', 'withdrawn')),
    ended_at INTEGER,
    why      TEXT,
    given_by TEXT
) STRICT;
CREATE UNIQUE INDEX merge_approvals_open ON merge_approvals (ticket) WHERE state = 'open';
CREATE INDEX merge_approvals_ticket ON merge_approvals (ticket, id);
