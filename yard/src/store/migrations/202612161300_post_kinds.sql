-- t-695: posts have fewer kinds, and the first line is the headline
-- (console-api.md, The board; console-api 81). `note`, `reply`, `report`
-- and `action` rows become `post`; `question`, `answer`, `decision`,
-- `alert`, `due`, `park`, `event` and `permission` keep their kinds. A
-- `post` may sit in a thread, so the kind and topic CHECKs change, which
-- SQLite cannot alter: the table is rebuilt, keeping every row, id and
-- column but `headline`. A headline a writer gave apart from the body is
-- folded into the body as its first line, unless the body's first line is
-- it already. Threads no longer close: old `closed` rows stay in history,
-- left out of reads, and a thread whose last close was not reopened gets
-- `yardd`'s resolving event, so it reads settled as it read closed.
--
-- Many tables refer to `posts`: the checks on those references wait for
-- the commit, by which time the new table holds every id again.
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE posts_aside AS SELECT * FROM posts;
ALTER TABLE posts_aside ADD COLUMN folded TEXT;
UPDATE posts_aside
SET folded = trim(headline) || char(10) || char(10) || body
WHERE headline IS NOT NULL
  AND trim(headline) <> ''
  AND kind NOT IN ('question', 'event', 'closed')
  AND trim(headline) <> trim(substr(body, 1, instr(body || char(10), char(10)) - 1));

DROP TABLE posts;

CREATE TABLE "posts" (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    sender    TEXT    NOT NULL,
    addressee TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'answer', 'decision', 'alert', 'post', 'due', 'park', 'event', 'permission', 'closed')),
    ticket    INTEGER REFERENCES tickets (id),
    reply_to  INTEGER REFERENCES "posts" (id),
    body      TEXT    NOT NULL,
    topic     INTEGER REFERENCES "posts" (id),
    tags      TEXT    NOT NULL DEFAULT '[]',
    cc        TEXT    NOT NULL DEFAULT '[]',
    reach TEXT CHECK (reach IN ('ticket', 'repo')), repo TEXT, doc TEXT, doc_ticket INTEGER REFERENCES tickets (id), replaces INTEGER REFERENCES posts (id), work INTEGER REFERENCES works (id), key TEXT, quiet INTEGER NOT NULL DEFAULT 0 CHECK (quiet IN (0, 1)), activation INTEGER REFERENCES activations (id), title TEXT, detail TEXT, lane INTEGER NOT NULL DEFAULT 0 CHECK (lane IN (0, 1)), major INTEGER CHECK (major IN (0, 1)), verdict TEXT CHECK (verdict IN ('ratified', 'objection')), quote INTEGER, card TEXT, card_text TEXT, card_answer TEXT,
    CHECK (kind NOT IN ('answer', 'closed') OR reply_to IS NOT NULL),
    CHECK (kind NOT IN ('answer', 'closed', 'event') OR topic IS NOT NULL),
    CHECK (kind IN ('answer', 'closed', 'event', 'question', 'post') OR topic IS NULL)
) STRICT;

INSERT INTO posts (id, at, sender, addressee, kind, ticket, reply_to, body, topic, tags, cc,
                   reach, repo, doc, doc_ticket, replaces, work, key, quiet, activation, title,
                   detail, lane, major, verdict, quote, card, card_text, card_answer)
SELECT id, at, sender, addressee,
       CASE WHEN kind IN ('note', 'reply', 'report', 'action') THEN 'post' ELSE kind END,
       ticket, reply_to, body, topic, tags, cc,
       reach, repo, doc, doc_ticket, replaces, work, key, quiet, activation, title,
       detail, lane, major, verdict, quote, card, card_text, card_answer
FROM posts_aside;

-- The resolving event of each thread closed and not reopened since its
-- last close, at the time of that close (`resolve_topic`'s event). Only a
-- thread whose root has a cause to end or a question to answer (an alert,
-- a question, a permission request) reads settled: a plain thread was
-- closed by someone and is not resolved by any cause, so it reads open.
INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic, detail)
SELECT c.at, 'yardd', 'all', 'event', c.topic, 'Resolved', c.topic, 'card resolved'
FROM posts c
WHERE c.kind = 'closed'
  AND (SELECT kind FROM posts root WHERE root.id = c.topic) IN ('alert', 'question', 'permission')
  AND c.id = (SELECT max(id) FROM posts l WHERE l.kind = 'closed' AND l.topic = c.topic)
  AND NOT EXISTS (
      SELECT 1 FROM posts r
      WHERE r.kind = 'event' AND r.reply_to = c.id
        AND (r.body IN ('The owner reopened this thread', 'The owner unarchived this thread')
             OR r.body LIKE '% reopened this thread: %'))
  AND NOT EXISTS (
      SELECT 1 FROM posts e
      WHERE e.kind = 'event' AND e.topic = c.topic AND e.sender = 'yardd'
        AND e.detail = 'card resolved')
ORDER BY c.id;

CREATE INDEX posts_reply_to ON posts (reply_to);
CREATE INDEX posts_topic ON posts (topic);
CREATE INDEX posts_at ON posts (at);
CREATE INDEX posts_repo_decisions ON posts (repo) WHERE reach = 'repo';
CREATE INDEX posts_work ON posts (work);
CREATE INDEX posts_activation ON posts (activation) WHERE activation IS NOT NULL;
CREATE INDEX posts_verdicts ON posts (topic) WHERE verdict IS NOT NULL;

CREATE TRIGGER writes_post AFTER INSERT ON posts BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('post', NEW.id, 'new', NEW.activation, NEW.at);
END;

CREATE TRIGGER search_post_added AFTER INSERT ON posts BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 1, new.body, 'post', 'P-' || new.id, new.sender, new.ticket, new.at);
END;

CREATE TRIGGER search_post_changed AFTER UPDATE OF body, sender, ticket ON posts BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 1;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 1, new.body, 'post', 'P-' || new.id, new.sender, new.ticket, new.at);
END;

CREATE TRIGGER search_post_gone AFTER DELETE ON posts BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 1;
END;

-- An old closed post stays in history and is left out of reads, search
-- included: DROP TABLE ran no delete trigger, so its entry goes here.
DELETE FROM search_text WHERE rowid IN (SELECT id * 8 + 1 FROM posts WHERE kind = 'closed');

-- After the triggers, so the search index reads the folded bodies.
UPDATE posts
SET body = (SELECT folded FROM posts_aside a WHERE a.id = posts.id)
WHERE id IN (SELECT id FROM posts_aside WHERE folded IS NOT NULL);

-- A `post` in no thread is a root only when `topic_roots` says so: a
-- press of a button (an old `action`) is a `post` that starts no thread.
-- So each old root a reader could reply in is recorded as one.
INSERT OR IGNORE INTO topic_roots (root)
SELECT id FROM posts_aside
WHERE topic IS NULL AND kind IN ('note', 'question', 'park', 'permission');

DROP TABLE posts_aside;

-- A commitment waiting on a post of an older kind waits on a `post` now,
-- as the rows it would have matched are; one waiting on a `closed` post
-- could never fire, so an open one is dropped, saying why.
UPDATE commitments SET trigger = 'post:post' || substr(trigger, 10)
WHERE trigger = 'post:note' OR trigger LIKE 'post:note:%';
UPDATE commitments SET trigger = 'post:post' || substr(trigger, 11)
WHERE trigger = 'post:reply' OR trigger LIKE 'post:reply:%';
UPDATE commitments SET trigger = 'post:post' || substr(trigger, 12)
WHERE trigger IN ('post:report', 'post:action')
   OR trigger LIKE 'post:report:%' OR trigger LIKE 'post:action:%';
UPDATE commitments
SET state = 'dropped',
    closed_at = CAST(unixepoch('subsec') * 1000 AS INTEGER),
    closed_by = 'yardd',
    closed_text = 'A thread no longer closes, so no closed post comes'
WHERE state = 'open' AND (trigger = 'post:closed' OR trigger LIKE 'post:closed:%');
