-- Only posts included in a session prompt belong here, never command reads.
CREATE TABLE session_posts (
    session INTEGER NOT NULL REFERENCES sessions(id),
    post INTEGER NOT NULL REFERENCES posts(id),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    PRIMARY KEY (session, post)
);
