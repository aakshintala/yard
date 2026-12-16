-- t-891: who a post to `all` was for, recorded when it was written, so
-- `yard wait` and `yard read --for` select by it rather than by the
-- topic's members now. A post to `all` in a topic records its topic's
-- members after the write's own changes, and the names it tags or copies;
-- one in no topic, or a root, records the configured roles and the owner.
-- A post to a name records nothing: it is that name's.
CREATE TABLE post_recipients (
    post INTEGER NOT NULL REFERENCES posts (id),
    name TEXT    NOT NULL,
    PRIMARY KEY (post, name)
) STRICT, WITHOUT ROWID;

-- The posts to `all` in a topic written before this take the topic's
-- members now and the names they tag or copy. A post to `all` in no topic
-- from before records nothing and stays for every name: which roles were
-- configured then is not in the store.
INSERT OR IGNORE INTO post_recipients (post, name)
SELECT p.id, m.name FROM posts p JOIN topic_members m ON m.topic = p.topic
WHERE p.addressee = 'all' AND p.topic IS NOT NULL;

INSERT OR IGNORE INTO post_recipients (post, name)
SELECT p.id, t.value FROM posts p, json_each(p.tags) t
WHERE p.addressee = 'all' AND p.topic IS NOT NULL;

INSERT OR IGNORE INTO post_recipients (post, name)
SELECT p.id, c.value FROM posts p, json_each(p.cc) c
WHERE p.addressee = 'all' AND p.topic IS NOT NULL;
