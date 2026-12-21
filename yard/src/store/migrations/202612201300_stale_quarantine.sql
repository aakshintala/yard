-- t-1228: quarantine entry files on a repo's main whose first line names a
-- closed ticket, as the merge step last read main (repos.md section 2,
-- "Quarantine entries need an open ticket"). The merge step replaces a
-- repo's rows each time it reads main's quarantine; `yard status` lists them
-- so each is repointed at an open ticket or deleted.

CREATE TABLE stale_quarantine (
    repo    TEXT    NOT NULL,
    path    TEXT    NOT NULL,
    ticket  INTEGER NOT NULL,
    seen_at INTEGER NOT NULL,
    PRIMARY KEY (repo, path)
) STRICT;
