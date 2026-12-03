-- Role status: the one line each role says it is doing, since when, and
-- what it waits on, set by `yard status --role`. One row per role, replaced
-- on each set. `waiting` is a JSON array of strings, as the role wrote them.
CREATE TABLE role_status (
    name    TEXT    PRIMARY KEY,
    doing   TEXT    NOT NULL,
    since   INTEGER NOT NULL,
    waiting TEXT    NOT NULL
) STRICT, WITHOUT ROWID;
