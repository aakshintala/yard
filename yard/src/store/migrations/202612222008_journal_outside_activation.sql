-- t-1436: the chief has no activation, so a line it writes with its role
-- token has no activation and no session: both columns become nullable.
-- SQLite cannot change a column in place, so the table is rebuilt keeping
-- every row, id and column. The indexes and triggers go with the old table
-- and are made again after the rows are back, so no row is indexed twice.
--
-- `closed_by` refers to the table itself: its check waits for the commit,
-- by which time the new table holds every id again.
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE journal_aside AS SELECT * FROM journal;

DROP TABLE journal;

CREATE TABLE journal (
    id          INTEGER PRIMARY KEY,
    role        TEXT    NOT NULL,
    activation  INTEGER REFERENCES activations (id),
    session_id  TEXT,
    ticket      INTEGER REFERENCES tickets (id),
    topic       INTEGER REFERENCES posts (id),
    text        TEXT    NOT NULL,
    at          INTEGER NOT NULL,
    closed_by   INTEGER REFERENCES journal (id)
) STRICT;

INSERT INTO journal SELECT * FROM journal_aside;

DROP TABLE journal_aside;

CREATE INDEX journal_role ON journal (role, id);
CREATE INDEX journal_session ON journal (role, session_id, id);
CREATE INDEX journal_activation ON journal (activation);

CREATE TRIGGER writes_journal AFTER INSERT ON journal BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('journal', NEW.id, 'new', NEW.activation, NEW.at);
END;

CREATE TRIGGER search_journal_added AFTER INSERT ON journal BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 3, new.text, 'journal', 'J-' || new.id, new.role, new.ticket, new.at);
END;

CREATE TRIGGER search_journal_gone AFTER DELETE ON journal BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 3;
END;
