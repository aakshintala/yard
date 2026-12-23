-- t-1512: `turn` marks a post from yardd to one role that only tells it to
-- take a turn (D-1512-1). The writer sets it; no read matches text. The
-- owner's reads count such a post nowhere, so a thread's newest post and
-- time pass over it. Posts stored before stay as they are.
ALTER TABLE posts ADD COLUMN turn INTEGER NOT NULL DEFAULT 0;

DROP VIEW IF EXISTS topic_page_facts;
CREATE VIEW topic_page_facts AS
SELECT r.id AS root,
    COALESCE((SELECT p.id FROM posts p WHERE p.topic = r.id
        AND p.kind NOT IN ('event', 'closed') AND p.turn = 0
        ORDER BY p.id DESC LIMIT 1), r.id) AS last_id,
    (SELECT c.id FROM posts c WHERE c.topic = r.id AND
        ((c.kind = 'answer' AND NOT EXISTS
            (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
         OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))
        ORDER BY c.id DESC LIMIT 1) AS closed_id,
    COALESCE((SELECT d.post FROM reads d WHERE d.topic = r.id), 0) AS read_id
FROM posts r WHERE r.topic IS NULL;

DROP TRIGGER IF EXISTS topic_last_made;
CREATE TRIGGER topic_last_made AFTER INSERT ON topic_roots BEGIN
    INSERT OR REPLACE INTO topic_last
        (root, work, last_at, owner_sub, direct_role, last_id, closed_id, read_id)
    SELECT r.id, r.work,
        COALESCE((SELECT p.at FROM posts p WHERE p.topic = r.id
            AND p.kind NOT IN ('event', 'closed') AND p.turn = 0
            ORDER BY p.id DESC LIMIT 1), r.at),
        0, NULL, f.last_id, f.closed_id, f.read_id
    FROM posts r JOIN topic_page_facts f ON f.root = r.id WHERE r.id = NEW.root;
END;

DROP TRIGGER IF EXISTS topic_last_posted;
CREATE TRIGGER topic_last_posted AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL AND NEW.kind NOT IN ('event', 'closed') AND NEW.turn = 0 BEGIN
    UPDATE topic_last SET last_at = NEW.at WHERE root = NEW.topic;
END;

DROP TRIGGER IF EXISTS topic_last_moved;
CREATE TRIGGER topic_last_moved AFTER UPDATE OF topic ON posts
WHEN OLD.topic IS NOT NEW.topic BEGIN
    UPDATE topic_last SET last_at = COALESCE(
        (SELECT p.at FROM posts p WHERE p.topic = topic_last.root
            AND p.kind NOT IN ('event', 'closed') AND p.turn = 0 ORDER BY p.id DESC LIMIT 1),
        (SELECT r.at FROM posts r WHERE r.id = topic_last.root))
    WHERE root IN (OLD.topic, NEW.topic);
END;

-- A stand-up's close hides nothing from the owner: its chair closes right
-- after the summary. The candidates and the two settling triggers say so.
DROP VIEW IF EXISTS console_live_candidates;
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
        AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = NEW.topic)
        AND NOT (EXISTS (SELECT 1 FROM standups s WHERE s.topic = NEW.topic)
            AND EXISTS (SELECT 1 FROM console_live_candidates c WHERE c.root = NEW.topic));
END;
