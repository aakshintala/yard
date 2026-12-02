-- A third kind of decision: `role`, a role's answer to the question pass or
-- ruling on findings held for it, given through `yard answer` or `yard
-- settle`. It is settled when recorded. SQLite cannot change a CHECK, so the
-- table is rebuilt.
CREATE TABLE decisions_new (
    ticket_id   INTEGER NOT NULL REFERENCES tickets (id),
    n           INTEGER NOT NULL,
    kind        TEXT    NOT NULL CHECK (kind IN ('owner', 'team', 'role')),
    text        TEXT    NOT NULL,
    doc         TEXT,
    ratified_by TEXT,
    at          INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, n)
) STRICT, WITHOUT ROWID;
INSERT INTO decisions_new SELECT ticket_id, n, kind, text, doc, ratified_by, at FROM decisions;
DROP TABLE decisions;
ALTER TABLE decisions_new RENAME TO decisions;
