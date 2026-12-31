-- t-3351: a question asked in a settled thread reopens it
-- (docs/design/console-api/board.md, "One question's own state"). A closing
-- post counts only while no later `thread reopened` event of `yardd` follows
-- it. No row changes: the two views are written again with that one test, and
-- a store with no such event reads exactly as before. The index keeps the
-- test from walking a thread's posts.
CREATE INDEX posts_reopened ON posts (topic, id)
    WHERE kind = 'event' AND sender = 'yardd' AND detail = 'thread reopened';

DROP VIEW topic_page_facts;
CREATE VIEW topic_page_facts AS
SELECT r.id AS root,
    COALESCE((SELECT p.id FROM posts p WHERE p.topic = r.id
        AND p.kind NOT IN ('event', 'closed') AND p.turn = 0
        ORDER BY p.id DESC LIMIT 1), r.id) AS last_id,
    (SELECT c.id FROM posts c WHERE c.topic = r.id AND
        ((c.kind = 'answer' AND NOT EXISTS
            (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
         OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))
        AND NOT EXISTS (SELECT 1 FROM posts o WHERE o.topic = c.topic AND o.id > c.id
            AND o.kind = 'event' AND o.sender = 'yardd' AND o.detail = 'thread reopened')
        ORDER BY c.id DESC LIMIT 1) AS closed_id,
    COALESCE((SELECT d.post FROM reads d WHERE d.topic = r.id), 0) AS read_id
FROM posts r WHERE r.topic IS NULL;

DROP VIEW console_live_candidates;
CREATE VIEW console_live_candidates AS
SELECT r.id AS root FROM posts r
WHERE r.topic IS NULL AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
AND (
  NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
    ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
     OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))
    AND NOT EXISTS (SELECT 1 FROM posts o WHERE o.topic = c.topic AND o.id > c.id
        AND o.kind = 'event' AND o.sender = 'yardd' AND o.detail = 'thread reopened'))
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
