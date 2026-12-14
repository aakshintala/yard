-- roles.md section 10, "The standing topic with the owner" (R17): each
-- role's one topic with the owner, of kind `dm`, which never closes. The
-- key refuses a second for a role.
CREATE TABLE standing_topics (
    role TEXT PRIMARY KEY,
    topic INTEGER NOT NULL UNIQUE REFERENCES posts(id),
    at INTEGER NOT NULL
) STRICT;
