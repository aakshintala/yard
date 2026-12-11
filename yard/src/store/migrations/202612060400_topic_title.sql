-- A thread's title (console-api.md, ticket 27): set on the root by a rename
-- and read in place of the first line of the root's text. NULL until the
-- thread is renamed.
ALTER TABLE posts ADD COLUMN title TEXT;
