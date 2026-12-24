-- The owner's mark that keeps a thread unread (t-1577, console-api.md,
-- Unread): beside the newest post seen on the thread's `reads` row. NULL is
-- unmarked. Each new mark takes the next number of `unread_marks`, so a view
-- says which marks it saw without a clock.
ALTER TABLE reads ADD COLUMN marked INTEGER;
CREATE INDEX reads_marked ON reads (topic) WHERE marked IS NOT NULL;
CREATE TABLE unread_marks (last INTEGER NOT NULL);
INSERT INTO unread_marks (last) VALUES (0);

-- A marked thread stays a badge candidate, followed or not, closed or not.
DROP VIEW IF EXISTS console_live_candidates;
CREATE VIEW console_live_candidates AS
SELECT r.id AS root FROM posts r
WHERE r.topic IS NULL AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
AND (
  NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
    ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
     OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')))
  OR EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = r.id)
  OR EXISTS (SELECT 1 FROM reads d CROSS JOIN posts p ON p.id = d.topic
      WHERE d.marked IS NOT NULL AND COALESCE(p.topic, p.id) = r.id)
  OR (EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner')
      AND (EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id AND p.sender <> 'owner'
                    AND p.kind NOT IN ('event', 'closed') AND p.turn = 0
                    AND p.id > COALESCE((SELECT d.post FROM reads d WHERE d.topic = r.id), 0)
                    -- In a stand-up only what is for the owner, as
                    -- `TELLS_OWNER` says it (D-1503-1).
                    AND (NOT EXISTS (SELECT 1 FROM standups s WHERE s.topic = r.id)
                      OR p.id = (SELECT s.summary FROM standups s WHERE s.topic = r.id)
                      OR p.addressee = 'owner'
                      OR EXISTS (SELECT 1 FROM json_each(p.tags) WHERE value = 'owner')
                      OR EXISTS (SELECT 1 FROM posts o WHERE o.id = p.reply_to AND o.sender = 'owner'))
                    AND (EXISTS (SELECT 1 FROM standups s WHERE s.topic = r.id) OR p.id > COALESCE((SELECT c.id FROM posts c WHERE c.topic = r.id AND
                      ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
                       OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')) ORDER BY c.id DESC LIMIT 1), 0)))
        OR EXISTS (SELECT 1 FROM posts p JOIN reactions x ON x.post_id = p.id
                    WHERE (p.id = r.id OR p.topic = r.id) AND p.sender = 'owner' AND x."by" <> 'owner'
                    AND x.at > COALESCE((SELECT d.at FROM reads d WHERE d.topic = r.id), 0)
                    AND x.at > COALESCE((SELECT c.at FROM posts c WHERE c.topic = r.id AND
                      ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
                       OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')) ORDER BY c.id DESC LIMIT 1), 0))))
);

DROP TRIGGER IF EXISTS live_root_settled;
CREATE TRIGGER live_root_settled AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL AND (
    (NEW.kind = 'answer' AND NOT EXISTS
        (SELECT 1 FROM posts q WHERE q.id = NEW.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
    OR (NEW.kind = 'event' AND NEW.sender = 'yardd' AND NEW.detail = 'card resolved'))
BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
        AND NOT EXISTS (SELECT 1 FROM reads d CROSS JOIN posts p ON p.id = d.topic
            WHERE d.marked IS NOT NULL AND COALESCE(p.topic, p.id) = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = NEW.topic)
        AND NOT (EXISTS (SELECT 1 FROM standups s WHERE s.topic = NEW.topic)
            AND EXISTS (SELECT 1 FROM console_live_candidates c WHERE c.root = NEW.topic));
END;

DROP TRIGGER IF EXISTS live_root_resolved;
CREATE TRIGGER live_root_resolved AFTER UPDATE OF detail ON posts
WHEN NEW.topic IS NOT NULL AND NEW.kind = 'event' AND NEW.sender = 'yardd'
    AND NEW.detail = 'card resolved' AND OLD.detail IS NOT 'card resolved'
BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
        AND NOT EXISTS (SELECT 1 FROM reads d CROSS JOIN posts p ON p.id = d.topic
            WHERE d.marked IS NOT NULL AND COALESCE(p.topic, p.id) = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = NEW.topic)
        AND NOT (EXISTS (SELECT 1 FROM standups s WHERE s.topic = NEW.topic)
            AND EXISTS (SELECT 1 FROM console_live_candidates c WHERE c.root = NEW.topic));
END;

DROP TRIGGER IF EXISTS live_root_read_insert;
CREATE TRIGGER live_root_read_insert AFTER INSERT ON reads BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
      AND NOT EXISTS (SELECT 1 FROM console_live_candidates WHERE root = NEW.topic);
    -- Not OR IGNORE: the outer upsert's conflict rule would replace it.
    INSERT INTO live_roots SELECT root FROM console_live_candidates c
      WHERE NEW.marked IS NOT NULL
        AND c.root = (SELECT COALESCE(topic, id) FROM posts WHERE id = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM live_roots l WHERE l.root = c.root);
END;
DROP TRIGGER IF EXISTS live_root_read_update;
CREATE TRIGGER live_root_read_update AFTER UPDATE ON reads BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
      AND NOT EXISTS (SELECT 1 FROM console_live_candidates WHERE root = NEW.topic);
    -- Not OR IGNORE: the outer upsert's conflict rule would replace it.
    INSERT INTO live_roots SELECT root FROM console_live_candidates c
      WHERE NEW.marked IS NOT NULL
        AND c.root = (SELECT COALESCE(topic, id) FROM posts WHERE id = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM live_roots l WHERE l.root = c.root);
END;
