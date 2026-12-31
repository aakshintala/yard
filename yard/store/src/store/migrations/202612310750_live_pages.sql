-- Named live pages (docs/design/pages.md, "Named pages"): one row for each
-- page a role keeps. `page` is the checked file as it was sent, its queries
-- included. No figures are kept here.
CREATE TABLE live_pages (
    name       TEXT PRIMARY KEY,
    role       TEXT NOT NULL,
    page       TEXT NOT NULL,
    revision   INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
