-- Keep the badge candidates current at write time, including a closed
-- thread read after a reply. The view uses the same listability rule as
-- live_topics; callers restrict it to a single root on each write.
CREATE VIEW console_live_candidates AS
SELECT r.id AS root FROM posts r
WHERE r.topic IS NULL AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
AND (
  NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
    ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
     OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')))
  OR EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = r.id)
  OR (EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner')
      AND (EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id AND p.sender <> 'owner'
                    AND p.kind NOT IN ('event', 'closed')
                    AND p.id > COALESCE((SELECT d.post FROM reads d WHERE d.topic = r.id), 0)
                    AND p.id > COALESCE((SELECT c.id FROM posts c WHERE c.topic = r.id AND
                      ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
                       OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')) ORDER BY c.id DESC LIMIT 1), 0))
        OR EXISTS (SELECT 1 FROM posts p JOIN reactions x ON x.post_id = p.id
                    WHERE (p.id = r.id OR p.topic = r.id) AND p.sender = 'owner' AND x."by" <> 'owner'
                    AND x.at > COALESCE((SELECT d.at FROM reads d WHERE d.topic = r.id), 0)
                    AND x.at > COALESCE((SELECT c.at FROM posts c WHERE c.topic = r.id AND
                      ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
                       OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')) ORDER BY c.id DESC LIMIT 1), 0))))
);

DELETE FROM live_roots WHERE NOT EXISTS (SELECT 1 FROM console_live_candidates c WHERE c.root = live_roots.root);

DROP TRIGGER live_root_posted;
CREATE TRIGGER live_root_posted AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL BEGIN
    INSERT OR IGNORE INTO live_roots SELECT root FROM console_live_candidates WHERE root = NEW.topic;
END;

DROP TRIGGER live_root_moved;
CREATE TRIGGER live_root_moved AFTER UPDATE OF topic, sender, kind ON posts
WHEN NEW.topic IS NOT NULL BEGIN
    INSERT OR IGNORE INTO live_roots SELECT root FROM console_live_candidates WHERE root = NEW.topic;
END;

DROP TRIGGER live_root_reacted;
CREATE TRIGGER live_root_reacted AFTER INSERT ON reactions BEGIN
    INSERT OR IGNORE INTO live_roots SELECT c.root FROM console_live_candidates c
      JOIN posts p ON c.root = COALESCE(p.topic, p.id) WHERE p.id = NEW.post_id;
END;

DROP TRIGGER live_root_subscribed;
CREATE TRIGGER live_root_subscribed AFTER INSERT ON subscriptions BEGIN
    INSERT OR IGNORE INTO live_roots SELECT root FROM console_live_candidates WHERE root = NEW.topic;
END;

CREATE TRIGGER live_root_read_insert AFTER INSERT ON reads BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
      AND NOT EXISTS (SELECT 1 FROM console_live_candidates WHERE root = NEW.topic);
END;
CREATE TRIGGER live_root_read_update AFTER UPDATE ON reads BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
      AND NOT EXISTS (SELECT 1 FROM console_live_candidates WHERE root = NEW.topic);
END;

-- A Direct thread split changes both the source and destination timestamps.
CREATE TRIGGER topic_last_moved AFTER UPDATE OF topic ON posts
WHEN OLD.topic IS NOT NEW.topic BEGIN
    UPDATE topic_last SET last_at = COALESCE(
      (SELECT p.at FROM posts p WHERE p.topic = topic_last.root AND p.kind NOT IN ('event', 'closed') ORDER BY p.id DESC LIMIT 1),
      (SELECT r.at FROM posts r WHERE r.id = topic_last.root))
    WHERE root IN (OLD.topic, NEW.topic);
END;
