-- Pick-ups (console-api.md, ticket 23): the first time `yardd` gave a post
-- to a role, returned from `yard wait`, printed by `yard read` or put in the
-- brief of the role's job. One row per post and role; a later pick-up
-- changes nothing.
CREATE TABLE post_pickups (
    post INTEGER NOT NULL REFERENCES posts (id),
    role TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (post, role)
) WITHOUT ROWID;
