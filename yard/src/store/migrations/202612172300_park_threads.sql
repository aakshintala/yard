-- t-697: a park opens no board thread (console-api.md, "A stop's notice";
-- console-api 82). The threads `yardd` opened for parks before this stay
-- stored, readable and searchable, but nobody is subscribed to them any
-- more, so they add to no count and no Needs you. A name that posts in one
-- is subscribed again, as in any thread. Each is recorded as a root, so a
-- reply still finds its thread.
INSERT OR IGNORE INTO topic_roots (root)
SELECT id FROM posts WHERE kind = 'park' AND topic IS NULL;

DELETE FROM subscriptions
WHERE topic IN (SELECT id FROM posts WHERE kind = 'park' AND topic IS NULL);
