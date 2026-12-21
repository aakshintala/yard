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
