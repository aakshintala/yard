-- t-1283: alerts subjects and their fresh, per-sweep sessions.
-- Preserve ids and all references while widening SQLite CHECK constraints.
PRAGMA defer_foreign_keys = ON;
CREATE TEMP TABLE activations_aside AS SELECT * FROM activations;
DROP TABLE activations;
CREATE TABLE activations (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    subject_kind TEXT NOT NULL CHECK (subject_kind IN ('topic', 'post', 'park', 'due', 'improve', 'status', 'alerts')),
    subject_id TEXT,
    ticket INTEGER REFERENCES tickets(id),
    resumes INTEGER REFERENCES activations(id),
    resumed INTEGER NOT NULL DEFAULT 0 CHECK (resumed IN (0, 1)),
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'ended')),
    end_reason TEXT CHECK (end_reason IN ('settled', 'waiting', 'unsettled', 'timeout', 'failed', 'stopped', 'compacted', 'interrupted')),
    key TEXT UNIQUE,
    handle TEXT,
    model TEXT,
    family TEXT,
    brief_bytes INTEGER,
    stable_bytes INTEGER,
    stable_hash TEXT,
    lessons_applied TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(lessons_applied)),
    lessons_left_out TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(lessons_left_out)),
    seen_at INTEGER,
    queued_at INTEGER NOT NULL,
    started_at INTEGER,
    ended_at INTEGER,
    tokens_in INTEGER,
    cache_read INTEGER,
    cache_write INTEGER,
    tokens_out INTEGER,
    wall_ms INTEGER,
    log TEXT,
    tokens INTEGER,
    usage_unknown INTEGER NOT NULL DEFAULT 0 CHECK (usage_unknown IN (0, 1)),
    retry_of INTEGER REFERENCES activations(id),
    again INTEGER NOT NULL DEFAULT 0 CHECK (again IN (0, 1)),
    uncapped INTEGER NOT NULL DEFAULT 0 CHECK (uncapped IN (0, 1)),
    started_by TEXT NOT NULL DEFAULT 'yardd',
    stop_requested_at INTEGER,
    cost_usd REAL,
    cost_per_session INTEGER CHECK (cost_per_session IN (0, 1)),
    session_id INTEGER REFERENCES sessions(id),
    standup INTEGER REFERENCES standups(id),
    last_context INTEGER,
    pass_post INTEGER,
    wait_ticket INTEGER,
    wait_why TEXT,
    declared TEXT CHECK (declared IN ('settled', 'waiting')),
    declared_on TEXT,
    declared_why TEXT,
    declared_at INTEGER,
    CHECK ((state = 'ended') = (end_reason IS NOT NULL))
) STRICT;
INSERT INTO activations SELECT * FROM activations_aside;
DROP TABLE activations_aside;
CREATE INDEX activations_role_state ON activations(role, state);
CREATE INDEX activations_subject ON activations(role, subject_kind, subject_id);
CREATE INDEX activations_ticket ON activations(ticket);
CREATE INDEX activations_session ON activations(session_id, id);
CREATE INDEX activations_wait_ticket ON activations(wait_ticket) WHERE wait_ticket IS NOT NULL;

CREATE TEMP TABLE sessions_aside AS SELECT * FROM sessions;
DROP TABLE sessions;
CREATE TABLE sessions (
    id INTEGER PRIMARY KEY,
    role TEXT,
    kind TEXT NOT NULL CHECK (kind IN ('ticket', 'topic', 'post', 'dm', 'due', 'improve', 'lane', 'alerts')),
    key TEXT NOT NULL,
    job TEXT,
    fixed_hash TEXT,
    shown_seq INTEGER,
    last_ended_at INTEGER,
    compactions INTEGER NOT NULL DEFAULT 0,
    reset_at INTEGER,
    reset_by TEXT,
    reset_why TEXT,
    created_at INTEGER NOT NULL,
    model TEXT,
    host TEXT,
    worktree TEXT,
    prompted_at INTEGER,
    revision INTEGER,
    shown_event INTEGER,
    transcript_tokens INTEGER,
    transcript_estimated INTEGER CHECK (transcript_estimated IN (0, 1)),
    CHECK ((kind = 'lane') = (role IS NULL)),
    UNIQUE(role, key)
) STRICT;
INSERT INTO sessions SELECT * FROM sessions_aside;
DROP TABLE sessions_aside;
CREATE UNIQUE INDEX sessions_lane ON sessions(key) WHERE kind = 'lane';
