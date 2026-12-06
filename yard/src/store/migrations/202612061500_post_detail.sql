-- A post's detail (console-api.md Amendment 14, D-329-1): what `yardd` puts
-- under "Show the detail", kept apart from the text it composes. Only
-- `yardd` writes it; NULL on every other post and on posts from before it.
ALTER TABLE posts ADD COLUMN detail TEXT;
