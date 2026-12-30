-- A transport receipt is distinct from a harness end event: failed jobs
-- can end without emitting one, and an end event can precede trailing lines.
CREATE TABLE session_log_complete (
    job TEXT PRIMARY KEY,
    at INTEGER NOT NULL
) STRICT;
CREATE INDEX activations_log_ended ON activations(ended_at) WHERE ended_at IS NOT NULL;
