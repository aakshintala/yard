-- t-1951: the owner's threads by newest post, kept before a reader asks, so
-- the Recent read seeks one page instead of ranking the history. A Direct
-- message is its own thread (t-1974), so it has its own row. `last_id` is
-- `topic_last`'s, which passes over `event`, `closed` and turn messages.

-- The rows as the source tables give them: threads the owner is subscribed
-- to, without a `yardd` notice that needs nothing (General's rule), a
-- standing topic's root, or a thread whose every post is a turn message.
CREATE VIEW recent_keys_now AS
SELECT l.root, l.last_id FROM topic_last l JOIN posts r ON r.id = l.root
WHERE l.owner_sub = 1
  AND EXISTS (SELECT 1 FROM topic_page_notice_visible n WHERE n.root = l.root)
  AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = l.root)
  AND (r.turn = 0 OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id
       AND p.kind NOT IN ('event', 'closed') AND p.turn = 0));

CREATE TABLE recent_keys (
    root    INTEGER PRIMARY KEY REFERENCES posts (id),
    last_id INTEGER NOT NULL
) STRICT;
CREATE INDEX recent_keys_last ON recent_keys (last_id DESC);

INSERT INTO recent_keys SELECT root, last_id FROM recent_keys_now;

-- `topic_last`'s own triggers set these columns after each post, move,
-- deletion and subscription, whether or not the value changes.
CREATE TRIGGER recent_keys_insert AFTER INSERT ON topic_last BEGIN
    INSERT OR REPLACE INTO recent_keys SELECT root, last_id FROM recent_keys_now WHERE root = NEW.root;
END;
CREATE TRIGGER recent_keys_update AFTER UPDATE OF owner_sub, last_id, closed_id ON topic_last BEGIN
    DELETE FROM recent_keys WHERE root = OLD.root;
    INSERT OR REPLACE INTO recent_keys SELECT root, last_id FROM recent_keys_now WHERE root = NEW.root;
END;
CREATE TRIGGER recent_keys_delete AFTER DELETE ON topic_last BEGIN
    DELETE FROM recent_keys WHERE root = OLD.root;
END;

-- Changes that can alter eligibility without touching `topic_last`.
CREATE TRIGGER recent_keys_post AFTER UPDATE OF addressee, turn ON posts BEGIN
    -- `topic_page_changed` does not run for `turn`, which `last_id` passes over.
    UPDATE topic_last SET last_id = (SELECT last_id FROM topic_page_facts f WHERE f.root = topic_last.root)
        WHERE root = COALESCE(NEW.topic, NEW.id);
    DELETE FROM recent_keys WHERE root = COALESCE(NEW.topic, NEW.id);
    INSERT OR REPLACE INTO recent_keys SELECT root, last_id FROM recent_keys_now
        WHERE root = COALESCE(NEW.topic, NEW.id);
END;
