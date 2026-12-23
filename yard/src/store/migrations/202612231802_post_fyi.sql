-- `yard post --fyi` (roles.md section 3, t-1464): the roles a post informs
-- without starting them, apart from its `tags`; and each role the mark kept
-- from being started, which its next brief lists.
ALTER TABLE posts ADD COLUMN fyi TEXT NOT NULL DEFAULT '[]';

CREATE TABLE fyi_unstarted (
    post INTEGER NOT NULL REFERENCES posts (id),
    role TEXT    NOT NULL,
    PRIMARY KEY (role, post)
) STRICT;
