-- Activations (`docs/design/roles.md`, sections 3, 5, 7 and 8; ticket R5):
-- one short session `yardd` starts for one subject of a role.
--
-- `subject_id` is the subject's id as written after its kind: `4` for a
-- topic root, post, parked event or commitment, `E-<seq>` or `P-<id>` for
-- the record a `wake_on` trigger matched; NULL for `improve`. `tokens` is
-- the job's reported total (D-169-1, 1); NULL with `usage_unknown` 1 when the
-- job reported none. `retry_of` is the activation this one restarts, `again`
-- is set when a new event on the subject came while this one ran, `uncapped`
-- when the owner's own note or a start by hand started it (not held by
-- `max_tokens_per_day`), and `stop_requested_at` when `yard activation stop`
-- asked for it to end.
CREATE TABLE activations (
    id                 INTEGER PRIMARY KEY,
    role               TEXT    NOT NULL,
    subject_kind       TEXT    NOT NULL CHECK (subject_kind IN ('topic', 'post', 'park', 'due', 'improve')),
    subject_id         TEXT,
    ticket             INTEGER REFERENCES tickets (id),
    resumes            INTEGER REFERENCES activations (id),
    resumed            INTEGER NOT NULL DEFAULT 0 CHECK (resumed IN (0, 1)),
    state              TEXT    NOT NULL CHECK (state IN ('queued', 'running', 'ended')),
    end_reason         TEXT    CHECK (end_reason IN ('settled', 'waiting', 'unsettled', 'timeout', 'failed', 'stopped')),
    key                TEXT    UNIQUE,
    handle             TEXT,
    model              TEXT,
    family             TEXT,
    brief_bytes        INTEGER,
    stable_bytes       INTEGER,
    stable_hash        TEXT,
    lessons_applied    TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(lessons_applied)),
    lessons_left_out   TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(lessons_left_out)),
    seen_at            INTEGER,
    queued_at          INTEGER NOT NULL,
    started_at         INTEGER,
    ended_at           INTEGER,
    tokens_in          INTEGER,
    cache_read         INTEGER,
    cache_write        INTEGER,
    tokens_out         INTEGER,
    wall_ms            INTEGER,
    log                TEXT,
    tokens             INTEGER,
    usage_unknown      INTEGER NOT NULL DEFAULT 0 CHECK (usage_unknown IN (0, 1)),
    retry_of           INTEGER REFERENCES activations (id),
    again              INTEGER NOT NULL DEFAULT 0 CHECK (again IN (0, 1)),
    uncapped           INTEGER NOT NULL DEFAULT 0 CHECK (uncapped IN (0, 1)),
    started_by         TEXT    NOT NULL DEFAULT 'yardd',
    stop_requested_at  INTEGER,
    CHECK ((state = 'ended') = (end_reason IS NOT NULL))
) STRICT;

CREATE INDEX activations_role_state ON activations (role, state);
CREATE INDEX activations_subject ON activations (role, subject_kind, subject_id);
CREATE INDEX activations_ticket ON activations (ticket);

-- The UTC days a role's start was held by `max_tokens_per_day`, so the
-- owner gets one alert per role per day (D-169-1, 2).
CREATE TABLE activation_cap_alerts (
    role TEXT NOT NULL,
    day  TEXT NOT NULL,
    PRIMARY KEY (role, day)
) STRICT;

-- A live session attached to a topic (section 8): while its heartbeat is
-- fresh, `yardd` starts no activation for the topic.
CREATE TABLE topics_attached (
    topic_id     INTEGER PRIMARY KEY REFERENCES posts (id),
    role         TEXT    NOT NULL,
    since        INTEGER NOT NULL,
    heartbeat_at INTEGER NOT NULL
) STRICT;

-- An activation's token is valid only while the activation runs (section 7).
ALTER TABLE tokens ADD COLUMN activation_id INTEGER REFERENCES activations (id);
