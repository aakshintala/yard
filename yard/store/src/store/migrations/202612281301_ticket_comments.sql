-- A ticket's comment thread (docs/design/console-api.md, Comments on a
-- ticket; t-2130): at most one per ticket.
CREATE TABLE ticket_comments (
    ticket INTEGER PRIMARY KEY REFERENCES tickets (id),
    root   INTEGER NOT NULL UNIQUE REFERENCES posts (id)
) STRICT;
