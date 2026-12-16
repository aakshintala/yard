-- t-696: the board is a chat between peers (console-api.md, The board,
-- Subscriptions). A thread's members become its subscribers: a muted member
-- is not subscribed, and who added a name is no longer kept. Whether a post
-- is a thread's root no longer hangs on who is subscribed, since a thread
-- may lose every subscriber: `topic_roots` holds each root.
CREATE TABLE topic_roots (
    root INTEGER PRIMARY KEY REFERENCES posts (id)
) STRICT;

INSERT INTO topic_roots (root) SELECT DISTINCT topic FROM topic_members;

CREATE TABLE subscriptions (
    topic INTEGER NOT NULL REFERENCES topic_roots (root),
    name  TEXT    NOT NULL,
    since INTEGER NOT NULL,
    PRIMARY KEY (topic, name)
) STRICT;

CREATE INDEX subscriptions_name ON subscriptions (name);

INSERT INTO subscriptions (topic, name, since)
SELECT topic, name, since FROM topic_members WHERE muted = 0;

DROP TABLE topic_members;
