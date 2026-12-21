-- t-1189: materialize General's eligible roots at write time, so resolved
-- yardd notices do not add candidate checks to each nav read.
CREATE TABLE console_general_last (
    root INTEGER PRIMARY KEY REFERENCES posts (id),
    last_at INTEGER NOT NULL
) STRICT;
CREATE INDEX console_general_last_at ON console_general_last (last_at DESC);

-- This predicate matches the General notice eligibility in general_last.
-- topic_last's own triggers keep the placement and last_at fields current.
CREATE VIEW console_general_visible_now AS
SELECT l.root, l.last_at FROM topic_last l JOIN posts r ON r.id = l.root
WHERE l.work IS NULL AND l.owner_sub = 1 AND l.direct_role IS NULL
  AND (r.sender <> 'yardd'
    OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id
               AND p.kind NOT IN ('event', 'closed') AND p.sender <> 'yardd')
    OR (r.kind = 'alert' AND NOT EXISTS
        (SELECT 1 FROM posts e WHERE e.topic = r.id AND e.kind = 'event'
         AND ((e.sender = 'yardd' AND e.detail = 'card resolved')
           OR (e.sender = 'owner' AND e.detail = 'alert dismissed'))))
    OR (r.kind IN ('question', 'park') AND NOT EXISTS
        (SELECT 1 FROM posts c WHERE c.topic = r.id AND
          ((c.kind = 'answer' AND NOT EXISTS
             (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
           OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))))
    OR (NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
          ((c.kind = 'answer' AND NOT EXISTS
             (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
           OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')))
        AND EXISTS (SELECT 1 FROM posts q WHERE q.topic = r.id
          AND q.kind = 'question' AND q.addressee = 'owner'
          AND NOT EXISTS (SELECT 1 FROM posts a WHERE a.topic = r.id
                          AND a.kind = 'answer' AND a.reply_to = q.id))));

INSERT INTO console_general_last SELECT root, last_at FROM console_general_visible_now;

CREATE TRIGGER console_general_topic_insert AFTER INSERT ON topic_last BEGIN
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now WHERE root = NEW.root;
END;
CREATE TRIGGER console_general_topic_update AFTER UPDATE ON topic_last BEGIN
    DELETE FROM console_general_last WHERE root = OLD.root;
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now WHERE root = NEW.root;
END;
CREATE TRIGGER console_general_topic_delete AFTER DELETE ON topic_last BEGIN
    DELETE FROM console_general_last WHERE root = OLD.root;
END;
CREATE TRIGGER console_general_post_insert AFTER INSERT ON posts WHEN NEW.topic IS NOT NULL BEGIN
    DELETE FROM console_general_last WHERE root = NEW.topic;
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now WHERE root = NEW.topic;
END;
CREATE TRIGGER console_general_post_update AFTER UPDATE ON posts BEGIN
    DELETE FROM console_general_last WHERE root IN (COALESCE(OLD.topic, OLD.id), COALESCE(NEW.topic, NEW.id));
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now
        WHERE root IN (COALESCE(OLD.topic, OLD.id), COALESCE(NEW.topic, NEW.id));
END;
CREATE TRIGGER console_general_post_delete AFTER DELETE ON posts WHEN OLD.topic IS NOT NULL BEGIN
    DELETE FROM console_general_last WHERE root = OLD.topic;
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now WHERE root = OLD.topic;
END;
