-- The activation check's results per host and tool, and why a queued
-- activation is held for one (t-1821).
CREATE TABLE tool_checks (
    host TEXT NOT NULL,
    tool TEXT NOT NULL,
    passed TEXT,
    unchecked TEXT,
    failed TEXT,
    failed_why TEXT,
    tried TEXT,
    tried_why TEXT,
    tried_at INTEGER,
    PRIMARY KEY (host, tool)
) STRICT;

ALTER TABLE activations ADD COLUMN held TEXT;
