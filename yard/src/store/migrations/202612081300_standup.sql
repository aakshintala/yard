-- The stand-up and the ledger (docs/design/roles.md, section 4; ticket R20).

-- One stand-up: the round of `improve` runs queued at one tick, the topic
-- yardd opens when they have ended, and its close.
CREATE TABLE standups (
    id              INTEGER PRIMARY KEY,
    -- When the round's `improve` runs were queued.
    started_at      INTEGER NOT NULL,
    -- When yardd opened the topic, and its root post.
    opened_at       INTEGER,
    topic           INTEGER REFERENCES posts(id),
    -- The roles whose run had not ended at the open, as a JSON array.
    missing         TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(missing)),
    -- When the chair's activation was queued.
    chair_queued_at INTEGER,
    -- The chair's summary to the owner.
    summary         INTEGER REFERENCES posts(id),
    closed_at       INTEGER
);

-- The stand-up an activation belongs to: an `improve` run of its round, or
-- one of its `standup` activations (whose subject is the stand-up's topic).
ALTER TABLE activations ADD COLUMN standup INTEGER REFERENCES standups(id);

-- A lesson change an `improve` run proposed: applied at the stand-up's
-- close when no objection stands, else dropped.
CREATE TABLE lesson_changes (
    id         INTEGER PRIMARY KEY,
    -- Set when a stand-up opens with it; NULL while it waits for one.
    standup    INTEGER REFERENCES standups(id),
    role       TEXT    NOT NULL,
    op         TEXT    NOT NULL CHECK (op IN ('add', 'rescope', 'retire')),
    -- The lesson a rescope or retire changes, or the one an add replaces.
    lesson     INTEGER REFERENCES lessons(id),
    -- The command's arguments, as JSON.
    args       TEXT    NOT NULL CHECK (json_valid(args)),
    evidence   TEXT,
    state      TEXT    NOT NULL DEFAULT 'proposed'
                       CHECK (state IN ('proposed', 'applied', 'dropped')),
    activation INTEGER NOT NULL REFERENCES activations(id),
    at         INTEGER NOT NULL,
    -- The lesson the apply wrote or retired, when and why it was dropped.
    result     INTEGER REFERENCES lessons(id),
    closed_at  INTEGER,
    why        TEXT
);

CREATE INDEX lesson_changes_waiting ON lesson_changes (state, standup);

-- `OBJECTION <id>` to a change, its withdrawal, and the one exchange it
-- starts: the proposer's activation to answer, then the objector's.
CREATE TABLE standup_objections (
    id                INTEGER PRIMARY KEY,
    change            INTEGER NOT NULL REFERENCES lesson_changes(id),
    role              TEXT    NOT NULL,
    post              INTEGER NOT NULL REFERENCES posts(id),
    at                INTEGER NOT NULL,
    withdrawn_post    INTEGER REFERENCES posts(id),
    answer_activation INTEGER REFERENCES activations(id),
    hold_activation   INTEGER REFERENCES activations(id),
    UNIQUE (change, role)
);

-- What the roles changed, the figure each should move, and whether it did.
CREATE TABLE ledger (
    id            INTEGER PRIMARY KEY,
    standup       INTEGER NOT NULL REFERENCES standups(id),
    -- What changed, with its id.
    change        TEXT    NOT NULL,
    lesson_change INTEGER REFERENCES lesson_changes(id),
    by            TEXT    NOT NULL,
    evidence      TEXT,
    state         TEXT    NOT NULL CHECK (state IN ('proposed', 'applied', 'dropped')),
    -- The figure, and what it is measured for: a role, or a repo, and for
    -- `parks_per_day` the park reason (NULL: every reason).
    measure       TEXT,
    role          TEXT,
    repo          TEXT,
    reason        TEXT,
    value_then    REAL,
    events_then   INTEGER,
    measured_at   INTEGER,
    check_after   INTEGER NOT NULL DEFAULT 7,
    due_at        INTEGER,
    outcome       TEXT    CHECK (outcome IN ('helped', 'no_change', 'worse', 'too_few')),
    outcome_at    INTEGER,
    note          TEXT,
    at            INTEGER NOT NULL
);
