-- t-891: who a post was for, recorded when it was written, so `yard wait`
-- and `yard read --for` select by it rather than by the subscriptions now.
-- A post in a thread records the thread's subscribers after the write's own
-- changes, and the names it tags; one to `all` in no thread records the
-- configured roles and the owner.
CREATE TABLE post_recipients (
    post INTEGER NOT NULL REFERENCES posts (id),
    name TEXT    NOT NULL,
    PRIMARY KEY (post, name)
) STRICT, WITHOUT ROWID;

-- A post in a thread written before this takes the thread's subscribers
-- now and the names it tags. A post to `all` in no thread from before
-- records nothing and stays for every name: which roles were configured
-- then is not in the store.
INSERT OR IGNORE INTO post_recipients (post, name)
SELECT p.id, s.name FROM posts p JOIN subscriptions s ON s.topic = p.topic
WHERE p.topic IS NOT NULL;

INSERT OR IGNORE INTO post_recipients (post, name)
SELECT p.id, t.value FROM posts p, json_each(p.tags) t
WHERE p.topic IS NOT NULL;

INSERT OR IGNORE INTO post_recipients (post, name)
SELECT p.id, c.value FROM posts p, json_each(p.cc) c
WHERE p.topic IS NOT NULL;
