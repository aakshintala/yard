-- Summarise (`docs/design/console-api.md`, ticket 17): the owner's press
-- on a thread runs one model job that writes a summary of the thread.
--
-- `summary_jobs` holds each job. `at` is the press that queued it and
-- `started_at` when its model job started: a job is charged to the UTC day
-- it started, and a queued one to the day it is in. `reserve` is what the
-- press took from the day's `[console] max_summary_tokens_per_day`, and the
-- job's limit. `tokens` is what the job used once it ended, in full even
-- when it passed `reserve`; a job that reported no usage is charged its full
-- reserve. `upto` is the newest post the job was sent. `error` says why a
-- failed job failed.
CREATE TABLE summary_jobs (
    id        INTEGER PRIMARY KEY,
    topic     INTEGER NOT NULL REFERENCES posts (id),
    upto      INTEGER NOT NULL REFERENCES posts (id),
    state     TEXT    NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed')),
    reserve   INTEGER NOT NULL,
    tokens    INTEGER,
    key       TEXT    UNIQUE,
    handle    TEXT,
    error     TEXT,
    at        INTEGER NOT NULL,
    started_at INTEGER,
    ended_at  INTEGER,
    CHECK ((state = 'failed') = (error IS NOT NULL))
) STRICT;

CREATE INDEX summary_jobs_topic ON summary_jobs (topic, id);
CREATE INDEX summary_jobs_started ON summary_jobs (started_at);

-- At most one job per topic is queued or running.
CREATE UNIQUE INDEX summary_jobs_one_live ON summary_jobs (topic)
    WHERE state IN ('queued', 'running');

-- The newest summary of each topic that a job wrote: `upto` is the newest
-- post it covers, `job` the job that wrote it. A failed job leaves it.
CREATE TABLE topic_summaries (
    topic INTEGER PRIMARY KEY REFERENCES posts (id),
    upto  INTEGER NOT NULL REFERENCES posts (id),
    text  TEXT    NOT NULL,
    at    INTEGER NOT NULL,
    job   INTEGER NOT NULL REFERENCES summary_jobs (id)
) STRICT;
