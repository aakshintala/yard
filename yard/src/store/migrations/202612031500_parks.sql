-- Parks (docs/design/parks.md, section 2). `tickets.filed_by` is the role
-- that filed a ticket, NULL for tickets filed before this column. A new
-- post kind `park`: a topic from `yardd` to a park's taker, which needs the
-- `posts` kind CHECK rebuilt, as in 202612022358_commitments. Other tables
-- reference posts, and dropping `posts` counts each referencing row as a
-- violation that the rename does not clear, so those rows are set aside and
-- put back after the rebuild.
ALTER TABLE tickets ADD COLUMN filed_by TEXT;

CREATE TEMP TABLE aside_fired (id INTEGER PRIMARY KEY, fired_post INTEGER NOT NULL);
INSERT INTO aside_fired SELECT id, fired_post FROM commitments WHERE fired_post IS NOT NULL;
UPDATE commitments SET fired_post = NULL WHERE fired_post IS NOT NULL;
CREATE TEMP TABLE aside_misses AS SELECT * FROM misses;
DELETE FROM misses;
CREATE TEMP TABLE aside_writes AS SELECT * FROM owner_writes;
DELETE FROM owner_writes;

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

UPDATE commitments SET fired_post = (SELECT fired_post FROM aside_fired WHERE aside_fired.id = commitments.id)
WHERE id IN (SELECT id FROM aside_fired);
INSERT INTO misses SELECT * FROM aside_misses;
INSERT INTO owner_writes SELECT * FROM aside_writes;
DROP TABLE aside_fired;
DROP TABLE aside_misses;
DROP TABLE aside_writes;

-- Backfill: every ticket that is stopped (its last park or spend stop has
-- no `unparked` or `close.requested` after it, as the dispatcher reads it:
-- an ack or a tier change leaves the stop in force) gets an open `park`
-- topic to its taker by the default table, with the step, `seen`, logs, how
-- often it stopped with this reason and the commands that end it, as
-- `Store::park_body` writes them. No ticket has a filer yet, so a
-- `questions` or `spec_gap` park goes to surveyor. The migration cannot read
-- the config, so a `workflow_edit` park goes to switchyard, the default
-- holder of the grant, and the topic's last line marks it: the first open
-- that has the config sets the taker from the roles' `parks` lists and
-- grants (`Store::route_backfilled`).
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
           || coalesce(char(10) || 'step: ' || json_extract(e.payload, '$.step'), '')
           || CASE e.name WHEN 'spend.stopped' THEN char(10) || 'seen: ' || e.payload
                          ELSE coalesce(char(10) || 'seen: ' || json_extract(e.payload, '$.seen'), '') END
           || coalesce(char(10) || 'logs: ' ||
                  (SELECT group_concat(value, ', ') FROM json_each(e.payload, '$.logs')), '')
           || char(10) || 'parked with '
           || CASE e.name WHEN 'spend.stopped' THEN 'spend.stopped'
                          ELSE json_extract(e.payload, '$.reason') END
           || ': '
           || (SELECT count(*) FROM events c
               WHERE c.ticket_id = e.ticket_id AND c.name = e.name
                 AND (e.name = 'spend.stopped'
                      OR json_extract(c.payload, '$.reason') = json_extract(e.payload, '$.reason')))
           || ' time(s)'
           || char(10) || 'ends with: yard unpark t-' || e.ticket_id
           || ', yard answer t-' || e.ticket_id
           || ', yard settle t-' || e.ticket_id
           || ', yard ticket close t-' || e.ticket_id
           || char(10) || 'parked before parks had takers',
       NULL
FROM events e
JOIN tickets t ON t.id = e.ticket_id
WHERE e.name IN ('parked', 'spend.stopped')
  AND e.seq = (SELECT max(seq) FROM events l
               WHERE l.ticket_id = e.ticket_id AND l.name IN ('parked', 'spend.stopped'))
  AND NOT EXISTS (SELECT 1 FROM events r
                  WHERE r.ticket_id = e.ticket_id AND r.seq > e.seq
                    AND r.name IN ('unparked', 'close.requested'))
ORDER BY e.ticket_id;
