-- t-1204: long-lived entries, edited in place with every version kept
-- (roles.md, section 2d). One row per write of an entry, in write order:
-- `kind` 'set' holds a version (`version` 1, 2, ... per scope and name, and
-- its `text`); 'end' retires the entry and holds no version or text. A
-- later 'set' revives an ended entry (D-1204-1). The entry's state is its
-- newest row. `scope` is `all`, a repo (`owner/name`) or a role.

CREATE TABLE entry_rows (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    scope   TEXT    NOT NULL,
    name    TEXT    NOT NULL,
    kind    TEXT    NOT NULL CHECK (kind IN ('set', 'end')),
    version INTEGER,
    text    TEXT,
    by      TEXT    NOT NULL,
    why     TEXT,
    at      INTEGER NOT NULL,
    CHECK ((kind = 'set') = (version IS NOT NULL)),
    CHECK ((kind = 'set') = (text IS NOT NULL)),
    CHECK (kind = 'set' OR why IS NOT NULL)
) STRICT;

CREATE UNIQUE INDEX entry_rows_version ON entry_rows (scope, name, version)
    WHERE version IS NOT NULL;
CREATE INDEX entry_rows_entry ON entry_rows (scope, name, id);
