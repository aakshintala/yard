-- The ticket page's `threads[]` finds the posts naming `t-<n>` by a word
-- lookup, not a scan of every post. `post_names` holds a row, at the post's
-- id, for each post whose body has `t-` in it, with `t-` written `yardt` so
-- that `t-45` is the one word `yardt45`. The read checks each body it finds,
-- so the index only has to miss none. The triggers keep it in the
-- transaction of each write; the posts already stored are indexed here.
CREATE VIRTUAL TABLE post_names USING fts5 (
    body,
    content = '',
    contentless_delete = 1,
    tokenize = "unicode61 categories 'L* N*'"
);

CREATE TRIGGER post_names_added AFTER INSERT ON posts
WHEN instr(new.body, 't-') > 0 BEGIN
    INSERT INTO post_names (rowid, body) VALUES (new.id, replace(new.body, 't-', 'yardt'));
END;

CREATE TRIGGER post_names_changed AFTER UPDATE OF body ON posts BEGIN
    DELETE FROM post_names WHERE rowid = old.id;
    INSERT INTO post_names (rowid, body)
    SELECT new.id, replace(new.body, 't-', 'yardt') WHERE instr(new.body, 't-') > 0;
END;

CREATE TRIGGER post_names_gone AFTER DELETE ON posts BEGIN
    DELETE FROM post_names WHERE rowid = old.id;
END;

INSERT INTO post_names (rowid, body)
SELECT id, replace(body, 't-', 'yardt') FROM posts WHERE instr(body, 't-') > 0;
