-- Files on a post (docs/design/console-api.md, Amendment 2026-12-06 (12),
-- ticket 43). The bytes live in `files/` beside the database, named by
-- their SHA-256; a row holds the post, the name kept for show, the kind,
-- the size, the hash and, for an image, its size in pixels. A row with no
-- post is an upload waiting for its post: it is dropped after an hour.
-- Removing keeps the row, marked, and the bytes. An id is never given
-- twice (AUTOINCREMENT): a post that names an expired upload's id must not
-- find another file under it.
CREATE TABLE files (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    post    INTEGER REFERENCES posts (id),
    name    TEXT    NOT NULL,
    kind    TEXT    NOT NULL,
    size    INTEGER NOT NULL,
    hash    TEXT    NOT NULL,
    width   INTEGER,
    height  INTEGER,
    by      TEXT    NOT NULL,
    at      INTEGER NOT NULL,
    removed INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX files_post ON files (post);
CREATE INDEX files_hash ON files (hash);

-- A role's upload over the socket while its chunks arrive (Amendment
-- D-318-1, part 1): who began it, the name and size it declared, and when.
-- The bytes so far are in `files/.uploads/<id>`. One not ended within an
-- hour is dropped.
CREATE TABLE file_uploads (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    by   TEXT    NOT NULL,
    name TEXT    NOT NULL,
    size INTEGER NOT NULL,
    at   INTEGER NOT NULL
) STRICT;
