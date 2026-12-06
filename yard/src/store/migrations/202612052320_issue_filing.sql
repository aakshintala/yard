-- Issues in, tickets out (`docs/design/move.md`, section 5). `filing` is a
-- random word yard writes into the issue it files for a ticket made in
-- yard, set before the filing starts: if yard stops before it records the
-- issue's number, the word finds the issue again, so it is linked and not
-- filed twice or imported as a stranger's.
ALTER TABLE issue_published ADD COLUMN filing TEXT;
