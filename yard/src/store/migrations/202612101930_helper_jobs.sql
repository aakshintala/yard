-- A role's helper jobs (docs/design/harness.md, section 1, ticket H9): a
-- job of kind `helper` an activation starts with `yard job run`. It
-- belongs to no ticket's run, so `run_id` may be NULL, and its `parent` is
-- the activation. One of the two is always set. `reason` is why a helper
-- ended other than done: the failure the runner read, or who cancelled it.
--
-- SQLite cannot drop a NOT NULL, so the table is rebuilt. Other tables
-- refer to `jobs`: the rows go to a temp copy, the table is made again
-- under its own name and filled from the copy, with the foreign keys
-- checked at commit, when every referred row is back.
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE jobs_before AS SELECT * FROM jobs;

DROP TABLE jobs;

CREATE TABLE jobs (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id             INTEGER REFERENCES runs (id),
    kind               TEXT    NOT NULL,
    key                TEXT    NOT NULL UNIQUE,
    handle             TEXT,
    state              TEXT,
    log                TEXT,
    tokens             INTEGER,
    started_at         INTEGER NOT NULL,
    ended_at           INTEGER,
    model              TEXT,
    family             TEXT,
    commit_sha         TEXT,
    provider           TEXT,
    input_tokens       INTEGER,
    output_tokens      INTEGER,
    cache_read_tokens  INTEGER,
    cache_write_tokens INTEGER,
    cost_usd           REAL,
    cost_estimated     INTEGER,
    tier               TEXT,
    session_id         TEXT,
    harness            TEXT,
    harness_version    TEXT,
    model_reported     TEXT,
    retries            INTEGER,
    review_sent        INTEGER NOT NULL DEFAULT 0,
    sends_refused      INTEGER,
    briefed_at         INTEGER,
    node               TEXT,
    parent             INTEGER REFERENCES activations (id),
    reason             TEXT,
    cost_source        TEXT,
    CHECK (run_id IS NOT NULL OR parent IS NOT NULL)
) STRICT;

INSERT INTO jobs (
    id, run_id, kind, key, handle, state, log, tokens, started_at, ended_at,
    model, family, commit_sha, provider, input_tokens, output_tokens,
    cache_read_tokens, cache_write_tokens, cost_usd, cost_estimated, tier,
    session_id, harness, harness_version, model_reported, retries,
    review_sent, sends_refused, briefed_at, node, cost_source
)
SELECT
    id, run_id, kind, key, handle, state, log, tokens, started_at, ended_at,
    model, family, commit_sha, provider, input_tokens, output_tokens,
    cache_read_tokens, cache_write_tokens, cost_usd, cost_estimated, tier,
    session_id, harness, harness_version, model_reported, retries,
    review_sent, sends_refused, briefed_at, node, cost_source
FROM jobs_before;

DROP TABLE jobs_before;

CREATE INDEX jobs_run ON jobs (run_id);
CREATE INDEX jobs_parent ON jobs (parent) WHERE parent IS NOT NULL;
