-- Restore a topic when a settling post is removed or changed, and seek the
-- current build window and the checks of recently merged tickets.
CREATE TRIGGER live_root_post_deleted AFTER DELETE ON posts
WHEN OLD.topic IS NOT NULL BEGIN
    INSERT OR IGNORE INTO live_roots SELECT root FROM console_live_candidates WHERE root = OLD.topic;
END;
DROP TRIGGER live_root_moved;
CREATE TRIGGER live_root_moved AFTER UPDATE OF topic, sender, kind, detail, reply_to ON posts BEGIN
    INSERT OR IGNORE INTO live_roots SELECT root FROM console_live_candidates WHERE root IN (OLD.topic, NEW.topic);
END;
CREATE INDEX builds_freed_taken ON builds (freed_ms, taken_ms);
CREATE INDEX builds_check_ticket ON builds (ticket) WHERE kind = 'check';
