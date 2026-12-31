-- The state the conductor chooses work by, for a ticket with a review or
-- verify that review trust leaves out (t-3390, docs/design/ticket-state.md
-- section 3). A ticket without a row here has none left out: its
-- ticket_state says it. Derived, and filled and marked with ticket_state.
CREATE TABLE ticket_counted_state (
    ticket INTEGER PRIMARY KEY REFERENCES tickets (id),
    -- The state without its growing collections, as JSON.
    state  TEXT    NOT NULL
) STRICT;

-- One row for each member of a growing collection.
CREATE TABLE ticket_counted_members (
    ticket     INTEGER NOT NULL REFERENCES tickets (id),
    collection TEXT    NOT NULL,
    ordinal    INTEGER NOT NULL,
    key        TEXT    NOT NULL,
    value      TEXT    NOT NULL,
    PRIMARY KEY (ticket, collection, ordinal)
) STRICT, WITHOUT ROWID;

CREATE INDEX ticket_counted_members_key
    ON ticket_counted_members (ticket, collection, key);

-- With review trust on already, a start fills each ticket that may have one
-- left out.
UPDATE ticket_state SET rebuild = 1
WHERE EXISTS (SELECT 1 FROM review_trust)
  AND ticket IN (SELECT ticket_id FROM events
                 WHERE name IN ('review.done', 'verify.done'));
