-- A new post kind `action`: a press of a console button or `yard pause`
-- (console-api.md, ticket 7), with `headline`, which only an action post
-- carries so far: its body, one plain line. The `posts` kind CHECK is rebuilt as in
-- 202612031900_topic_members, keeping its columns and CHECKs, setting aside and
-- putting back the rows that reference posts, among them an owner-session
-- decision's `topic` and each topic's members.
CREATE TEMP TABLE aside_fired (id INTEGER PRIMARY KEY, fired_post INTEGER NOT NULL);
INSERT INTO aside_fired SELECT id, fired_post FROM commitments WHERE fired_post IS NOT NULL;
UPDATE commitments SET fired_post = NULL WHERE fired_post IS NOT NULL;
CREATE TEMP TABLE aside_misses AS SELECT * FROM misses;
DELETE FROM misses;
CREATE TEMP TABLE aside_writes AS SELECT * FROM owner_writes;
DELETE FROM owner_writes;
CREATE TEMP TABLE aside_decisions AS SELECT * FROM decisions WHERE topic IS NOT NULL;
DELETE FROM decisions WHERE topic IS NOT NULL;
CREATE TEMP TABLE aside_members AS SELECT * FROM topic_members;
DELETE FROM topic_members;

CREATE TABLE posts_new (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    sender    TEXT    NOT NULL,
    addressee TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'answer', 'decision', 'alert', 'report', 'note', 'reply', 'closed', 'due', 'park', 'event', 'action')),
    ticket    INTEGER REFERENCES tickets (id),
    reply_to  INTEGER REFERENCES posts_new (id),
    body      TEXT    NOT NULL,
    topic     INTEGER REFERENCES posts_new (id),
    tags      TEXT    NOT NULL DEFAULT '[]',
    cc        TEXT    NOT NULL DEFAULT '[]',
    headline  TEXT,
    CHECK (kind NOT IN ('answer', 'reply', 'closed') OR reply_to IS NOT NULL),
    CHECK (kind NOT IN ('answer', 'reply', 'closed', 'event') OR topic IS NOT NULL),
    CHECK (kind IN ('answer', 'reply', 'closed', 'event', 'question') OR topic IS NULL)
) STRICT;
INSERT INTO posts_new (id, at, sender, addressee, kind, ticket, reply_to, body, topic, tags, cc)
SELECT id, at, sender, addressee, kind, ticket, reply_to, body, topic, tags, cc
FROM posts;
DROP TABLE posts;
ALTER TABLE posts_new RENAME TO posts;
CREATE INDEX posts_reply_to ON posts (reply_to);
CREATE INDEX posts_topic ON posts (topic);
CREATE INDEX posts_at ON posts (at);

UPDATE commitments SET fired_post = (SELECT fired_post FROM aside_fired WHERE aside_fired.id = commitments.id)
WHERE id IN (SELECT id FROM aside_fired);
INSERT INTO misses SELECT * FROM aside_misses;
INSERT INTO owner_writes SELECT * FROM aside_writes;
INSERT INTO decisions SELECT * FROM aside_decisions;
INSERT INTO topic_members SELECT * FROM aside_members;
DROP TABLE aside_fired;
DROP TABLE aside_misses;
DROP TABLE aside_writes;
DROP TABLE aside_decisions;
DROP TABLE aside_members;
