-- Issues in, tickets out (`docs/design/move.md`, section 5; ticket V5).
-- `issue_polls` keeps, per repo, the `updated_at` of the last issue the poll
-- read: the next poll reads from there. `issue_published` keeps, per
-- ticket, the text, carried labels (a JSON array) and milestone yard last
-- wrote to its issue, so a change on either side shows as a difference. A
-- row whose `title` is NULL is a ticket made in yard that still wants its
-- issue.
CREATE TABLE issue_polls (
    repo  TEXT PRIMARY KEY,
    since TEXT NOT NULL
) STRICT;
CREATE TABLE issue_published (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id),
    title     TEXT,
    body      TEXT,
    labels    TEXT,
    milestone TEXT
) STRICT;
