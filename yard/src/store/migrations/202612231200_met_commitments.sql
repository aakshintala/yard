-- t-1475: a commitment already met when its ticket closes is closed as `met`
-- with no run (docs/design/roles.md section 2a). SQLite cannot change a CHECK
-- in place, so the table is rebuilt keeping every row, id and column. The
-- indexes and triggers go with the old table and are made again after the
-- rows are back, so no row is indexed or logged twice.
--
-- `even_if_closed` keeps the old behaviour: the close fires the commitment.
-- `listed_at` is when a run whose brief listed a `met` one ended cleanly;
-- `commitment_listings` says which runs' briefs listed it.
CREATE TEMP TABLE commitments_aside AS SELECT * FROM commitments;

DROP TABLE commitments;

CREATE TABLE commitments (
    id          INTEGER PRIMARY KEY,
    role        TEXT    NOT NULL,
    trigger     TEXT    NOT NULL,
    ticket      INTEGER REFERENCES tickets (id),
    fire_at     INTEGER,
    text        TEXT    NOT NULL CHECK (length(CAST(text AS BLOB)) <= 400),
    state       TEXT    NOT NULL CHECK (state IN ('open', 'fired', 'done', 'dropped', 'met')),
    created_at  INTEGER NOT NULL,
    created_by  TEXT    NOT NULL,
    activation  INTEGER,
    fired_at    INTEGER,
    fired_post  INTEGER REFERENCES posts (id),
    closed_at   INTEGER,
    closed_by   TEXT,
    closed_text TEXT,
    repeat      INTEGER NOT NULL DEFAULT 0 CHECK (repeat IN (0, 1)),
    fires       INTEGER NOT NULL DEFAULT 0 CHECK (fires >= 0),
    closed_activation INTEGER REFERENCES activations (id),
    subject_kind TEXT,
    subject_id   TEXT,
    held_until   INTEGER,
    even_if_closed INTEGER NOT NULL DEFAULT 0 CHECK (even_if_closed IN (0, 1)),
    listed_at    INTEGER
) STRICT;

INSERT INTO commitments (id, role, trigger, ticket, fire_at, text, state, created_at, created_by,
    activation, fired_at, fired_post, closed_at, closed_by, closed_text, repeat, fires,
    closed_activation, subject_kind, subject_id, held_until)
SELECT id, role, trigger, ticket, fire_at, text, state, created_at, created_by,
    activation, fired_at, fired_post, closed_at, closed_by, closed_text, repeat, fires,
    closed_activation, subject_kind, subject_id, held_until
FROM commitments_aside;

DROP TABLE commitments_aside;

CREATE INDEX commitments_ticket ON commitments (ticket, state);
CREATE INDEX commitments_role ON commitments (role, state);

CREATE TRIGGER writes_commitment AFTER INSERT ON commitments BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('commitment', NEW.id, 'new', NEW.activation, NEW.created_at);
END;

CREATE TRIGGER writes_commitment_closed AFTER UPDATE OF state ON commitments
WHEN NEW.state IN ('done', 'dropped') AND OLD.state NOT IN ('done', 'dropped') BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('commitment', NEW.id, NEW.state, NEW.closed_activation,
            COALESCE(NEW.closed_at, 0));
END;

CREATE TRIGGER search_commitment_added AFTER INSERT ON commitments BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 5, new.text, 'commitment', 'C-' || new.id, new.role, new.ticket, new.created_at);
END;

CREATE TRIGGER search_commitment_changed AFTER UPDATE OF text ON commitments BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 5;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 5, new.text, 'commitment', 'C-' || new.id, new.role, new.ticket, new.created_at);
END;

CREATE TRIGGER search_commitment_gone AFTER DELETE ON commitments BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 5;
END;

CREATE TABLE commitment_listings (
    activation INTEGER NOT NULL REFERENCES activations (id),
    commitment INTEGER NOT NULL REFERENCES commitments (id),
    PRIMARY KEY (activation, commitment)
) STRICT;
