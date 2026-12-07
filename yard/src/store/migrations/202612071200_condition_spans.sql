-- Wait conditions over time (docs/design/parks.md, section 5; D-158-1): one
-- row each time a condition opens, its most tickets held at once raised
-- while it is open, and `closed_at` set when it closes. `waits[]` of
-- `GET /api/rounds` reads it. A condition open now gets its row with the
-- time it opened; the report counts no time before this migration ran.
CREATE TABLE condition_spans (
    id           INTEGER PRIMARY KEY,
    condition    TEXT    NOT NULL,
    opened_at    INTEGER NOT NULL,
    closed_at    INTEGER,
    peak_tickets INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE INDEX condition_spans_open ON condition_spans (condition) WHERE closed_at IS NULL;

-- The name each open row is read by, as `read_name` in conditions.rs gives it.
INSERT INTO condition_spans (condition, opened_at, peak_tickets)
SELECT CASE
           WHEN role IS NULL AND key LIKE 'ci:%' THEN 'github:' || substr(key, 4)
           WHEN key LIKE 'checks:%' THEN 'ci:' || substr(key, 8)
           ELSE key
       END,
       opened_at,
       (SELECT COUNT(*) FROM condition_holders h WHERE h.key = conditions.key)
FROM conditions;
