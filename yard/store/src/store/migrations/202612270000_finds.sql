-- t-2099: each `yard find`, for the trial of it (docs/design/roles.md,
-- section 10): who asked, what, what it cost, how long it took and what it
-- answered. `by` is the caller's name; `session` its harness session, or
-- `activation` its activation where the harness names none, finds the session
-- log that says whether a source was read anyway.
CREATE TABLE finds (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    by TEXT NOT NULL,
    session TEXT,
    ticket INTEGER,
    repo TEXT,
    question TEXT NOT NULL,
    answer TEXT NOT NULL,
    chars INTEGER NOT NULL,
    cost_micro_usd INTEGER,
    ms INTEGER NOT NULL,
    sources TEXT NOT NULL,
    activation INTEGER
) STRICT;
