CREATE INDEX activations_role_state ON activations (role, state);

CREATE INDEX activations_session ON activations (session_id, id);

CREATE INDEX activations_subject ON activations (role, subject_kind, subject_id);

CREATE INDEX activations_ticket ON activations (ticket);

CREATE INDEX archive_issue ON archive (repo, issue);

CREATE INDEX check_receipts_job ON check_receipts (job);

CREATE INDEX check_receipts_key ON check_receipts (repo, tree, command_hash, host);

CREATE INDEX commitments_role ON commitments (role, state);

CREATE INDEX commitments_ticket ON commitments (ticket, state);

CREATE INDEX compactions_session ON compactions (session_id, at);

CREATE INDEX condition_spans_open ON condition_spans (condition) WHERE closed_at IS NULL;

CREATE INDEX decision_events_decision ON decision_events (decision);

CREATE UNIQUE INDEX decision_events_one_use
    ON decision_events (decision, actor) WHERE name = 'decision.used';

CREATE UNIQUE INDEX decisions_ticket_n ON decisions (ticket_id, n) WHERE ticket_id IS NOT NULL;

CREATE UNIQUE INDEX decisions_ticket_ref ON decisions (ticket_id, ref)
    WHERE ref IS NOT NULL;

CREATE UNIQUE INDEX decisions_topic_n ON decisions (topic, n) WHERE ticket_id IS NULL;

CREATE INDEX deps_blocked_by ON deps (blocked_by);

CREATE INDEX events_at ON events (at);

CREATE INDEX events_ticket ON events (ticket_id, seq);

CREATE INDEX files_hash ON files (hash);

CREATE INDEX files_post ON files (post);

CREATE INDEX findings_review ON findings (review_id);

CREATE INDEX handoffs_ticket ON handoffs (ticket);

CREATE INDEX jobs_parent ON jobs (parent) WHERE parent IS NOT NULL;

CREATE INDEX jobs_run ON jobs (run_id);

CREATE INDEX journal_activation ON journal (activation);

CREATE INDEX journal_role ON journal (role, id);

CREATE INDEX journal_session ON journal (role, session_id, id);

CREATE INDEX lesson_changes_waiting ON lesson_changes (state, standup);

CREATE INDEX lessons_role ON lessons (role, retired_at);

CREATE INDEX lookups_role ON lookups (role, at);

CREATE INDEX main_states_at ON main_states (at);

CREATE INDEX main_states_repo ON main_states (repo, seq);

CREATE INDEX misses_ticket ON misses (ticket);

CREATE INDEX permission_requests_waiting ON permission_requests (state, activation);

CREATE INDEX posts_activation ON posts (activation) WHERE activation IS NOT NULL;

CREATE INDEX posts_at ON posts (at);

CREATE INDEX posts_reply_to ON posts (reply_to);

CREATE INDEX posts_repo_decisions ON posts (repo) WHERE reach = 'repo';

CREATE INDEX posts_topic ON posts (topic);

CREATE INDEX posts_verdicts ON posts (topic) WHERE verdict IS NOT NULL;

CREATE INDEX posts_work ON posts (work);

CREATE INDEX refusals_activation ON refusals (activation);

CREATE INDEX review_posts_head ON review_posts (ticket_id, head);

CREATE INDEX reviews_ticket ON reviews (ticket_id);

CREATE INDEX role_alerts_key ON role_alerts (key);

CREATE INDEX runs_ticket ON runs (ticket_id);

CREATE INDEX sends_activation ON sends (activation, item) WHERE activation IS NOT NULL;

CREATE INDEX sends_item ON sends (item, state);

CREATE INDEX sends_pending ON sends (state) WHERE state = 'pending';

CREATE INDEX session_runs_ticket ON session_runs (ticket);

CREATE UNIQUE INDEX sessions_lane ON sessions (key) WHERE kind = 'lane';

CREATE UNIQUE INDEX summary_jobs_one_live ON summary_jobs (topic)
    WHERE state IN ('queued', 'running');

CREATE INDEX summary_jobs_started ON summary_jobs (started_at);

CREATE INDEX summary_jobs_topic ON summary_jobs (topic, id);

CREATE INDEX ticket_actions_activation ON ticket_actions (activation, seq);

CREATE INDEX ticket_blocks_ended ON ticket_blocks (ended_at);

CREATE UNIQUE INDEX ticket_blocks_open ON ticket_blocks (ticket, blocked_by) WHERE ended_at IS NULL;

CREATE INDEX ticket_waits_ended ON ticket_waits (ended_at);

CREATE UNIQUE INDEX ticket_waits_open ON ticket_waits (ticket) WHERE ended_at IS NULL;

CREATE UNIQUE INDEX tickets_github_issue
    ON tickets (repo, github_issue)
    WHERE github_issue IS NOT NULL;

CREATE INDEX tokens_identity ON tokens (identity);

CREATE INDEX topic_members_name ON topic_members (name);

CREATE INDEX writes_activation ON writes (activation, seq);

CREATE INDEX writes_ref ON writes (kind, ref);

CREATE TABLE activation_cap_alerts (
    role TEXT NOT NULL,
    day  TEXT NOT NULL,
    PRIMARY KEY (role, day)
) STRICT;

CREATE TABLE activations (
    id                 INTEGER PRIMARY KEY,
    role               TEXT    NOT NULL,
    subject_kind       TEXT    NOT NULL CHECK (subject_kind IN ('topic', 'post', 'park', 'due', 'improve')),
    subject_id         TEXT,
    ticket             INTEGER REFERENCES tickets (id),
    resumes            INTEGER REFERENCES activations (id),
    resumed            INTEGER NOT NULL DEFAULT 0 CHECK (resumed IN (0, 1)),
    state              TEXT    NOT NULL CHECK (state IN ('queued', 'running', 'ended')),
    end_reason         TEXT    CHECK (end_reason IN ('settled', 'waiting', 'unsettled', 'timeout', 'failed', 'stopped', 'compacted')),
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
    stop_requested_at  INTEGER, cost_usd REAL, cost_per_session INTEGER CHECK (cost_per_session IN (0, 1)), session_id INTEGER REFERENCES sessions (id), standup INTEGER REFERENCES standups(id), permissions_refused INTEGER NOT NULL DEFAULT 0, last_context INTEGER,
    CHECK ((state = 'ended') = (end_reason IS NOT NULL))
) STRICT;

CREATE TABLE archive (
    id      INTEGER PRIMARY KEY,
    repo    TEXT    NOT NULL,
    issue   INTEGER NOT NULL,
    comment INTEGER NOT NULL CHECK (comment IN (0, 1)),
    title   TEXT    NOT NULL,
    author  TEXT    NOT NULL,
    body    TEXT    NOT NULL,
    url     TEXT    NOT NULL UNIQUE
) STRICT;

CREATE VIRTUAL TABLE archive_text USING fts5 (
    title, body, content = 'archive', content_rowid = 'id'
);

CREATE TABLE 'archive_text_config'(k PRIMARY KEY, v) WITHOUT ROWID;

CREATE TABLE 'archive_text_data'(id INTEGER PRIMARY KEY, block BLOB);

CREATE TABLE 'archive_text_docsize'(id INTEGER PRIMARY KEY, sz BLOB);

CREATE TABLE 'archive_text_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;

CREATE TABLE audit (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    actor   TEXT    NOT NULL,
    action  TEXT    NOT NULL,
    subject TEXT    NOT NULL,
    at      INTEGER NOT NULL
) STRICT;

CREATE TABLE check_receipts (
    id           INTEGER PRIMARY KEY,
    repo         TEXT    NOT NULL,
    tree         TEXT    NOT NULL,
    command_hash TEXT    NOT NULL,
    tools        TEXT    NOT NULL,
    host         TEXT    NOT NULL,
    job          INTEGER NOT NULL REFERENCES jobs (id),
    at           INTEGER NOT NULL
) STRICT;

CREATE TABLE claims (
    ticket_id  INTEGER PRIMARY KEY REFERENCES tickets (id),
    holder     TEXT    NOT NULL,
    claimed_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
, gen INTEGER NOT NULL DEFAULT 0, seen_seq INTEGER NOT NULL DEFAULT 0) STRICT;

CREATE TABLE commitments (
    id          INTEGER PRIMARY KEY,
    role        TEXT    NOT NULL,
    trigger     TEXT    NOT NULL,
    ticket      INTEGER REFERENCES tickets (id),
    fire_at     INTEGER,
    text        TEXT    NOT NULL CHECK (length(CAST(text AS BLOB)) <= 400),
    state       TEXT    NOT NULL CHECK (state IN ('open', 'fired', 'done', 'dropped')),
    created_at  INTEGER NOT NULL,
    created_by  TEXT    NOT NULL,
    activation  INTEGER,
    fired_at    INTEGER,
    fired_post  INTEGER REFERENCES posts (id),
    closed_at   INTEGER,
    closed_by   TEXT,
    closed_text TEXT
, repeat INTEGER NOT NULL DEFAULT 0 CHECK (repeat IN (0, 1)), fires INTEGER NOT NULL DEFAULT 0 CHECK (fires >= 0), closed_activation INTEGER REFERENCES activations (id)) STRICT;

CREATE TABLE compactions (
    id            INTEGER PRIMARY KEY,
    session_id    INTEGER REFERENCES sessions (id),
    activation    INTEGER NOT NULL REFERENCES activations (id),
    at            INTEGER NOT NULL,
    tokens_before INTEGER,
    tokens_after  INTEGER,
    mark          TEXT,
    UNIQUE (activation, mark)
) STRICT;

CREATE TABLE condition_holders (
    key    TEXT    NOT NULL REFERENCES conditions (key),
    ticket INTEGER NOT NULL, kind TEXT, tier TEXT, skipped TEXT, reasons TEXT,
    PRIMARY KEY (key, ticket)
) STRICT;

CREATE TABLE condition_spans (
    id           INTEGER PRIMARY KEY,
    condition    TEXT    NOT NULL,
    opened_at    INTEGER NOT NULL,
    closed_at    INTEGER,
    peak_tickets INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE condition_spans_cut (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    cut_at INTEGER NOT NULL
) STRICT;

CREATE TABLE conditions (
    key       TEXT    PRIMARY KEY,
    opened_at INTEGER NOT NULL,
    alert     INTEGER
, role TEXT, detail TEXT) STRICT;

CREATE TABLE console_sessions (
    hash       TEXT    PRIMARY KEY,
    credential INTEGER NOT NULL REFERENCES owner_credentials (id),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;

CREATE TABLE counters (
    name  TEXT    PRIMARY KEY,
    value INTEGER NOT NULL
) STRICT;

CREATE TABLE decision_events (
    id       INTEGER PRIMARY KEY,
    decision INTEGER NOT NULL REFERENCES decisions (id),
    name     TEXT    NOT NULL
             CHECK (name IN ('decision.used', 'decision.ended', 'decision.confirmed')),
    actor    TEXT    NOT NULL,
    payload  TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(payload)),
    at       INTEGER NOT NULL
) STRICT;

CREATE TABLE "decisions" (
    id           INTEGER PRIMARY KEY,
    ticket_id    INTEGER REFERENCES tickets (id),
    topic        INTEGER REFERENCES posts (id),
    n            INTEGER NOT NULL,
    kind         TEXT    NOT NULL
                 CHECK (kind IN ('owner', 'team', 'role', 'owner_session')),
    text         TEXT    NOT NULL,
    doc          TEXT,
    ratified_by  TEXT,
    at           INTEGER NOT NULL,
    decided_by   TEXT,
    ratified_at  INTEGER,
    after_seq    INTEGER,
    recorded_by  TEXT,
    said_at      INTEGER,
    unparked     INTEGER NOT NULL DEFAULT 0,
    retracted_at INTEGER,
    retracted_by TEXT, ref TEXT, url TEXT, activation INTEGER REFERENCES activations (id), asked TEXT, covers TEXT, life TEXT
    CHECK (life IS NULL OR life IN ('once', 'until', 'standing')), until_at INTEGER, ends_when TEXT, keep_list TEXT, for_roles TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(for_roles)), needs_confirm INTEGER NOT NULL DEFAULT 0,
    CHECK (ticket_id IS NOT NULL OR topic IS NOT NULL),
    CHECK ((kind = 'owner_session') = (recorded_by IS NOT NULL AND said_at IS NOT NULL))
) STRICT;

CREATE TABLE deps (
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    blocked_by INTEGER NOT NULL REFERENCES tickets (id),
    PRIMARY KEY (ticket_id, blocked_by),
    CHECK (ticket_id <> blocked_by)
) STRICT, WITHOUT ROWID;

CREATE TABLE events (
    seq       INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL REFERENCES tickets (id),
    name      TEXT    NOT NULL,
    payload   TEXT    NOT NULL CHECK (json_valid(payload)),
    at        INTEGER NOT NULL
) STRICT;

CREATE TABLE file_uploads (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    by   TEXT    NOT NULL,
    name TEXT    NOT NULL,
    size INTEGER NOT NULL,
    at   INTEGER NOT NULL
) STRICT;

CREATE TABLE files (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    post    INTEGER REFERENCES posts (id),
    name    TEXT    NOT NULL,
    kind    TEXT    NOT NULL,
    size    INTEGER NOT NULL,
    hash    TEXT    NOT NULL,
    width   INTEGER,
    height  INTEGER,
    by      TEXT    NOT NULL,
    at      INTEGER NOT NULL,
    removed INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE findings (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    review_id INTEGER NOT NULL REFERENCES reviews (id),
    body      TEXT    NOT NULL,
    state     TEXT    NOT NULL
, cause TEXT CHECK (cause IS NULL OR cause IN ('implementation', 'regression', 'spec_gap', 'test_gap', 'environment', 'older', 'disputed')), blocks_main INTEGER NOT NULL DEFAULT 0 CHECK (blocks_main IN (0, 1)), follow_up INTEGER REFERENCES tickets (id), unasked INTEGER NOT NULL DEFAULT 0 CHECK (unasked IN (0, 1))) STRICT;

CREATE TABLE github_calls (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    app       TEXT    NOT NULL,
    method    TEXT    NOT NULL,
    route     TEXT    NOT NULL,
    -- NULL when no answer came back.
    status    INTEGER,
    -- The `x-ratelimit-remaining` header, when the answer had one.
    remaining INTEGER,
    -- The ticket the call was made for; NULL for a call made for none.
    ticket    INTEGER
, actor TEXT, outcome TEXT) STRICT;

CREATE TABLE handoffs (
    id      INTEGER PRIMARY KEY,
    job     INTEGER NOT NULL UNIQUE REFERENCES jobs (id),
    ticket  INTEGER NOT NULL REFERENCES tickets (id),
    node    TEXT    NOT NULL,
    outcome TEXT    NOT NULL,
    form    TEXT    NOT NULL,
    at      INTEGER NOT NULL
) STRICT;

CREATE TABLE holds (
    ticket_id INTEGER NOT NULL REFERENCES tickets (id),
    kind      TEXT    NOT NULL CHECK (kind IN ('date', 'sighting', 'issue')),
    issue     INTEGER NOT NULL DEFAULT 0,
    until     INTEGER,
    set_at    INTEGER NOT NULL, runs_asked_at INTEGER,
    PRIMARY KEY (ticket_id, kind, issue),
    CHECK ((kind = 'date') = (until IS NOT NULL)),
    CHECK ((kind = 'issue') = (issue > 0))
) STRICT, WITHOUT ROWID;

CREATE TABLE host_workers (
    host    TEXT PRIMARY KEY,
    version TEXT NOT NULL,
    threads INTEGER,
    down_at INTEGER
);

CREATE TABLE issue_polls (
    repo  TEXT PRIMARY KEY,
    since TEXT NOT NULL
, only_label TEXT) STRICT;

CREATE TABLE issue_published (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id),
    title     TEXT,
    body      TEXT,
    labels    TEXT,
    milestone TEXT
, filing TEXT, claimed_until INTEGER) STRICT;

CREATE TABLE job_caps (
    host TEXT    PRIMARY KEY,
    jobs INTEGER NOT NULL CHECK (jobs >= 0)
) STRICT, WITHOUT ROWID;

CREATE TABLE job_tools (
    job_id   INTEGER PRIMARY KEY REFERENCES jobs (id),
    version  TEXT    NOT NULL,
    unpinned TEXT    NOT NULL DEFAULT '[]',
    moving   TEXT
) STRICT;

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
    cost_source        TEXT, review_nonce TEXT, review_head TEXT,
    CHECK (run_id IS NOT NULL OR parent IS NOT NULL)
) STRICT;

CREATE TABLE journal (
    id          INTEGER PRIMARY KEY,
    role        TEXT    NOT NULL,
    activation  INTEGER NOT NULL REFERENCES activations (id),
    session_id  TEXT    NOT NULL,
    ticket      INTEGER REFERENCES tickets (id),
    topic       INTEGER REFERENCES posts (id),
    text        TEXT    NOT NULL,
    at          INTEGER NOT NULL,
    closed_by   INTEGER REFERENCES journal (id)
) STRICT;

CREATE TABLE ledger (
    id            INTEGER PRIMARY KEY,
    standup       INTEGER NOT NULL REFERENCES standups(id),
    -- What changed, with its id.
    change        TEXT    NOT NULL,
    lesson_change INTEGER REFERENCES lesson_changes(id),
    by            TEXT    NOT NULL,
    evidence      TEXT,
    state         TEXT    NOT NULL CHECK (state IN ('proposed', 'applied', 'dropped')),
    -- The figure, and what it is measured for: a role, or a repo, and for
    -- `parks_per_day` the park reason (NULL: every reason).
    measure       TEXT,
    role          TEXT,
    repo          TEXT,
    reason        TEXT,
    value_then    REAL,
    events_then   INTEGER,
    measured_at   INTEGER,
    check_after   INTEGER NOT NULL DEFAULT 7,
    due_at        INTEGER,
    outcome       TEXT    CHECK (outcome IN ('helped', 'no_change', 'worse', 'too_few')),
    outcome_at    INTEGER,
    note          TEXT,
    at            INTEGER NOT NULL
);

CREATE TABLE lesson_changes (
    id         INTEGER PRIMARY KEY,
    -- Set when a stand-up opens with it; NULL while it waits for one.
    standup    INTEGER REFERENCES standups(id),
    role       TEXT    NOT NULL,
    op         TEXT    NOT NULL CHECK (op IN ('add', 'rescope', 'retire')),
    -- The lesson a rescope or retire changes, or the one an add replaces.
    lesson     INTEGER REFERENCES lessons(id),
    -- The command's arguments, as JSON.
    args       TEXT    NOT NULL CHECK (json_valid(args)),
    evidence   TEXT,
    state      TEXT    NOT NULL DEFAULT 'proposed'
                       CHECK (state IN ('proposed', 'applied', 'dropped')),
    activation INTEGER NOT NULL REFERENCES activations(id),
    at         INTEGER NOT NULL,
    -- The lesson the apply wrote or retired, when and why it was dropped.
    result     INTEGER REFERENCES lessons(id),
    closed_at  INTEGER,
    why        TEXT
);

CREATE TABLE lesson_scopes (
    lesson INTEGER NOT NULL REFERENCES lessons (id),
    scope  TEXT    NOT NULL,
    PRIMARY KEY (lesson, scope)
) STRICT;

CREATE TABLE lessons (
    id                      INTEGER PRIMARY KEY,
    role                    TEXT    NOT NULL,
    kind                    TEXT    NOT NULL CHECK (kind IN ('command', 'quirk', 'fact')),
    text                    TEXT    NOT NULL CHECK (length(CAST(text AS BLOB)) <= 400),
    evidence                TEXT    NOT NULL,
    created_at              INTEGER NOT NULL,
    created_by              TEXT    NOT NULL,
    activation              INTEGER,
    last_applied_at         INTEGER,
    last_applied_activation INTEGER,
    replaces                INTEGER REFERENCES lessons (id),
    retired_at              INTEGER,
    retired_by              TEXT,
    retired_why             TEXT,
    retired_evidence        TEXT
, retired_activation INTEGER REFERENCES activations (id)) STRICT;

CREATE TABLE lookups (
    id         INTEGER PRIMARY KEY,
    role       TEXT    NOT NULL,
    activation INTEGER REFERENCES activations (id),
    kind       TEXT    NOT NULL CHECK (kind IN ('search', 'query', 'session_show')),
    rows       INTEGER NOT NULL CHECK (rows >= 0),
    at         INTEGER NOT NULL
) STRICT;

CREATE TABLE main_failed (
    repo   TEXT PRIMARY KEY,
    detail TEXT NOT NULL
) STRICT;

CREATE TABLE main_states (
    seq   INTEGER PRIMARY KEY AUTOINCREMENT,
    repo  TEXT    NOT NULL,
    state TEXT    NOT NULL CHECK (state IN ('red', 'green')),
    at    INTEGER NOT NULL
) STRICT;

CREATE TABLE merge_attempts (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id)
) STRICT;

CREATE TABLE merge_holds (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id),
    by        TEXT    NOT NULL,
    why       TEXT    NOT NULL,
    since     INTEGER NOT NULL
) STRICT;

CREATE TABLE merge_locks (
    repo       TEXT    PRIMARY KEY,
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    holder     TEXT    NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;

CREATE TABLE milestone_events (
    id      INTEGER PRIMARY KEY,
    name    TEXT    NOT NULL CHECK (name IN ('milestone.ranked')),
    payload TEXT    NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;

CREATE TABLE milestones (
    repo TEXT    NOT NULL,
    name TEXT    NOT NULL,
    rank INTEGER NOT NULL CHECK (rank >= 1),
    PRIMARY KEY (repo, name)
) STRICT;

CREATE TABLE milestones_config_pending (
    pending INTEGER PRIMARY KEY CHECK (pending = 1)
) STRICT;

CREATE TABLE "misses" (
    id      INTEGER PRIMARY KEY,
    post_id INTEGER REFERENCES posts (id),
    kind    TEXT    NOT NULL CHECK (kind IN ('context', 'commitment', 'spec_gap')),
    by      TEXT    NOT NULL,
    why     TEXT    NOT NULL,
    at      INTEGER NOT NULL,
    ticket  INTEGER REFERENCES tickets (id),
    finding INTEGER REFERENCES findings (id),
    against TEXT, activation INTEGER REFERENCES activations (id),
    CHECK ((kind = 'spec_gap') = (post_id IS NULL)),
    CHECK ((kind = 'spec_gap') = (ticket IS NOT NULL)),
    CHECK ((kind = 'spec_gap') = (finding IS NOT NULL)),
    CHECK ((kind = 'spec_gap') = (against IS NOT NULL))
) STRICT;

CREATE TABLE owner_credentials (
    id            INTEGER PRIMARY KEY,
    credential_id TEXT    NOT NULL UNIQUE,
    passkey       TEXT    NOT NULL CHECK (json_valid(passkey)),
    label         TEXT    NOT NULL,
    created_at    INTEGER NOT NULL,
    last_used_at  INTEGER,
    revoked_at    INTEGER
, sign_count INTEGER NOT NULL DEFAULT 0) STRICT;

CREATE TABLE owner_enrolments (
    code_hash  TEXT    PRIMARY KEY,
    label      TEXT    NOT NULL,
    expires_at INTEGER NOT NULL,
    used_at    INTEGER,
    state      TEXT
) STRICT;

CREATE TABLE owner_writes (
    post    INTEGER PRIMARY KEY REFERENCES posts (id),
    passkey TEXT    NOT NULL,
    signed  INTEGER NOT NULL CHECK (signed IN (0, 1))
) STRICT;

CREATE TABLE pause (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    paused_by TEXT NOT NULL,
    reason TEXT,
    since INTEGER NOT NULL
);

CREATE TABLE permission_requests (
    id          INTEGER PRIMARY KEY,
    activation  INTEGER NOT NULL REFERENCES activations (id),
    role        TEXT    NOT NULL,
    tool        TEXT    NOT NULL,
    input       TEXT    NOT NULL,
    removed     INTEGER NOT NULL DEFAULT 0,
    reason      TEXT    NOT NULL DEFAULT '',
    session     TEXT,
    post        INTEGER REFERENCES posts (id),
    asked_at    INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    state       TEXT    NOT NULL DEFAULT 'waiting'
                CHECK (state IN ('waiting', 'allowed', 'denied', 'expired')),
    note        TEXT,
    why         TEXT    CHECK (why IN ('timeout', 'session_ended', 'worker_gone', 'restart')),
    answered_at INTEGER,
    CHECK ((state = 'expired') = (why IS NOT NULL))
) STRICT;

CREATE TABLE pictures (
    name  TEXT    PRIMARY KEY,
    type  TEXT    NOT NULL,
    bytes BLOB    NOT NULL,
    size  INTEGER NOT NULL,
    hash  TEXT    NOT NULL,
    at    INTEGER NOT NULL
) STRICT;

CREATE TABLE post_pickups (
    post INTEGER NOT NULL REFERENCES posts (id),
    role TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (post, role)
) WITHOUT ROWID;

CREATE TABLE "posts" (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    sender    TEXT    NOT NULL,
    addressee TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'answer', 'decision', 'alert', 'report', 'note', 'reply', 'closed', 'due', 'park', 'event', 'action', 'permission')),
    ticket    INTEGER REFERENCES tickets (id),
    reply_to  INTEGER REFERENCES "posts" (id),
    body      TEXT    NOT NULL,
    topic     INTEGER REFERENCES "posts" (id),
    tags      TEXT    NOT NULL DEFAULT '[]',
    cc        TEXT    NOT NULL DEFAULT '[]',
    headline  TEXT, reach TEXT CHECK (reach IN ('ticket', 'repo')), repo TEXT, doc TEXT, doc_ticket INTEGER REFERENCES tickets (id), replaces INTEGER REFERENCES posts (id), work INTEGER REFERENCES works (id), key TEXT, quiet INTEGER NOT NULL DEFAULT 0 CHECK (quiet IN (0, 1)), activation INTEGER REFERENCES activations (id), title TEXT, detail TEXT, lane INTEGER NOT NULL DEFAULT 0 CHECK (lane IN (0, 1)), major INTEGER CHECK (major IN (0, 1)), verdict TEXT CHECK (verdict IN ('ratified', 'objection')), quote INTEGER,
    CHECK (kind NOT IN ('answer', 'reply', 'closed') OR reply_to IS NOT NULL),
    CHECK (kind NOT IN ('answer', 'reply', 'closed', 'event') OR topic IS NOT NULL),
    CHECK (kind IN ('answer', 'reply', 'closed', 'event', 'question') OR topic IS NULL)
) STRICT;

CREATE TABLE push_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    permission INTEGER NOT NULL,
    needs_you INTEGER NOT NULL,
    alerts INTEGER NOT NULL,
    replies INTEGER NOT NULL
);

CREATE TABLE push_subscriptions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    endpoint TEXT NOT NULL UNIQUE,
    p256dh TEXT NOT NULL,
    auth TEXT NOT NULL,
    label TEXT NOT NULL,
    -- The key pair and console origin it was made under (`crate::push::binding`);
    -- a subscription whose binding is no longer the current one is ended.
    bound_to TEXT NOT NULL,
    added_at INTEGER NOT NULL,
    last_sent_at INTEGER,
    -- When this device's sends began failing; NULL while they succeed.
    failing_since INTEGER
);

CREATE TABLE quota_readings (
    provider  TEXT    PRIMARY KEY,
    status    TEXT    NOT NULL
        CHECK (status IN ('healthy', 'warning', 'critical', 'depleted', 'unknown')),
    left_pct  INTEGER,
    resets_at INTEGER,
    at        INTEGER NOT NULL,
    source    TEXT    NOT NULL CHECK (source IN ('feed', 'job'))
) STRICT;

CREATE TABLE reads (
    topic INTEGER PRIMARY KEY REFERENCES posts (id),
    post  INTEGER NOT NULL,
    at    INTEGER NOT NULL
) STRICT;

CREATE TABLE refusals (
    id         INTEGER PRIMARY KEY,
    activation INTEGER NOT NULL REFERENCES activations (id),
    command    TEXT    NOT NULL,
    error      TEXT    NOT NULL,
    at         INTEGER NOT NULL
) STRICT;

CREATE TABLE review_posts (
    seq       INTEGER PRIMARY KEY,
    ticket_id INTEGER NOT NULL REFERENCES tickets(id),
    repo      TEXT    NOT NULL,
    head      TEXT    NOT NULL,
    epoch     INTEGER NOT NULL,
    at        INTEGER NOT NULL
) STRICT;

CREATE TABLE review_receipts (
    job_id     INTEGER PRIMARY KEY REFERENCES jobs(id),
    key        TEXT    NOT NULL,
    ticket_id  INTEGER NOT NULL REFERENCES tickets(id),
    repo       TEXT    NOT NULL,
    head       TEXT    NOT NULL,
    connection TEXT    NOT NULL,
    answer     TEXT    NOT NULL CHECK (answer IN ('started', 'find', 'result')),
    at         INTEGER NOT NULL
) STRICT;

CREATE TABLE review_trust (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    at INTEGER NOT NULL,
    by TEXT    NOT NULL
) STRICT;

CREATE TABLE review_trust_epoch (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    epoch INTEGER NOT NULL,
    -- The newest event in the record when the counter last rose: an event
    -- up to it is from before `trust-on`.
    event_seq INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE reviews (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL REFERENCES tickets (id),
    kind      TEXT    NOT NULL,
    commit_id TEXT    NOT NULL,
    job_id    INTEGER NOT NULL REFERENCES jobs (id),
    at        INTEGER NOT NULL
) STRICT;

CREATE TABLE role_alerts (
    id        INTEGER PRIMARY KEY,
    kind      TEXT    NOT NULL,
    key       TEXT    NOT NULL,
    role      TEXT    NOT NULL,
    ticket    INTEGER,
    post      INTEGER,
    owner     INTEGER,
    handed_by TEXT,
    card      TEXT    NOT NULL,
    at        INTEGER NOT NULL,
    ended_at  INTEGER,
    closed_by TEXT
) STRICT;

CREATE TABLE role_marks (
    role   TEXT    PRIMARY KEY,
    glyph  TEXT    NOT NULL,
    colour TEXT    NOT NULL,
    at     INTEGER NOT NULL,
    UNIQUE (glyph, colour)
) STRICT;

CREATE TABLE role_status (
    name    TEXT    PRIMARY KEY,
    doing   TEXT    NOT NULL,
    since   INTEGER NOT NULL,
    waiting TEXT    NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE runs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    host       TEXT    NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER,
    outcome    TEXT
, after_seq INTEGER) STRICT;

CREATE VIRTUAL TABLE search_text USING fts5 (
    text,
    kind   UNINDEXED,
    name   UNINDEXED,
    role   UNINDEXED,
    ticket UNINDEXED,
    at     UNINDEXED
);

CREATE TABLE 'search_text_config'(k PRIMARY KEY, v) WITHOUT ROWID;

CREATE TABLE 'search_text_content'(id INTEGER PRIMARY KEY, c0, c1, c2, c3, c4, c5);

CREATE TABLE 'search_text_data'(id INTEGER PRIMARY KEY, block BLOB);

CREATE TABLE 'search_text_docsize'(id INTEGER PRIMARY KEY, sz BLOB);

CREATE TABLE 'search_text_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;

CREATE TABLE sends (
    id          INTEGER PRIMARY KEY,
    job         TEXT    NOT NULL,
    ticket      INTEGER,
    activation  INTEGER,
    item        TEXT    NOT NULL,
    kind        TEXT    NOT NULL CHECK (kind IN ('decision', 'note', 'post')),
    text        TEXT    NOT NULL,
    state       TEXT    NOT NULL DEFAULT 'pending'
                CHECK (state IN ('pending', 'sent', 'held', 'ended', 'briefed')),
    rearm       INTEGER NOT NULL DEFAULT 0 CHECK (rearm IN (0, 1)),
    at          INTEGER NOT NULL,
    answered_at INTEGER,
    -- 1 while the deliverer has the message with the supervisor, whose
    -- answer is not in yet: an activation ending then leaves it pending.
    sending     INTEGER NOT NULL DEFAULT 0 CHECK (sending IN (0, 1)),
    UNIQUE (job, item)
) STRICT;

CREATE TABLE session_days (
    role        TEXT    NOT NULL,
    day         TEXT    NOT NULL CHECK (date(day) IS day),
    tokens_in   INTEGER NOT NULL CHECK (tokens_in >= 0),
    cache_read  INTEGER NOT NULL CHECK (cache_read >= 0),
    cache_write INTEGER NOT NULL CHECK (cache_write >= 0),
    tokens_out  INTEGER NOT NULL CHECK (tokens_out >= 0),
    wall_ms     INTEGER NOT NULL CHECK (wall_ms >= 0),
    turns       INTEGER NOT NULL CHECK (turns >= 0),
    recorded_by TEXT    NOT NULL,
    recorded_at INTEGER NOT NULL, cost_usd REAL CHECK (cost_usd >= 0),
    PRIMARY KEY (role, day)
) STRICT;

CREATE TABLE session_events (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    run  INTEGER NOT NULL REFERENCES session_runs (id),
    n    INTEGER NOT NULL,
    at   INTEGER NOT NULL,
    kind TEXT    NOT NULL,
    text TEXT    NOT NULL,
    meta TEXT    NOT NULL CHECK (json_valid(meta)),
    UNIQUE (run, n)
) STRICT;

CREATE VIRTUAL TABLE session_events_fts USING fts5 (text, result);

CREATE TABLE 'session_events_fts_config'(k PRIMARY KEY, v) WITHOUT ROWID;

CREATE TABLE 'session_events_fts_content'(id INTEGER PRIMARY KEY, c0, c1);

CREATE TABLE 'session_events_fts_data'(id INTEGER PRIMARY KEY, block BLOB);

CREATE TABLE 'session_events_fts_docsize'(id INTEGER PRIMARY KEY, sz BLOB);

CREATE TABLE 'session_events_fts_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;

CREATE TABLE session_runs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    job        TEXT    NOT NULL UNIQUE,
    session_id TEXT,
    ticket     INTEGER,
    role       TEXT,
    kind       TEXT    NOT NULL,
    side       TEXT,
    outside    INTEGER NOT NULL DEFAULT 0,
    harness    TEXT,
    model      TEXT,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER,
    removed    INTEGER NOT NULL DEFAULT 0,
    events     INTEGER NOT NULL DEFAULT 0,
    pruned_at  INTEGER
) STRICT;

CREATE TABLE "sessions" (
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

CREATE TABLE setting_events (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    name    TEXT    NOT NULL,
    payload TEXT    NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;

CREATE TABLE settings (
    key     TEXT    PRIMARY KEY,
    -- The value as TOML text: `3`, `"x"`, `["a", "b"]`.
    value   TEXT    NOT NULL,
    by      TEXT    NOT NULL,
    why     TEXT    NOT NULL,
    at      INTEGER NOT NULL,
    -- Why the file no longer allows the value, when start found it so: the
    -- file's value is in force instead. NULL while the value is used.
    ignored TEXT
) STRICT;

CREATE TABLE slot_holds (
    key      TEXT    PRIMARY KEY,
    host     TEXT    NOT NULL,
    ticket   INTEGER,
    repo     TEXT    NOT NULL,
    slot     INTEGER NOT NULL CHECK (slot >= 1),
    builds   INTEGER,
    mem_mb   INTEGER NOT NULL,
    disk_gb  INTEGER NOT NULL,
    until_ms INTEGER,
    claim_by_ms INTEGER,
    guard_pid INTEGER
) STRICT;

CREATE TABLE slots (
    host      TEXT    PRIMARY KEY,
    lane_cap  INTEGER NOT NULL CHECK (lane_cap >= 0),
    build_cap INTEGER NOT NULL CHECK (build_cap >= 0)
) STRICT, WITHOUT ROWID;

CREATE TABLE standup_objections (
    id                INTEGER PRIMARY KEY,
    change            INTEGER NOT NULL REFERENCES lesson_changes(id),
    role              TEXT    NOT NULL,
    post              INTEGER NOT NULL REFERENCES posts(id),
    at                INTEGER NOT NULL,
    withdrawn_post    INTEGER REFERENCES posts(id),
    answer_activation INTEGER REFERENCES activations(id),
    hold_activation   INTEGER REFERENCES activations(id),
    UNIQUE (change, role)
);

CREATE TABLE standups (
    id              INTEGER PRIMARY KEY,
    -- When the round's `improve` runs were queued.
    started_at      INTEGER NOT NULL,
    -- When yardd opened the topic, and its root post.
    opened_at       INTEGER,
    topic           INTEGER REFERENCES posts(id),
    -- The roles whose run had not ended at the open, as a JSON array.
    missing         TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(missing)),
    -- When the chair's activation was queued.
    chair_queued_at INTEGER,
    -- The chair's summary to the owner.
    summary         INTEGER REFERENCES posts(id),
    closed_at       INTEGER
);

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

CREATE TABLE ticket_actions (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    action     TEXT    NOT NULL,
    activation INTEGER NOT NULL REFERENCES activations (id),
    at         INTEGER NOT NULL
) STRICT;

CREATE TABLE ticket_blocks (
    id         INTEGER PRIMARY KEY,
    ticket     INTEGER NOT NULL,
    blocked_by INTEGER NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER
) STRICT;

CREATE TABLE ticket_blocks_from (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    from_at INTEGER NOT NULL
) STRICT;

CREATE TABLE ticket_notes (
    ticket_id INTEGER NOT NULL PRIMARY KEY REFERENCES tickets (id),
    text      TEXT    NOT NULL,
    author    TEXT    NOT NULL,
    url       TEXT    NOT NULL,
    at        INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE ticket_waits (
    id         INTEGER PRIMARY KEY,
    ticket     INTEGER NOT NULL,
    reason     TEXT    NOT NULL,
    host       TEXT,
    cause      TEXT,
    detail     TEXT,
    holds_lane INTEGER NOT NULL CHECK (holds_lane IN (0, 1)),
    started_at INTEGER NOT NULL,
    ended_at   INTEGER
) STRICT;

CREATE TABLE ticket_waits_cut (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    cut_at INTEGER NOT NULL
) STRICT;

CREATE TABLE tickets (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    github_issue INTEGER,
    repo         TEXT    NOT NULL,
    title        TEXT    NOT NULL,
    body         TEXT    NOT NULL,
    state        TEXT    NOT NULL,
    kind         TEXT    NOT NULL,
    internal     INTEGER NOT NULL,
    created_at   INTEGER NOT NULL
, tier TEXT NOT NULL DEFAULT 'normal'
    CHECK (tier IN ('small', 'normal', 'deep')), filed_by TEXT, priority TEXT NOT NULL DEFAULT 'normal', priority_by TEXT, priority_why TEXT, priority_at INTEGER, revision INTEGER NOT NULL DEFAULT 1, labels TEXT NOT NULL DEFAULT '[]', milestone TEXT, branch TEXT, rounds_before INTEGER NOT NULL DEFAULT 0
    CHECK (rounds_before >= 0), diagnose_first INTEGER NOT NULL DEFAULT 0, fixes_main_by TEXT, fixes_main_why TEXT, fixes_main_at INTEGER, imported_label TEXT, outside INTEGER NOT NULL DEFAULT 0, host_mark TEXT, not_harness TEXT NOT NULL DEFAULT '[]', activation INTEGER REFERENCES activations (id), work INTEGER REFERENCES works(id), run_mark INTEGER NOT NULL DEFAULT 0) STRICT;

CREATE TABLE tokens (
    id             INTEGER PRIMARY KEY,
    identity       TEXT    NOT NULL,
    hash           TEXT    NOT NULL UNIQUE,
    scope          TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(scope)),
    bind_uid       INTEGER,
    ticket_id      INTEGER REFERENCES tickets (id),
    claim_gen      INTEGER,
    created_at     INTEGER NOT NULL,
    expires_at     INTEGER,
    revoked_at     INTEGER,
    revoked_by     TEXT,
    last_used_at   INTEGER,
    last_used_from TEXT
, replaces INTEGER REFERENCES tokens (id), activation_id INTEGER REFERENCES activations (id)) STRICT;

CREATE TABLE tools_deployed (
    n          INTEGER PRIMARY KEY REFERENCES tools_wanted (n),
    unanswered TEXT    NOT NULL,
    at         INTEGER NOT NULL
) STRICT;

CREATE TABLE tools_wanted (
    n      INTEGER PRIMARY KEY AUTOINCREMENT,
    repo   TEXT    NOT NULL,
    sha    TEXT    NOT NULL,
    ticket INTEGER REFERENCES tickets (id),
    pr     INTEGER,
    by     TEXT    NOT NULL,
    at     INTEGER NOT NULL
) STRICT;

CREATE TABLE topic_members (
    topic    INTEGER NOT NULL REFERENCES posts (id),
    name     TEXT    NOT NULL,
    since    INTEGER NOT NULL,
    added_by TEXT    NOT NULL,
    muted    INTEGER NOT NULL DEFAULT 0 CHECK (muted IN (0, 1)),
    PRIMARY KEY (topic, name)
) STRICT;

CREATE TABLE topic_summaries (
    topic INTEGER PRIMARY KEY REFERENCES posts (id),
    upto  INTEGER NOT NULL REFERENCES posts (id),
    text  TEXT    NOT NULL,
    at    INTEGER NOT NULL,
    job   INTEGER NOT NULL REFERENCES summary_jobs (id)
) STRICT;

CREATE TABLE topics_attached (
    topic_id     INTEGER PRIMARY KEY REFERENCES posts (id),
    role         TEXT    NOT NULL,
    since        INTEGER NOT NULL,
    heartbeat_at INTEGER NOT NULL
) STRICT;

CREATE TABLE triage_notes (
    post INTEGER PRIMARY KEY REFERENCES posts (id)
) STRICT;

CREATE TABLE unstarted_posts (
    post INTEGER NOT NULL,
    role TEXT NOT NULL,
    PRIMARY KEY (post, role)
) WITHOUT ROWID;

CREATE TABLE waiters (
    id        INTEGER PRIMARY KEY,
    name      TEXT    NOT NULL,
    addr      TEXT,
    opened_at INTEGER NOT NULL,
    closed_at INTEGER
) STRICT;

CREATE TABLE webauthn_challenges (
    challenge   TEXT    PRIMARY KEY,
    action_hash TEXT    NOT NULL,
    state       TEXT    NOT NULL,
    expires_at  INTEGER NOT NULL
, session_hash TEXT) STRICT;

CREATE TABLE works (
    id        INTEGER PRIMARY KEY,
    slug      TEXT    NOT NULL UNIQUE,
    name      TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('work', 'stream')),
    scope     TEXT    NOT NULL,
    opened_by TEXT    NOT NULL,
    keeper    TEXT,
    at        INTEGER NOT NULL,
    last_at   INTEGER NOT NULL, hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
    CHECK ((kind = 'stream') = (keeper IS NOT NULL))
) STRICT;

CREATE TABLE writes (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    kind       TEXT    NOT NULL
               CHECK (kind IN ('post', 'decision', 'journal', 'commitment', 'lesson')),
    ref        INTEGER NOT NULL,
    op         TEXT    NOT NULL CHECK (op IN ('new', 'done', 'dropped', 'retired')),
    activation INTEGER,
    at         INTEGER NOT NULL
) STRICT;

CREATE TABLE yardd_runs (
    id            INTEGER PRIMARY KEY,
    started_at    INTEGER NOT NULL,
    first_tick_at INTEGER,
    last_seen_at  INTEGER NOT NULL
, version TEXT) STRICT;

CREATE TRIGGER archive_indexed AFTER INSERT ON archive BEGIN
    INSERT INTO archive_text (rowid, title, body) VALUES (new.id, new.title, new.body);
END;

CREATE TRIGGER archive_unindexed AFTER DELETE ON archive BEGIN
    INSERT INTO archive_text (archive_text, rowid, title, body)
    VALUES ('delete', old.id, old.title, old.body);
END;

CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;

CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;

CREATE TRIGGER events_no_delete BEFORE DELETE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER events_no_update BEFORE UPDATE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER main_states_no_delete BEFORE DELETE ON main_states
BEGIN
    SELECT RAISE(ABORT, 'main_states is append-only');
END;

CREATE TRIGGER main_states_no_update BEFORE UPDATE ON main_states
BEGIN
    SELECT RAISE(ABORT, 'main_states is append-only');
END;

CREATE TRIGGER milestone_events_no_delete BEFORE DELETE ON milestone_events
BEGIN
    SELECT RAISE(ABORT, 'milestone events are append-only');
END;

CREATE TRIGGER milestone_events_no_update BEFORE UPDATE ON milestone_events
BEGIN
    SELECT RAISE(ABORT, 'milestone events are append-only');
END;

CREATE TRIGGER milestone_named_on_insert AFTER INSERT ON tickets
WHEN NEW.milestone IS NOT NULL
BEGIN
    INSERT OR IGNORE INTO milestones (repo, name, rank)
    VALUES (NEW.repo, NEW.milestone,
            (SELECT COUNT(*) + 1 FROM milestones WHERE repo = NEW.repo));
END;

CREATE TRIGGER milestone_named_on_update AFTER UPDATE OF milestone, repo ON tickets
WHEN NEW.milestone IS NOT NULL
BEGIN
    INSERT OR IGNORE INTO milestones (repo, name, rank)
    VALUES (NEW.repo, NEW.milestone,
            (SELECT COUNT(*) + 1 FROM milestones WHERE repo = NEW.repo));
END;

CREATE TRIGGER review_receipts_no_update BEFORE UPDATE ON review_receipts
BEGIN
    SELECT RAISE(ABORT, 'a receipt is never changed');
END;

CREATE TRIGGER review_trust_no_delete BEFORE DELETE ON review_trust
BEGIN
    SELECT RAISE(ABORT, 'review trust is never turned off');
END;

CREATE TRIGGER review_trust_no_update BEFORE UPDATE ON review_trust
BEGIN
    SELECT RAISE(ABORT, 'review trust is never changed');
END;

CREATE TRIGGER search_commitment_added AFTER INSERT ON commitments BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 5, new.text, 'commitment', 'C-' || new.id, new.role, new.ticket, new.created_at);
END;

CREATE TRIGGER search_commitment_changed AFTER UPDATE OF text ON commitments BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 5;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 5, new.text, 'commitment', 'C-' || new.id, new.role, new.ticket, new.created_at);
END;

CREATE TRIGGER search_commitment_gone AFTER DELETE ON commitments BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 5;
END;

CREATE TRIGGER search_decision_added AFTER INSERT ON decisions BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (
        new.id * 8 + 2, new.text, 'decision',
        CASE WHEN new.ticket_id IS NULL THEN 'D-P' || new.topic || '-' || new.n
             ELSE 'D-' || new.ticket_id || '-' || new.n END,
        coalesce(new.decided_by, new.recorded_by), new.ticket_id, new.at
    );
END;

CREATE TRIGGER search_decision_changed AFTER UPDATE OF text, decided_by, recorded_by ON decisions BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 2;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (
        new.id * 8 + 2, new.text, 'decision',
        CASE WHEN new.ticket_id IS NULL THEN 'D-P' || new.topic || '-' || new.n
             ELSE 'D-' || new.ticket_id || '-' || new.n END,
        coalesce(new.decided_by, new.recorded_by), new.ticket_id, new.at
    );
END;

CREATE TRIGGER search_decision_gone AFTER DELETE ON decisions BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 2;
END;

CREATE TRIGGER search_journal_added AFTER INSERT ON journal BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 3, new.text, 'journal', 'J-' || new.id, new.role, new.ticket, new.at);
END;

CREATE TRIGGER search_journal_gone AFTER DELETE ON journal BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 3;
END;

CREATE TRIGGER search_lesson_added AFTER INSERT ON lessons BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 4, new.text, 'lesson', 'L-' || new.id, new.role, NULL, new.created_at);
END;

CREATE TRIGGER search_lesson_changed AFTER UPDATE OF text ON lessons BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 4;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 4, new.text, 'lesson', 'L-' || new.id, new.role, NULL, new.created_at);
END;

CREATE TRIGGER search_lesson_gone AFTER DELETE ON lessons BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 4;
END;

CREATE TRIGGER search_post_added AFTER INSERT ON posts BEGIN
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 1, new.body, 'post', 'P-' || new.id, new.sender, new.ticket, new.at);
END;

CREATE TRIGGER search_post_changed AFTER UPDATE OF body, sender, ticket ON posts BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 1;
    INSERT INTO search_text (rowid, text, kind, name, role, ticket, at)
    VALUES (new.id * 8 + 1, new.body, 'post', 'P-' || new.id, new.sender, new.ticket, new.at);
END;

CREATE TRIGGER search_post_gone AFTER DELETE ON posts BEGIN
    DELETE FROM search_text WHERE rowid = old.id * 8 + 1;
END;

CREATE TRIGGER setting_events_no_delete BEFORE DELETE ON setting_events
BEGIN
    SELECT RAISE(ABORT, 'setting_events is append-only');
END;

CREATE TRIGGER setting_events_no_update BEFORE UPDATE ON setting_events
BEGIN
    SELECT RAISE(ABORT, 'setting_events is append-only');
END;

CREATE TRIGGER writes_commitment AFTER INSERT ON commitments BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('commitment', NEW.id, 'new', NEW.activation, NEW.created_at);
END;

CREATE TRIGGER writes_commitment_closed AFTER UPDATE OF state ON commitments
WHEN NEW.state IN ('done', 'dropped') AND OLD.state NOT IN ('done', 'dropped') BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('commitment', NEW.id, NEW.state, NEW.closed_activation,
            COALESCE(NEW.closed_at, 0));
END;

CREATE TRIGGER writes_decision AFTER INSERT ON decisions BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('decision', NEW.id, 'new', NEW.activation, NEW.at);
END;

CREATE TRIGGER writes_journal AFTER INSERT ON journal BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('journal', NEW.id, 'new', NEW.activation, NEW.at);
END;

CREATE TRIGGER writes_lesson AFTER INSERT ON lessons BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('lesson', NEW.id, 'new', NEW.activation, NEW.created_at);
END;

CREATE TRIGGER writes_lesson_retired AFTER UPDATE OF retired_at ON lessons
WHEN OLD.retired_at IS NULL AND NEW.retired_at IS NOT NULL BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('lesson', NEW.id, 'retired', NEW.retired_activation, NEW.retired_at);
END;

CREATE TRIGGER writes_post AFTER INSERT ON posts BEGIN
    INSERT INTO writes (kind, ref, op, activation, at)
    VALUES ('post', NEW.id, 'new', NEW.activation, NEW.at);
END;

