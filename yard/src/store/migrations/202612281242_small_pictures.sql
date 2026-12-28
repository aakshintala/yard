-- t-2741: a role's close-up picture, drawn at small sizes; `pictures` keeps
-- the full one.
CREATE TABLE small_pictures (name TEXT PRIMARY KEY, type TEXT NOT NULL, bytes BLOB NOT NULL, size INTEGER NOT NULL, hash TEXT NOT NULL, at INTEGER NOT NULL) STRICT;
