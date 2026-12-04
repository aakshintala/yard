-- Headlines (docs/design/console-api.md, Headlines, ticket 13): one line of
-- at most 140 bytes saying what a post changes for its reader. NULL for the
-- owner's posts and for posts written before this column.
ALTER TABLE posts ADD COLUMN headline TEXT;
