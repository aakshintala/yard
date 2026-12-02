-- Topics: a question or a note and every post that replies to it. Two new
-- kinds, `reply` and `closed`, and a `topic` column holding the root's id on
-- each `reply`, `answer` and `closed`. Every existing answer replies to its
-- question, so its topic is its `reply_to`; every other existing row has
-- none. A topic is closed once an `answer` or a `closed` post is in it.
-- SQLite cannot change a CHECK, so the table is rebuilt.
CREATE TABLE posts_new (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    sender    TEXT    NOT NULL,
    addressee TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'answer', 'decision', 'alert', 'report', 'note', 'reply', 'closed')),
    ticket    INTEGER REFERENCES tickets (id),
    reply_to  INTEGER REFERENCES posts_new (id),
    body      TEXT    NOT NULL,
    topic     INTEGER REFERENCES posts_new (id),
    CHECK (kind NOT IN ('answer', 'reply', 'closed') OR reply_to IS NOT NULL),
    CHECK ((kind IN ('answer', 'reply', 'closed')) = (topic IS NOT NULL))
) STRICT;
INSERT INTO posts_new (id, at, sender, addressee, kind, ticket, reply_to, body, topic)
SELECT id, at, sender, addressee, kind, ticket, reply_to, body,
       CASE kind WHEN 'answer' THEN reply_to END
FROM posts;
DROP TABLE posts;
ALTER TABLE posts_new RENAME TO posts;
CREATE INDEX posts_reply_to ON posts (reply_to);
CREATE INDEX posts_topic ON posts (topic);
