-- t-1189: the badge reads (nav, needs-you, inbox) cost what they show, not
-- the topics there have been. Two tables kept by triggers carry what they
-- looked up in every root:
--
-- `live_roots` holds a superset of the roots `Store::live_topics` can list:
-- each root is added when it is made and whenever a post, a reaction, a
-- subscription, a standing mark or an expiry could make it listable, and
-- removed when a post settles it, or when a read finds it not listable.
-- `topic_last` holds each root's channel, newest post and place for nav.
CREATE TABLE live_roots (
    root INTEGER PRIMARY KEY REFERENCES posts (id)
) STRICT;

-- A root's row as nav places it: `owner_sub` is whether the owner is
-- subscribed; `direct_role` the one role it is a Direct thread with (no
-- channel, subscribers exactly the owner and that role, and not a triage
-- note tagged for someone else), else NULL.
CREATE TABLE topic_last (
    root        INTEGER PRIMARY KEY REFERENCES posts (id),
    work        INTEGER,
    last_at     INTEGER NOT NULL,
    owner_sub   INTEGER NOT NULL,
    direct_role TEXT
) STRICT;

CREATE INDEX topic_last_work ON topic_last (work, last_at) WHERE work IS NOT NULL;
CREATE INDEX topic_last_direct ON topic_last (direct_role, last_at) WHERE direct_role IS NOT NULL;
CREATE INDEX topic_last_general ON topic_last (last_at)
    WHERE work IS NULL AND owner_sub = 1 AND direct_role IS NULL;

-- Every root's `topic_last` row, from the posts as they are.
INSERT OR REPLACE INTO topic_last (root, work, last_at, owner_sub, direct_role)
SELECT r.id, r.work,
    COALESCE((SELECT p.at FROM posts p WHERE p.topic = r.id
                AND p.kind NOT IN ('event', 'closed') ORDER BY p.id DESC LIMIT 1), r.at),
    EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner'),
    CASE WHEN r.work IS NULL
          AND (SELECT COUNT(*) FROM subscriptions m WHERE m.topic = r.id) = 2
          AND EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner')
          AND NOT (EXISTS (SELECT 1 FROM triage_notes n WHERE n.post = r.id)
                   AND EXISTS (SELECT 1 FROM json_each(r.tags) j WHERE j.value <> 'owner'))
         THEN (SELECT m.name FROM subscriptions m WHERE m.topic = r.id AND m.name <> 'owner')
    END
FROM posts r
WHERE r.topic IS NULL AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id);

-- The roots listable now: open, standing, a permission request, or with a
-- post or reaction the owner has not seen (a superset: a read prunes it).
INSERT OR IGNORE INTO live_roots (root)
SELECT r.id FROM posts r
WHERE r.topic IS NULL
  AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
  AND (NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
         ((c.kind = 'answer' AND NOT EXISTS
            (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
          OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')))
    OR EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = r.id)
    OR r.kind = 'permission'
    OR (EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner')
        AND (EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id AND p.sender <> 'owner'
                       AND p.kind NOT IN ('event', 'closed')
                       AND p.id > COALESCE((SELECT d.post FROM reads d WHERE d.topic = r.id), 0))
             OR EXISTS (SELECT 1 FROM posts p JOIN reactions x ON x.post_id = p.id
                        WHERE (p.id = r.id OR p.topic = r.id) AND p.sender = 'owner'
                          AND x."by" <> 'owner'
                          AND x.at > COALESCE((SELECT d.at FROM reads d WHERE d.topic = r.id), 0))))
  );

-- live_roots: a new root; a post in a topic (a settling post removes the
-- root again unless it stands or is a permission request); a reaction; a
-- subscription; a standing mark; an expired permission request.
CREATE TRIGGER live_root_made AFTER INSERT ON topic_roots BEGIN
    INSERT OR IGNORE INTO live_roots (root) VALUES (NEW.root);
END;

-- (Triggers of one event run in no set order, so a post that settles is
-- told apart here, not by running after this one.)
CREATE TRIGGER live_root_posted AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL AND NOT (
    (NEW.kind = 'answer' AND NOT EXISTS
        (SELECT 1 FROM posts q WHERE q.id = NEW.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
    OR (NEW.kind = 'event' AND NEW.sender = 'yardd' AND NEW.detail = 'card resolved'))
BEGIN
    INSERT OR IGNORE INTO live_roots (root) VALUES (NEW.topic);
END;

CREATE TRIGGER live_root_settled AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL AND (
    (NEW.kind = 'answer' AND NOT EXISTS
        (SELECT 1 FROM posts q WHERE q.id = NEW.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
    OR (NEW.kind = 'event' AND NEW.sender = 'yardd' AND NEW.detail = 'card resolved'))
BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
        AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM posts r WHERE r.id = NEW.topic AND r.kind = 'permission');
END;

-- A card's event is settled by updating its detail.
CREATE TRIGGER live_root_resolved AFTER UPDATE OF detail ON posts
WHEN NEW.topic IS NOT NULL AND NEW.kind = 'event' AND NEW.sender = 'yardd'
    AND NEW.detail = 'card resolved' AND OLD.detail IS NOT 'card resolved'
BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
        AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM posts r WHERE r.id = NEW.topic AND r.kind = 'permission');
END;

-- A post moved to another topic, or its author or kind changed.
CREATE TRIGGER live_root_moved AFTER UPDATE OF topic, sender, kind ON posts
WHEN NEW.topic IS NOT NULL BEGIN
    INSERT OR IGNORE INTO live_roots (root) VALUES (NEW.topic);
END;

CREATE TRIGGER live_root_reacted AFTER INSERT ON reactions BEGIN
    INSERT OR IGNORE INTO live_roots (root)
    SELECT COALESCE(p.topic, p.id) FROM posts p
    WHERE p.id = NEW.post_id
      AND (p.topic IS NOT NULL OR EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = p.id));
END;

CREATE TRIGGER live_root_subscribed AFTER INSERT ON subscriptions BEGIN
    INSERT OR IGNORE INTO live_roots (root) VALUES (NEW.topic);
END;

CREATE TRIGGER live_root_standing AFTER INSERT ON standing_topics BEGIN
    INSERT OR IGNORE INTO live_roots (root) VALUES (NEW.topic);
END;

CREATE TRIGGER live_root_expired AFTER UPDATE OF state ON permission_requests
WHEN NEW.state = 'expired' AND NEW.post IS NOT NULL BEGIN
    INSERT OR IGNORE INTO live_roots (root) VALUES (NEW.post);
END;

CREATE TRIGGER live_root_expired_new AFTER INSERT ON permission_requests
WHEN NEW.state = 'expired' AND NEW.post IS NOT NULL BEGIN
    INSERT OR IGNORE INTO live_roots (root) VALUES (NEW.post);
END;

-- topic_last: recomputed for a root when it is made or its subscribers, its
-- channel or its triage note change; a post moves its newest time.
CREATE TRIGGER topic_last_made AFTER INSERT ON topic_roots BEGIN
    INSERT OR REPLACE INTO topic_last (root, work, last_at, owner_sub, direct_role)
    SELECT r.id, r.work,
        COALESCE((SELECT p.at FROM posts p WHERE p.topic = r.id
                    AND p.kind NOT IN ('event', 'closed') ORDER BY p.id DESC LIMIT 1), r.at),
        0, NULL
    FROM posts r WHERE r.id = NEW.root;
END;

CREATE TRIGGER topic_last_posted AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL AND NEW.kind NOT IN ('event', 'closed') BEGIN
    UPDATE topic_last SET last_at = NEW.at WHERE root = NEW.topic;
END;

CREATE TRIGGER topic_last_subscribed AFTER INSERT ON subscriptions BEGIN
    UPDATE topic_last SET
        owner_sub = EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = NEW.topic AND m.name = 'owner'),
        direct_role = (SELECT CASE WHEN r.work IS NULL
              AND (SELECT COUNT(*) FROM subscriptions m WHERE m.topic = r.id) = 2
              AND EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner')
              AND NOT (EXISTS (SELECT 1 FROM triage_notes n WHERE n.post = r.id)
                       AND EXISTS (SELECT 1 FROM json_each(r.tags) j WHERE j.value <> 'owner'))
             THEN (SELECT m.name FROM subscriptions m WHERE m.topic = r.id AND m.name <> 'owner')
        END FROM posts r WHERE r.id = NEW.topic)
    WHERE root = NEW.topic;
END;

CREATE TRIGGER topic_last_unsubscribed AFTER DELETE ON subscriptions BEGIN
    UPDATE topic_last SET
        owner_sub = EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = OLD.topic AND m.name = 'owner'),
        direct_role = (SELECT CASE WHEN r.work IS NULL
              AND (SELECT COUNT(*) FROM subscriptions m WHERE m.topic = r.id) = 2
              AND EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner')
              AND NOT (EXISTS (SELECT 1 FROM triage_notes n WHERE n.post = r.id)
                       AND EXISTS (SELECT 1 FROM json_each(r.tags) j WHERE j.value <> 'owner'))
             THEN (SELECT m.name FROM subscriptions m WHERE m.topic = r.id AND m.name <> 'owner')
        END FROM posts r WHERE r.id = OLD.topic)
    WHERE root = OLD.topic;
END;

CREATE TRIGGER topic_last_triaged AFTER INSERT ON triage_notes BEGIN
    UPDATE topic_last SET direct_role = NULL
    WHERE root = NEW.post
      AND EXISTS (SELECT 1 FROM posts r, json_each(r.tags) j WHERE r.id = NEW.post AND j.value <> 'owner');
END;

CREATE TRIGGER topic_last_channel AFTER UPDATE OF work ON posts
WHEN OLD.work IS NOT NEW.work AND NEW.topic IS NULL BEGIN
    UPDATE topic_last SET work = NEW.work,
        direct_role = CASE WHEN NEW.work IS NULL
              AND (SELECT COUNT(*) FROM subscriptions m WHERE m.topic = NEW.id) = 2
              AND EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = NEW.id AND m.name = 'owner')
              AND NOT (EXISTS (SELECT 1 FROM triage_notes n WHERE n.post = NEW.id)
                       AND EXISTS (SELECT 1 FROM json_each(NEW.tags) j WHERE j.value <> 'owner'))
             THEN (SELECT m.name FROM subscriptions m WHERE m.topic = NEW.id AND m.name <> 'owner')
        END
    WHERE root = NEW.id;
END;

-- `Store::parks` lists the tickets that have a park post: by this index, not
-- by a scan of every post.
CREATE INDEX posts_parks ON posts (ticket) WHERE kind = 'park' AND ticket IS NOT NULL;

-- `Store::read_posts` with a kind (the owner's alerts) looks up by it.
CREATE INDEX posts_kind ON posts (kind, id);
