-- Reactions (docs/design/console-api.md, Amendment 2026-12-08 (22),
-- "Reactions", ticket 64, D-448-1).
--
-- `reactions`: one row per post, reactor and emoji; `at` is when it was
-- made. Reacting twice with the same emoji keeps the first row.
CREATE TABLE reactions (
    post_id INTEGER NOT NULL REFERENCES posts (id),
    "by"    TEXT    NOT NULL,
    emoji   TEXT    NOT NULL,
    at      INTEGER NOT NULL,
    PRIMARY KEY (post_id, "by", emoji)
) STRICT;

-- `reaction_windows`: a post whose author, a configured role, is owed one
-- item for reactions made since `opened_at`. The window opens at the first
-- such reaction and does not restart; yardd's tick sends the item once it
-- is 5 seconds old and deletes the row.
CREATE TABLE reaction_windows (
    post_id   INTEGER PRIMARY KEY REFERENCES posts (id),
    opened_at INTEGER NOT NULL
) STRICT;
