-- Reports, the rounds figures and a role's park answers and standalone
-- helpers read only the rows of their range and kind, not all of history
-- (t-2615). A statement names its index with INDEXED BY.
CREATE INDEX tickets_filed ON tickets (created_at, repo);
CREATE INDEX events_merged ON events (at, ticket_id) WHERE name = 'merge.done';
CREATE INDEX events_parked ON events (at, ticket_id) WHERE name = 'parked';
CREATE INDEX events_park_moved ON events (at, ticket_id) WHERE name = 'park.moved';
CREATE INDEX events_questions_done ON events (at, ticket_id) WHERE name = 'questions.done';
CREATE INDEX events_unparked ON events (at) WHERE name = 'unparked';
CREATE INDEX jobs_figured ON jobs (ended_at)
    WHERE ended_at IS NOT NULL
      AND (cost_usd IS NOT NULL OR (kind != 'check' AND reason IS NOT 'not started'));
CREATE INDEX jobs_called_helpers ON jobs (ended_at)
    WHERE kind = 'helper' AND parent IS NULL AND caller IS NOT NULL AND ended_at IS NOT NULL;
