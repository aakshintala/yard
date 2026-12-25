-- Reads the service repeats, which scanned a whole table each time (t-1989).

-- Whether a decision is replaced (`major::replaced`): the deliverer asks it
-- for each decision post of each running job's ticket, every 2 s.
CREATE INDEX posts_replaces ON posts (replaces) WHERE replaces IS NOT NULL;

-- The jobs that run now (`running_ticket_jobs`), asked in the same pass.
CREATE INDEX jobs_running ON jobs (id)
    WHERE state IS NULL AND handle IS NOT NULL;

-- What each open of the store looks for, and almost never finds.

-- Owner-session records from before records had lives (`alert_old_records`).
CREATE INDEX decisions_old_records ON decisions (id)
    WHERE kind = 'owner_session' AND life IS NULL;

-- Parks from before parks had takers (`route_backfilled`). The query repeats
-- this pattern as a literal: a bound one would not match the index.
CREATE INDEX posts_backfilled ON posts (id)
    WHERE kind = 'park' AND body LIKE '%parked before parks had takers';

-- The open park threads, which `resolve_stale_parks` looks through: only an
-- old store has any, since no park opens a thread since t-697. A post that
-- settles one removes it, and no settled park thread opens again. The query
-- still asks whether each is settled, by the rule spelled here (`CLOSES`).
CREATE TABLE open_park_roots (
    root INTEGER PRIMARY KEY REFERENCES posts (id)
) STRICT;
INSERT INTO open_park_roots (root)
SELECT r.id FROM posts r
WHERE r.kind = 'park'
  AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
  AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
    ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
     OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')));
CREATE TRIGGER open_park_root_made AFTER INSERT ON topic_roots
WHEN (SELECT kind FROM posts WHERE id = NEW.root) = 'park'
BEGIN
    INSERT OR IGNORE INTO open_park_roots (root) VALUES (NEW.root);
END;
CREATE TRIGGER open_park_root_settled AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL AND (
    (NEW.kind = 'answer' AND NOT EXISTS
        (SELECT 1 FROM posts q WHERE q.id = NEW.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
    OR (NEW.kind = 'event' AND NEW.sender = 'yardd' AND NEW.detail = 'card resolved'))
BEGIN
    DELETE FROM open_park_roots WHERE root = NEW.topic;
END;
