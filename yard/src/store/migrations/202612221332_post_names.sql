-- The ticket page's `threads[]` finds the threads naming `t-<n>` by a seek
-- per thread, not a scan of every post or of every post naming the ticket. A
-- row is a post in the thread of root `root` whose body names `ticket`; a
-- post in no thread (an action, a standalone report) has none. Which names a
-- body holds is decided in Rust (`store/posts/names.rs`), on each write of a
-- post and, for the posts already stored, by this migration's data step.
CREATE TABLE post_names (
    ticket INTEGER NOT NULL,
    root   INTEGER NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    post   INTEGER NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    PRIMARY KEY (ticket, root, post)
) STRICT, WITHOUT ROWID;

CREATE INDEX post_names_post ON post_names (post);
CREATE INDEX post_names_root ON post_names (root);
