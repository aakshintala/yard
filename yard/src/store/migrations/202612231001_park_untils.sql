-- The trigger a `yard job stop --until` left on a ticket (parks.md section
-- 2, "A stop can say when to unpark"). `set_seq`, `set_post` and `set_at`
-- are the newest event, the newest post and the time when it was set: what
-- came later can fire it. `met_at` is when a fact the tables do not keep (a
-- free host, a deploy) was met. `outcome` is NULL while it is pending, then
-- `fired`, `never` or `dropped`.
CREATE TABLE park_untils (
    ticket_id  INTEGER PRIMARY KEY REFERENCES tickets (id),
    trigger    TEXT    NOT NULL,
    stopped_by TEXT    NOT NULL,
    set_seq    INTEGER NOT NULL,
    set_post   INTEGER NOT NULL,
    set_at     INTEGER NOT NULL,
    met_at     INTEGER,
    outcome    TEXT,
    ended_at   INTEGER
) STRICT;
