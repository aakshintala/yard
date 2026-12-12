-- A lane's author session (`docs/design/pipeline.md`, section 4; ticket
-- P5): `sessions` gains kind `lane`, keyed `ticket:<id>`, with no role. One
-- harness conversation that the build, every repair and every fix of the
-- ticket resume. `job` is the key of the newest job that ran in it, the one
-- a resume continues; NULL after `yard session reset`. `model`, `host` and
-- `worktree` are what it ran on: a job whose model, host or worktree path
-- differs cannot resume it. `prompted_at` is when its last prompt was given
-- and `revision` the ticket revision that prompt carried, so a resume is
-- sent what is new since. SQLite cannot change a CHECK or drop a NOT NULL,
-- so the table is rebuilt, keeping every id. `activations.session_id`
-- refers to it: it is set aside and cleared first, so dropping the old table
-- breaks no reference, and put back once the new one has the rows.
-- `compactions.session_id` refers to it too and is set aside the same way.
CREATE TABLE lane_sessions_refs AS
    SELECT id, session_id FROM activations WHERE session_id IS NOT NULL;
UPDATE activations SET session_id = NULL WHERE session_id IS NOT NULL;
CREATE TABLE lane_sessions_compactions AS
    SELECT id, session_id FROM compactions WHERE session_id IS NOT NULL;
UPDATE compactions SET session_id = NULL WHERE session_id IS NOT NULL;
CREATE TABLE sessions_new (
    id            INTEGER PRIMARY KEY,
    role          TEXT,
    kind          TEXT    NOT NULL
                  CHECK (kind IN ('ticket', 'topic', 'post', 'dm', 'due', 'improve', 'lane')),
    key           TEXT    NOT NULL,
    job           TEXT,
    fixed_hash    TEXT,
    shown_seq     INTEGER,
    last_ended_at INTEGER,
    compactions   INTEGER NOT NULL DEFAULT 0,
    reset_at      INTEGER,
    reset_by      TEXT,
    reset_why     TEXT,
    created_at    INTEGER NOT NULL,
    model         TEXT,
    host          TEXT,
    worktree      TEXT,
    prompted_at   INTEGER,
    revision      INTEGER,
    CHECK ((kind = 'lane') = (role IS NULL)),
    UNIQUE (role, key)
) STRICT;
INSERT INTO sessions_new
    (id, role, kind, key, job, fixed_hash, shown_seq, last_ended_at, compactions,
     reset_at, reset_by, reset_why, created_at)
SELECT id, role, kind, key, job, fixed_hash, shown_seq, last_ended_at, compactions,
       reset_at, reset_by, reset_why, created_at
FROM sessions ORDER BY id;
DROP TABLE sessions;
ALTER TABLE sessions_new RENAME TO sessions;
UPDATE activations
SET session_id = (SELECT r.session_id FROM lane_sessions_refs AS r WHERE r.id = activations.id)
WHERE id IN (SELECT id FROM lane_sessions_refs);
DROP TABLE lane_sessions_refs;
UPDATE compactions
SET session_id = (SELECT r.session_id FROM lane_sessions_compactions AS r WHERE r.id = compactions.id)
WHERE id IN (SELECT id FROM lane_sessions_compactions);
DROP TABLE lane_sessions_compactions;
CREATE UNIQUE INDEX sessions_lane ON sessions (key) WHERE kind = 'lane';
