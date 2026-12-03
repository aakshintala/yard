-- Parks (docs/design/parks.md, section 2). `tickets.filed_by` is the role
-- that filed a ticket, NULL for tickets filed before this column. A new
-- post kind `park`: a topic from `yardd` to a park's taker, which needs the
-- `posts` kind CHECK rebuilt, as in 202612022358_commitments. Other tables
-- reference posts, so their keys are checked at commit, after the rename.
ALTER TABLE tickets ADD COLUMN filed_by TEXT;

PRAGMA defer_foreign_keys = ON;
CREATE TABLE posts_new (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    sender    TEXT    NOT NULL,
    addressee TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'answer', 'decision', 'alert', 'report', 'note', 'reply', 'closed', 'due', 'park')),
    ticket    INTEGER REFERENCES tickets (id),
    reply_to  INTEGER REFERENCES posts_new (id),
    body      TEXT    NOT NULL,
    topic     INTEGER REFERENCES posts_new (id),
    CHECK (kind NOT IN ('answer', 'reply', 'closed') OR reply_to IS NOT NULL),
    CHECK ((kind IN ('answer', 'reply', 'closed')) = (topic IS NOT NULL))
) STRICT;
INSERT INTO posts_new (id, at, sender, addressee, kind, ticket, reply_to, body, topic)
SELECT id, at, sender, addressee, kind, ticket, reply_to, body, topic
FROM posts;
DROP TABLE posts;
ALTER TABLE posts_new RENAME TO posts;
CREATE INDEX posts_reply_to ON posts (reply_to);
CREATE INDEX posts_topic ON posts (topic);
CREATE INDEX posts_at ON posts (at);

-- Backfill: every ticket whose last record is a park or a spend stop gets
-- an open `park` topic to its taker by the default table. No ticket has a
-- filer yet, so a `questions` or `spec_gap` park goes to surveyor, and a
-- `workflow_edit` park to switchyard, the default holder of the grant.
INSERT INTO posts (at, sender, addressee, kind, ticket, reply_to, body, topic)
SELECT e.at, 'yardd',
       CASE
           WHEN e.name = 'spend.stopped' THEN 'flywheel'
           WHEN json_extract(e.payload, '$.reason') IN
                ('questions', 'spec_gap', 'surveyor', 'no_ci_job', 'pr_closed', 'nothing_built')
               THEN 'surveyor'
           WHEN json_extract(e.payload, '$.reason') IN
                ('ci_missing', 'environment', 'denied', 'pass_failed', 'workflow_edit')
               THEN 'switchyard'
           ELSE 'flywheel'
       END,
       'park', e.ticket_id, NULL,
       't-' || e.ticket_id || ' ' || t.title || char(10) || 'reason: '
           || CASE e.name WHEN 'spend.stopped' THEN 'spend.stopped'
                          ELSE json_extract(e.payload, '$.reason') END
           || coalesce(char(10) || 'seen: ' || json_extract(e.payload, '$.seen'), '')
           || char(10) || 'parked before parks had takers',
       NULL
FROM events e
JOIN tickets t ON t.id = e.ticket_id
WHERE e.name IN ('parked', 'spend.stopped')
  AND e.seq = (SELECT max(seq) FROM events l WHERE l.ticket_id = e.ticket_id)
ORDER BY e.ticket_id;
