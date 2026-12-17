-- t-942: `202612161300_post_kinds` gave the resolving event only to a
-- closed thread whose root is an alert, a question or a permission request.
-- A `park` (and a `due`) root closed through a `closed` row read open again,
-- so every park ever closed came back. Each such thread closed and not
-- reopened since its last close gets `yardd`'s resolving event too, at the
-- time of that close, as `post_kinds` gave the others. As reads before
-- `post_kinds` did, any close not reopened closes the thread, the last such
-- one giving the time. A thread that has the event already is left as it
-- is, so the step is the same run twice.
WITH standing AS (
    SELECT c.id, c.at, c.topic
    FROM posts c
    WHERE c.kind = 'closed'
      AND (SELECT kind FROM posts root WHERE root.id = c.topic) IN ('park', 'due')
      AND NOT EXISTS (
          SELECT 1 FROM posts r
          WHERE r.kind = 'event' AND r.topic = c.topic AND r.reply_to = c.id AND r.id > c.id
            AND (r.body IN ('The owner reopened this thread', 'The owner unarchived this thread')
                 OR r.body LIKE '% reopened this thread: %'))
)
INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic, detail)
SELECT s.at, 'yardd', 'all', 'event', s.topic, 'Resolved', s.topic, 'card resolved'
FROM standing s
WHERE s.id = (SELECT max(id) FROM standing l WHERE l.topic = s.topic)
  AND NOT EXISTS (
      SELECT 1 FROM posts e
      WHERE e.kind = 'event' AND e.topic = s.topic AND e.sender = 'yardd'
        AND e.detail = 'card resolved')
ORDER BY s.id;
