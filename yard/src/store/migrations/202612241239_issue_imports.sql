-- What a finished import of a repo leaves for the next issue poll (move.md
-- section 5): when it began, the `only_label` it ran under and whether any
-- issue of the repo had a ticket then. The poll deletes the row once it has
-- been through its listing.
CREATE TABLE issue_imports (
    repo        TEXT PRIMARY KEY,
    began       INTEGER NOT NULL,
    only_label  TEXT,
    had_tickets INTEGER NOT NULL
) STRICT;
