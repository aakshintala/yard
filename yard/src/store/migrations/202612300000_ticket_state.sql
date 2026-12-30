-- Each ticket's folded state, kept beside its events (t-2657,
-- docs/design/ticket-state.md section 3). Derived: the events stay the
-- record, and yardd can fill these tables again from them at any time.
CREATE TABLE ticket_state (
    ticket     INTEGER PRIMARY KEY REFERENCES tickets (id),
    -- The last event applied, and the last that is not an annotation.
    seq        INTEGER NOT NULL,
    record     INTEGER,
    -- The state without its growing collections, as JSON.
    state      TEXT    NOT NULL,
    -- The event the state cannot be read past, and why.
    bad_seq    INTEGER,
    bad_name   TEXT,
    bad_reason TEXT,
    -- An append found it kept by another version: fill it again first.
    rebuild    INTEGER NOT NULL DEFAULT 0 CHECK (rebuild IN (0, 1)),
    CHECK ((bad_seq IS NULL) = (bad_name IS NULL)
       AND (bad_seq IS NULL) = (bad_reason IS NULL))
) STRICT;

CREATE INDEX ticket_state_rebuild ON ticket_state (ticket) WHERE rebuild = 1;

-- One row for each member of a growing collection.
CREATE TABLE ticket_state_members (
    ticket     INTEGER NOT NULL REFERENCES tickets (id),
    collection TEXT    NOT NULL,
    ordinal    INTEGER NOT NULL,
    key        TEXT    NOT NULL,
    value      TEXT    NOT NULL,
    PRIMARY KEY (ticket, collection, ordinal)
) STRICT, WITHOUT ROWID;

CREATE INDEX ticket_state_members_key
    ON ticket_state_members (ticket, collection, key);

-- One row: the version of the fold the state was kept by, and whether a
-- start filled it with no check passed since.
CREATE TABLE ticket_state_version (
    id        INTEGER PRIMARY KEY CHECK (id = 1),
    version   INTEGER NOT NULL,
    unchecked INTEGER NOT NULL DEFAULT 0 CHECK (unchecked IN (0, 1))
) STRICT;

-- The reads of one kind of event across tickets (models, flakes, check
-- times) would otherwise pass over every event of a long ticket.
CREATE INDEX events_name_at ON events (name, at);
