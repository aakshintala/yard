-- Text edits keep the post's identity, attachments and delivery state.
ALTER TABLE posts ADD COLUMN revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 1);
CREATE TABLE post_events (
    seq INTEGER PRIMARY KEY,
    post INTEGER NOT NULL REFERENCES posts(id),
    name TEXT NOT NULL CHECK (name = 'post.edited'),
    payload TEXT NOT NULL CHECK (json_valid(payload)),
    at INTEGER NOT NULL
);
CREATE INDEX post_events_post ON post_events(post, seq);
CREATE TRIGGER post_events_no_update BEFORE UPDATE ON post_events BEGIN
    SELECT RAISE(ABORT, 'post events are append-only');
END;
CREATE TRIGGER post_events_no_delete BEFORE DELETE ON post_events BEGIN
    SELECT RAISE(ABORT, 'post events are append-only');
END;
