-- Tickets and their dependency edges.
-- `id` is the ticket's own number (shown as t-<n>) and is never reused.
-- `github_issue` is optional and is never derived from `id`, or `id` from it.
CREATE TABLE tickets (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    github_issue INTEGER,
    repo         TEXT    NOT NULL,
    title        TEXT    NOT NULL,
    body         TEXT    NOT NULL,
    state        TEXT    NOT NULL,
    kind         TEXT    NOT NULL,
    internal     INTEGER NOT NULL,
    created_at   INTEGER NOT NULL
) STRICT;

CREATE UNIQUE INDEX tickets_github_issue
    ON tickets (repo, github_issue)
    WHERE github_issue IS NOT NULL;

-- `ticket_id` cannot start until `blocked_by` is closed.
CREATE TABLE deps (
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    blocked_by INTEGER NOT NULL REFERENCES tickets (id),
    PRIMARY KEY (ticket_id, blocked_by),
    CHECK (ticket_id <> blocked_by)
) STRICT, WITHOUT ROWID;

CREATE INDEX deps_blocked_by ON deps (blocked_by);
