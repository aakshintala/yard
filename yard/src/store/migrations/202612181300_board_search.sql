-- t-315: the console's search by words (console-api.md, Search). One
-- full-text table, `board_text`, holds a row per post that is not an
-- `event` (nor an old `closed` post, left out of reads) at rowid `id * 2`,
-- and a row per ticket at rowid `id * 2 + 1`. A post's `title` is the title
-- its thread is known by when it is a root (the stored title, else the
-- first line of its body, or of a question's title, fitted to 140 bytes
-- as Post::headline() fits it); its `text` is its
-- body, a question's text values, and the names of its files that are not
-- removed. A ticket's `title` is its id and title; its `text` its body.
-- Case and accents are folded by the tokenizer. The triggers keep it in
-- the transaction of each write; the rows already stored are indexed here.

CREATE VIRTUAL TABLE board_text USING fts5 (
    title,
    text,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE VIEW board_post_rows (id, title, text) AS
SELECT id,
       coalesce(title, CASE WHEN length(CAST(line AS BLOB)) > 140
                         THEN CAST(substr(CAST(line AS BLOB), 1, 137) AS TEXT) ELSE line END),
       coalesce(text, '')
         || coalesce((SELECT ' ' || group_concat(f.name, ' ') FROM files f
                      WHERE f.post = q.id AND f.removed = 0), '')
FROM (
    SELECT id, title, head, text, trim(substr(head, 1, instr(head || char(10), char(10)) - 1)) AS line FROM (
    SELECT p.id, p.title,
           CASE WHEN p.kind = 'question' AND json_valid(p.body)
                THEN coalesce(json_extract(p.body, '$.title'), '')
                ELSE p.body END AS head,
           CASE WHEN p.kind = 'question' AND json_valid(p.body)
                THEN (SELECT group_concat(t.value, ' ') FROM json_tree(p.body) t
                      WHERE t.type = 'text')
                ELSE p.body END AS text
    FROM posts p
    WHERE p.kind NOT IN ('event', 'closed')
    )
) q;

CREATE VIEW board_ticket_rows (id, title, text) AS
SELECT id, 't-' || id || ' ' || title, body FROM tickets;

CREATE TRIGGER board_post_added AFTER INSERT ON posts BEGIN
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id = new.id;
END;

CREATE TRIGGER board_post_changed AFTER UPDATE OF body, kind, title ON posts BEGIN
    DELETE FROM board_text WHERE rowid = old.id * 2;
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id = new.id;
END;

CREATE TRIGGER board_post_gone AFTER DELETE ON posts BEGIN
    DELETE FROM board_text WHERE rowid = old.id * 2;
END;

CREATE TRIGGER board_file_added AFTER INSERT ON files WHEN new.post IS NOT NULL BEGIN
    DELETE FROM board_text WHERE rowid = new.post * 2;
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id = new.post;
END;

CREATE TRIGGER board_file_changed AFTER UPDATE OF post, name, removed ON files BEGIN
    DELETE FROM board_text WHERE rowid IN (old.post * 2, new.post * 2);
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id IN (old.post, new.post);
END;

CREATE TRIGGER board_file_gone AFTER DELETE ON files WHEN old.post IS NOT NULL BEGIN
    DELETE FROM board_text WHERE rowid = old.post * 2;
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id = old.post;
END;

CREATE TRIGGER board_ticket_added AFTER INSERT ON tickets BEGIN
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2 + 1, title, text FROM board_ticket_rows WHERE id = new.id;
END;

CREATE TRIGGER board_ticket_changed AFTER UPDATE OF title, body ON tickets BEGIN
    DELETE FROM board_text WHERE rowid = old.id * 2 + 1;
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2 + 1, title, text FROM board_ticket_rows WHERE id = new.id;
END;

CREATE TRIGGER board_ticket_gone AFTER DELETE ON tickets BEGIN
    DELETE FROM board_text WHERE rowid = old.id * 2 + 1;
END;

INSERT INTO board_text (rowid, title, text)
SELECT id * 2, title, text FROM board_post_rows;

INSERT INTO board_text (rowid, title, text)
SELECT id * 2 + 1, title, text FROM board_ticket_rows;
