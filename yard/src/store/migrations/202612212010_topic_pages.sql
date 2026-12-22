-- t-1322: page cursors and marks, maintained before a reader asks for them.
ALTER TABLE topic_last ADD COLUMN last_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE topic_last ADD COLUMN closed_id INTEGER;
ALTER TABLE topic_last ADD COLUMN read_id INTEGER NOT NULL DEFAULT 0;

-- Also used by trigger tests as an independent recompute from source rows.
CREATE VIEW topic_page_facts AS
SELECT r.id AS root,
    COALESCE((SELECT p.id FROM posts p WHERE p.topic = r.id
        AND p.kind NOT IN ('event', 'closed') ORDER BY p.id DESC LIMIT 1), r.id) AS last_id,
    (SELECT c.id FROM posts c WHERE c.topic = r.id AND
        ((c.kind = 'answer' AND NOT EXISTS
            (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
         OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))
        ORDER BY c.id DESC LIMIT 1) AS closed_id,
    COALESCE((SELECT d.post FROM reads d WHERE d.topic = r.id), 0) AS read_id
FROM posts r WHERE r.topic IS NULL;

UPDATE topic_last SET (last_id, closed_id, read_id) =
    (SELECT last_id, closed_id, read_id FROM topic_page_facts f WHERE f.root = topic_last.root);

DROP TRIGGER topic_last_made;
CREATE TRIGGER topic_last_made AFTER INSERT ON topic_roots BEGIN
    INSERT OR REPLACE INTO topic_last
        (root, work, last_at, owner_sub, direct_role, last_id, closed_id, read_id)
    SELECT r.id, r.work,
        COALESCE((SELECT p.at FROM posts p WHERE p.topic = r.id
            AND p.kind NOT IN ('event', 'closed') ORDER BY p.id DESC LIMIT 1), r.at),
        0, NULL, f.last_id, f.closed_id, f.read_id
    FROM posts r JOIN topic_page_facts f ON f.root = r.id WHERE r.id = NEW.root;
END;

CREATE TRIGGER topic_page_posted AFTER INSERT ON posts WHEN NEW.topic IS NOT NULL BEGIN
    UPDATE topic_last SET (last_id, closed_id) =
        (SELECT last_id, closed_id FROM topic_page_facts f WHERE f.root = topic_last.root)
    WHERE root = NEW.topic;
END;

-- A moved post changes both roots. An inner question changing kind or
-- topic can also change whether an answer to it closes the enclosing topic.
CREATE TRIGGER topic_page_changed AFTER UPDATE OF topic, kind, detail, sender, reply_to ON posts BEGIN
    UPDATE topic_last SET (last_id, closed_id) =
        (SELECT last_id, closed_id FROM topic_page_facts f WHERE f.root = topic_last.root)
    WHERE root IN (OLD.topic, NEW.topic, OLD.id, NEW.id)
       OR root IN (SELECT p.topic FROM posts p WHERE p.reply_to = NEW.id AND p.kind = 'answer');
END;

CREATE TRIGGER topic_page_deleted AFTER DELETE ON posts WHEN OLD.topic IS NOT NULL BEGIN
    UPDATE topic_last SET (last_id, closed_id) =
        (SELECT last_id, closed_id FROM topic_page_facts f WHERE f.root = topic_last.root)
    WHERE root = OLD.topic;
END;

CREATE TRIGGER topic_page_read AFTER INSERT ON reads BEGIN
    UPDATE topic_last SET read_id = NEW.post WHERE root = NEW.topic;
END;
CREATE TRIGGER topic_page_reread AFTER UPDATE OF post, topic ON reads BEGIN
    UPDATE topic_last SET read_id = COALESCE((SELECT post FROM reads WHERE topic = root), 0)
    WHERE root IN (OLD.topic, NEW.topic);
END;
CREATE TRIGGER topic_page_unread AFTER DELETE ON reads BEGIN
    UPDATE topic_last SET read_id = 0 WHERE root = OLD.topic;
END;

CREATE INDEX topic_page_closed ON topic_last (closed_id DESC) WHERE closed_id IS NOT NULL;
CREATE INDEX topic_page_last ON topic_last (last_id DESC);
CREATE INDEX topic_page_owner_closed ON topic_last (closed_id DESC) WHERE owner_sub = 1 AND closed_id IS NOT NULL;
CREATE INDEX topic_page_owner_last ON topic_last (last_id DESC) WHERE owner_sub = 1;
CREATE INDEX topic_page_work_closed ON topic_last (work, closed_id DESC) WHERE closed_id IS NOT NULL;
CREATE INDEX topic_page_work_last ON topic_last (work, last_id DESC);
CREATE INDEX topic_page_direct ON topic_last (direct_role, root DESC);
CREATE INDEX topic_page_work_open ON topic_last (work, root) WHERE closed_id IS NULL;
CREATE INDEX topic_page_owner_started ON topic_last (root DESC) WHERE owner_sub = 1;
CREATE INDEX topic_page_work_started ON topic_last (work, root DESC);
CREATE INDEX topic_page_behind ON topic_last (root) WHERE owner_sub = 1 AND last_id > read_id;

-- Notice eligibility independent of subscription and placement.
CREATE VIEW topic_page_notice_visible AS
SELECT r.id AS root FROM posts r WHERE r.topic IS NULL AND (
 r.sender <> 'yardd'
 OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id AND p.kind NOT IN ('event', 'closed') AND p.sender <> 'yardd')
 OR (r.kind = 'alert' AND NOT EXISTS (SELECT 1 FROM posts e WHERE e.topic = r.id AND e.kind = 'event' AND
     ((e.sender = 'yardd' AND e.detail = 'card resolved') OR (e.sender = 'owner' AND e.detail = 'alert dismissed'))))
 OR (r.kind IN ('question', 'park') AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
     ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
      OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))))
 OR (NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
     ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
      OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')))
     AND EXISTS (SELECT 1 FROM posts q WHERE q.topic = r.id AND q.kind = 'question' AND q.addressee = 'owner'
         AND NOT EXISTS (SELECT 1 FROM posts a WHERE a.topic = r.id AND a.kind = 'answer' AND a.reply_to = q.id)))
);

CREATE TABLE topic_page_keys (
 member TEXT NOT NULL, place TEXT NOT NULL, mine INTEGER NOT NULL,
 root INTEGER NOT NULL, last_id INTEGER NOT NULL, closed_id INTEGER,
 PRIMARY KEY (member, place, root)
) WITHOUT ROWID;
CREATE INDEX topic_keys_last ON topic_page_keys (member, place, mine, last_id DESC);
CREATE INDEX topic_keys_closed ON topic_page_keys (member, place, mine, closed_id DESC) WHERE closed_id IS NOT NULL;
CREATE INDEX topic_keys_started ON topic_page_keys (member, place, mine, root DESC);
CREATE INDEX topic_keys_root ON topic_page_keys (root);
CREATE INDEX topic_roots_ticket ON posts (ticket, id) WHERE topic IS NULL;

-- The view is also the fresh recomputation used by trigger tests.
CREATE VIEW topic_page_keys_now AS
WITH members AS (
 SELECT root, '' AS member FROM topic_last
 UNION ALL SELECT topic, name FROM subscriptions WHERE name <> ''
), places AS (
 SELECT root, '' AS place FROM topic_last
 UNION ALL SELECT l.root, CASE WHEN l.work IS NOT NULL THEN 'w:' || l.work
    WHEN l.direct_role IS NOT NULL THEN 'd:' || l.direct_role ELSE 'g' END
 FROM topic_last l WHERE NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = l.root)
   AND (l.work IS NOT NULL OR l.direct_role IS NOT NULL OR EXISTS (SELECT 1 FROM topic_page_notice_visible n WHERE n.root = l.root))
)
SELECT m.member, p.place, l.owner_sub AS mine, l.root, l.last_id, l.closed_id
FROM topic_last l JOIN members m ON m.root = l.root JOIN places p ON p.root = l.root;

INSERT INTO topic_page_keys SELECT * FROM topic_page_keys_now;
CREATE TRIGGER topic_keys_insert AFTER INSERT ON topic_last BEGIN
 INSERT INTO topic_page_keys SELECT * FROM topic_page_keys_now WHERE root = NEW.root;
END;
CREATE TRIGGER topic_keys_update AFTER UPDATE OF work, owner_sub, direct_role, last_id, closed_id ON topic_last BEGIN
 DELETE FROM topic_page_keys WHERE root = OLD.root;
 INSERT INTO topic_page_keys SELECT * FROM topic_page_keys_now WHERE root = NEW.root;
END;
CREATE TRIGGER topic_keys_delete AFTER DELETE ON topic_last BEGIN
 DELETE FROM topic_page_keys WHERE root = OLD.root;
END;
