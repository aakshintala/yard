-- The archive (docs/design/move.md, section 3): closed issues, and every
-- comment of every issue, as the import read them. One row per issue body
-- (`comment` 0) or comment, keyed by its URL, each carrying its issue's
-- title so a hit names the issue. Read-only once written and never a
-- ticket: nothing launches from it, and no brief carries its text.
-- `archive_text` is its full-text index, kept in step by the triggers.
CREATE TABLE archive (
    id      INTEGER PRIMARY KEY,
    repo    TEXT    NOT NULL,
    issue   INTEGER NOT NULL,
    comment INTEGER NOT NULL CHECK (comment IN (0, 1)),
    title   TEXT    NOT NULL,
    author  TEXT    NOT NULL,
    body    TEXT    NOT NULL,
    url     TEXT    NOT NULL UNIQUE
) STRICT;
CREATE INDEX archive_issue ON archive (repo, issue);
CREATE VIRTUAL TABLE archive_text USING fts5 (
    title, body, content = 'archive', content_rowid = 'id'
);
CREATE TRIGGER archive_indexed AFTER INSERT ON archive BEGIN
    INSERT INTO archive_text (rowid, title, body) VALUES (new.id, new.title, new.body);
END;
CREATE TRIGGER archive_unindexed AFTER DELETE ON archive BEGIN
    INSERT INTO archive_text (archive_text, rowid, title, body)
    VALUES ('delete', old.id, old.title, old.body);
END;
