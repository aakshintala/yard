-- Pieces of work and streams (docs/design/console-api.md, amendment 2 of
-- 2026-12-03, ticket 14). A row of kind `work` is something that ends; one
-- of kind `stream` is a standing flow of like threads, with a `keeper` role.
-- `last_at` is when a thread was last started in or placed into it, `at` at
-- open: a piece of work is current while it holds an open thread or
-- `last_at` is under 7 days old (D-117-1).
CREATE TABLE works (
    id        INTEGER PRIMARY KEY,
    slug      TEXT    NOT NULL UNIQUE,
    name      TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('work', 'stream')),
    scope     TEXT    NOT NULL,
    opened_by TEXT    NOT NULL,
    keeper    TEXT,
    at        INTEGER NOT NULL,
    last_at   INTEGER NOT NULL,
    CHECK ((kind = 'stream') = (keeper IS NOT NULL))
) STRICT;

-- A root's piece of work or stream, and the key a root posted into a stream
-- carries: while the stream holds an open thread with a key, a second root
-- with that key is refused.
ALTER TABLE posts ADD COLUMN work INTEGER REFERENCES works (id);
ALTER TABLE posts ADD COLUMN key TEXT;
CREATE INDEX posts_work ON posts (work);
