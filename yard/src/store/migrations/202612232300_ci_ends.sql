-- The head and check set yard has given its CI verdict on, with what a
-- `ticket:<id>:ci_ended` commitment is told (roles.md, section 2a).
CREATE TABLE ci_ends (
    ticket_id INTEGER NOT NULL,
    commit_sha TEXT NOT NULL,
    draft INTEGER NOT NULL,
    outcome TEXT NOT NULL,
    PRIMARY KEY (ticket_id, commit_sha, draft)
);
