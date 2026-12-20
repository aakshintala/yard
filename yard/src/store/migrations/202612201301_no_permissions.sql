-- t-1185 (slice 2 of t-1183): the permission prompt path is gone, so its
-- store goes with it (docs/design/harness.md, section 4).
--
-- `permission_requests` is dropped with its rows: nothing reads a request
-- now, and every one had expired. `activations.permissions_refused` and
-- `push_settings.permission` are read by nothing and dropped.
--
-- The post kind `permission` is gone from the code. A card of old stays
-- in history as a plain `post`, recorded as the root of its thread so its
-- replies (the "Not answered" resolution) stay in it; every such thread was
-- resolved when its request expired, so none comes back into Needs you.
-- The posts table's kind CHECK still allows the word, which SQLite cannot
-- alter without a rebuild: nothing writes it.

DROP INDEX IF EXISTS permission_requests_waiting;
DROP TABLE permission_requests;

ALTER TABLE activations DROP COLUMN permissions_refused;
ALTER TABLE push_settings DROP COLUMN permission;

INSERT OR IGNORE INTO topic_roots (root)
SELECT id FROM posts WHERE kind = 'permission' AND topic IS NULL;
UPDATE posts SET kind = 'post' WHERE kind = 'permission';
