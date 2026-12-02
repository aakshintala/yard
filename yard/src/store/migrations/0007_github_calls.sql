-- Every request yard sends to the GitHub API, so calls per ticket can be
-- measured. A log, not state: nothing reads it to decide anything, and it can
-- be dropped at any time.
CREATE TABLE github_calls (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    app       TEXT    NOT NULL,
    method    TEXT    NOT NULL,
    route     TEXT    NOT NULL,
    -- NULL when no answer came back.
    status    INTEGER,
    -- The `x-ratelimit-remaining` header, when the answer had one.
    remaining INTEGER,
    -- The ticket the call was made for; NULL for a call made for none.
    ticket    INTEGER
) STRICT;
