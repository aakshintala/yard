-- The page a role's post carries (docs/design/pages.md, "A page on a post").
-- Apart from `posts`, so that no read of a list of posts loads page data.
-- A row is written with its post and never changed.
CREATE TABLE post_pages (
    post      INTEGER PRIMARY KEY REFERENCES posts (id),
    -- The filled page, JSON v1, at most 512 KiB.
    page      TEXT    NOT NULL,
    -- Its plain form, for a reader that draws no page.
    page_text TEXT    NOT NULL
) STRICT;
