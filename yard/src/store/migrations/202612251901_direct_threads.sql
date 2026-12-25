-- t-1974: each top-level message of a role's standing topic becomes a thread
-- of its own, Direct with that role (roles.md section 10). The rows move in
-- Rust (`Store::move_direct_threads`), in this migration's transaction, and
-- the role's row moves from `standing_topics` to this table. `topic` is the
-- old conversation's root, which no list shows: a post still written to it
-- lands in the thread it answers. `at` is when it moved.
CREATE TABLE moved_conversations (
    role TEXT PRIMARY KEY,
    topic INTEGER NOT NULL UNIQUE REFERENCES posts(id),
    at INTEGER NOT NULL
) STRICT;
