-- t-1323: ordered ownerless thread candidates, excluding unanswered yardd notices.
CREATE TABLE between_keys (
 member TEXT NOT NULL, place TEXT NOT NULL, root INTEGER NOT NULL, last_id INTEGER NOT NULL,
 PRIMARY KEY (member, place, root)
) WITHOUT ROWID;
CREATE INDEX between_keys_last ON between_keys (member, place, last_id DESC);
CREATE INDEX between_keys_root ON between_keys (root);
CREATE VIEW between_keys_now AS
SELECT k.member, CASE WHEN n.none THEN 'none' ELSE k.place END AS place, k.root, k.last_id
FROM topic_page_keys k JOIN topic_last l ON l.root = k.root
JOIN (SELECT 0 AS none UNION ALL SELECT 1) n
WHERE k.mine = 0 AND (k.place = '' OR k.place LIKE 'w:%')
 AND (n.none = 0 OR (k.place = '' AND l.work IS NULL))
 AND (EXISTS (SELECT 1 FROM posts r WHERE r.id = k.root AND r.sender <> 'yardd' AND r.kind NOT IN ('event','closed'))
  OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = k.root AND p.sender <> 'yardd' AND p.kind NOT IN ('event','closed')));
INSERT INTO between_keys SELECT * FROM between_keys_now;
CREATE TRIGGER between_keys_added AFTER INSERT ON topic_page_keys WHEN NEW.mine = 0 BEGIN
 INSERT OR REPLACE INTO between_keys SELECT * FROM between_keys_now WHERE root = NEW.root AND member = NEW.member;
END;
CREATE TRIGGER between_keys_removed AFTER DELETE ON topic_page_keys BEGIN
 DELETE FROM between_keys WHERE root = OLD.root AND member = OLD.member;
END;
