-- t-1211 (harness.md section 1): a job a caller ran with `yard job run`
-- outside any activation, by the chief or an `owner` token, has no run and no
-- parent activation; `caller` names who ran it (`chief`, `owner`), and the
-- check that a job has a run or a parent accepts a caller in their place.
-- SQLite cannot change a check in place, so the table is rebuilt keeping
-- every row, id and column, and its AUTOINCREMENT counter, so no id of a job
-- ever deleted comes back.
--
-- A caller's job run with `--edit` (harness.md, Edit mode) works in a
-- worktree of a repo: `edit` holds what it was asked (JSON: repo, base,
-- gate, worktree), `edit_result` what yardd did after it ended (JSON: the
-- branch pushed, its diff stat, the gate's result or the error), and
-- `edit_claimed_at` when yardd took the end in hand, so a restart takes up
-- one cut short.
--
-- Several tables refer to `jobs`: the checks on those references wait for
-- the commit, by which time the new table holds every id again.
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE jobs_aside AS SELECT * FROM jobs;
CREATE TEMP TABLE jobs_seq AS
    SELECT seq FROM sqlite_sequence WHERE name = 'jobs';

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
    sends_refused      INTEGER,
    briefed_at         INTEGER,
    node               TEXT,
    parent             INTEGER REFERENCES activations (id),
    reason             TEXT,
    cost_source        TEXT,
    review_nonce       TEXT,
    review_head        TEXT,
    producer           TEXT,
    worktree_build_mb  INTEGER,
    host               TEXT,
    caller             TEXT,
    edit               TEXT,
    edit_result        TEXT,
    edit_claimed_at    INTEGER,
    CHECK (run_id IS NOT NULL OR parent IS NOT NULL OR caller IS NOT NULL)
) STRICT;
INSERT INTO jobs (
    id, run_id, kind, key, handle, state, log, tokens, started_at, ended_at,
    model, family, commit_sha, provider, input_tokens, output_tokens,
    cache_read_tokens, cache_write_tokens, cost_usd, cost_estimated, tier,
    session_id, harness, harness_version, model_reported, retries,
    sends_refused, briefed_at, node, parent, reason, cost_source,
    review_nonce, review_head, producer, worktree_build_mb, host
)
SELECT
    id, run_id, kind, key, handle, state, log, tokens, started_at, ended_at,
    model, family, commit_sha, provider, input_tokens, output_tokens,
    cache_read_tokens, cache_write_tokens, cost_usd, cost_estimated, tier,
    session_id, harness, harness_version, model_reported, retries,
    sends_refused, briefed_at, node, parent, reason, cost_source,
    review_nonce, review_head, producer, worktree_build_mb, host
FROM jobs_aside;

UPDATE sqlite_sequence
SET seq = max(seq, (SELECT seq FROM jobs_seq))
WHERE name = 'jobs' AND EXISTS (SELECT 1 FROM jobs_seq);
INSERT INTO sqlite_sequence (name, seq)
SELECT 'jobs', seq FROM jobs_seq
WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'jobs');

CREATE INDEX jobs_run ON jobs (run_id);
CREATE INDEX jobs_parent ON jobs (parent) WHERE parent IS NOT NULL;
CREATE INDEX jobs_edit_open ON jobs (id)
    WHERE edit IS NOT NULL AND edit_result IS NULL;

DROP TABLE jobs_aside;
DROP TABLE jobs_seq;
