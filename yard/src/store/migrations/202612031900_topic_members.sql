-- Threads with several members (docs/design/console-api.md, amendment 2 of
-- 2026-12-03, ticket 12). `topic_members` holds who may write in a topic;
-- `posts.tags` and `posts.cc` hold the names a post tagged and copied in, as
-- JSON arrays. A new kind `event`, written only by `yardd` inside a topic,
-- and a question may now sit inside a topic, so `topic` is set on a
-- `question` or `event` too: the kind and topic CHECKs are rebuilt, as in
-- 202612031500_parks, setting aside the rows that reference posts.
-- Edited in place by t-143 to set `decisions.topic` aside too. That is safe
-- because `Store::migrate_with` tracks an applied migration by name alone
-- (`migrations (name, applied_at)`, no checksum), and no store had applied
-- this file.
CREATE TEMP TABLE aside_fired (id INTEGER PRIMARY KEY, fired_post INTEGER NOT NULL);
INSERT INTO aside_fired SELECT id, fired_post FROM commitments WHERE fired_post IS NOT NULL;
UPDATE commitments SET fired_post = NULL WHERE fired_post IS NOT NULL;
CREATE TEMP TABLE aside_misses AS SELECT * FROM misses;
DELETE FROM misses;
CREATE TEMP TABLE aside_writes AS SELECT * FROM owner_writes;
DELETE FROM owner_writes;
CREATE TEMP TABLE aside_decisions AS SELECT * FROM decisions WHERE topic IS NOT NULL;
DELETE FROM decisions WHERE topic IS NOT NULL;

CREATE TABLE posts_new (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    sender    TEXT    NOT NULL,
    addressee TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'answer', 'decision', 'alert', 'report', 'note', 'reply', 'closed', 'due', 'park', 'event')),
    ticket    INTEGER REFERENCES tickets (id),
    reply_to  INTEGER REFERENCES posts_new (id),
    body      TEXT    NOT NULL,
    topic     INTEGER REFERENCES posts_new (id),
    tags      TEXT    NOT NULL DEFAULT '[]',
    cc        TEXT    NOT NULL DEFAULT '[]',
    CHECK (kind NOT IN ('answer', 'reply', 'closed') OR reply_to IS NOT NULL),
    CHECK (kind NOT IN ('answer', 'reply', 'closed', 'event') OR topic IS NOT NULL),
    CHECK (kind IN ('answer', 'reply', 'closed', 'event', 'question') OR topic IS NULL)
) STRICT;
INSERT INTO posts_new (id, at, sender, addressee, kind, ticket, reply_to, body, topic)
SELECT id, at, sender, addressee, kind, ticket, reply_to, body, topic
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
DROP TABLE aside_fired;
DROP TABLE aside_misses;
DROP TABLE aside_writes;
DROP TABLE aside_decisions;

-- `since` orders the members: join order, ties broken by name. `muted` is
-- the owner's, set by the console (ticket 15).
CREATE TABLE topic_members (
    topic    INTEGER NOT NULL REFERENCES posts (id),
    name     TEXT    NOT NULL,
    since    INTEGER NOT NULL,
    added_by TEXT    NOT NULL,
    muted    INTEGER NOT NULL DEFAULT 0 CHECK (muted IN (0, 1)),
    PRIMARY KEY (topic, name)
) STRICT;
CREATE INDEX topic_members_name ON topic_members (name);

-- Every existing topic: its author and addressee from its start, and in a
-- topic for `all` each writer from its first post. An alert from before
-- this migration is no topic and gets none.
INSERT INTO topic_members (topic, name, since, added_by)
SELECT id, sender, at, sender FROM posts
WHERE topic IS NULL AND kind IN ('question', 'note', 'park');
INSERT OR IGNORE INTO topic_members (topic, name, since, added_by)
SELECT id, addressee, at, sender FROM posts
WHERE topic IS NULL AND kind IN ('question', 'note', 'park') AND addressee <> 'all';
INSERT OR IGNORE INTO topic_members (topic, name, since, added_by)
SELECT w.topic, w.sender, MIN(w.at), w.sender
FROM posts w JOIN posts r ON r.id = w.topic
WHERE r.addressee = 'all'
GROUP BY w.topic, w.sender;
