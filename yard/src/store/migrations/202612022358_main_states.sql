-- Each change of a repo's main between red and green, as yardd reads it. The
-- red state itself stays in memory; this is its record, so the console's
-- activity keeps a red main across a restart. Append-only, like `events`.
CREATE TABLE main_states (
    seq   INTEGER PRIMARY KEY AUTOINCREMENT,
    repo  TEXT    NOT NULL,
    state TEXT    NOT NULL CHECK (state IN ('red', 'green')),
    at    INTEGER NOT NULL
) STRICT;

CREATE INDEX main_states_repo ON main_states (repo, seq);
CREATE INDEX main_states_at ON main_states (at);

CREATE TRIGGER main_states_no_update BEFORE UPDATE ON main_states
BEGIN
    SELECT RAISE(ABORT, 'main_states is append-only');
END;

CREATE TRIGGER main_states_no_delete BEFORE DELETE ON main_states
BEGIN
    SELECT RAISE(ABORT, 'main_states is append-only');
END;
