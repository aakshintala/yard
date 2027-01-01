CREATE INDEX activations_active ON activations (id) WHERE state IN ('queued', 'running');

CREATE INDEX activations_log_ended ON activations(ended_at) WHERE ended_at IS NOT NULL;

CREATE INDEX activations_owner_thread ON activations (owner_thread, role)
    WHERE owner_thread IS NOT NULL;

CREATE INDEX activations_role_ended ON activations(role, ended_at) WHERE state = 'ended';

CREATE INDEX activations_role_queued ON activations(role, queued_at) WHERE state = 'queued';

CREATE INDEX activations_role_state ON activations(role, state);

CREATE INDEX activations_running ON activations (id) WHERE state = 'running';

CREATE INDEX activations_session ON activations(session_id, id);

CREATE INDEX activations_subject ON activations(role, subject_kind, subject_id);

CREATE INDEX activations_subject_lookup ON activations (subject_kind, subject_id);

CREATE INDEX activations_ticket ON activations(ticket);

CREATE INDEX activations_wait_ticket ON activations(wait_ticket) WHERE wait_ticket IS NOT NULL;

CREATE INDEX alert_copies_key ON alert_copies (key);

CREATE INDEX alert_delivery_pending ON alert_delivery(role) WHERE answered_by IS NULL;

CREATE INDEX alert_work_by_alert ON alert_work (alert, work);

CREATE INDEX app_reports_post ON app_reports (post);

CREATE INDEX app_waiting_notifications_expiry ON app_waiting_notifications(created_at);

CREATE INDEX app_waiting_notifications_page ON app_waiting_notifications(device_id, id);

CREATE INDEX archive_issue ON archive (repo, issue);

CREATE INDEX between_keys_last ON between_keys (member, place, last_id DESC);

CREATE INDEX between_keys_root ON between_keys (root);

CREATE INDEX build_caps_host ON build_caps (host, id);

CREATE INDEX builds_check_ticket ON builds (ticket) WHERE kind = 'check';

CREATE INDEX builds_freed_taken ON builds (freed_ms, taken_ms);

CREATE INDEX builds_key ON builds (key);

CREATE INDEX builds_taken ON builds (taken_ms);

CREATE INDEX cache_warmups_pair ON cache_warmups (role, model, sent_at);

CREATE INDEX check_receipts_job ON check_receipts (job);

CREATE INDEX check_receipts_key ON check_receipts (repo, tree, command_hash, host);

CREATE INDEX check_sweep_repos_host ON check_sweep_repos (host);

CREATE INDEX check_worktrees_left_made ON check_worktrees_left (host) WHERE made = 1;

CREATE INDEX closed_order_repo ON closed_order (repo, at, ticket);

CREATE INDEX closed_order_time ON closed_order (at, ticket);

CREATE INDEX commitments_role ON commitments (role, state);

CREATE INDEX commitments_ticket ON commitments (ticket, state);

CREATE INDEX compactions_session ON compactions (session_id, at);

CREATE INDEX condition_spans_open ON condition_spans (condition) WHERE closed_at IS NULL;

CREATE INDEX console_general_last_at ON console_general_last (last_at DESC);

CREATE INDEX cpu_readings_host_at ON cpu_readings (host, at);

CREATE INDEX decision_events_decision ON decision_events (decision);

CREATE UNIQUE INDEX decision_events_one_use
    ON decision_events (decision, actor) WHERE name = 'decision.used';

CREATE INDEX decisions_any_topic ON decisions (topic, n);

CREATE INDEX decisions_old_records ON decisions (id)
    WHERE kind = 'owner_session' AND life IS NULL;

CREATE INDEX decisions_subject_number ON decisions (ticket_id, topic, n);

CREATE UNIQUE INDEX decisions_ticket_n ON decisions (ticket_id, n) WHERE ticket_id IS NOT NULL;

CREATE UNIQUE INDEX decisions_ticket_ref ON decisions (ticket_id, ref)
    WHERE ref IS NOT NULL;

CREATE UNIQUE INDEX decisions_topic_n ON decisions (topic, n) WHERE ticket_id IS NULL;

CREATE UNIQUE INDEX deploys_running ON deploys (ended_at IS NULL) WHERE ended_at IS NULL;

CREATE INDEX deps_blocked_by ON deps (blocked_by);

CREATE UNIQUE INDEX dispatch_stops_open ON dispatch_stops (host, node, model)
    WHERE resumed_at IS NULL;

CREATE INDEX entry_rows_entry ON entry_rows (scope, name, id);

CREATE UNIQUE INDEX entry_rows_version ON entry_rows (scope, name, version)
    WHERE version IS NOT NULL;

CREATE INDEX events_activity_name_at ON events (substr(name, 1), at);

CREATE INDEX events_at ON events (at);

CREATE INDEX events_check_machine ON events (seq)
WHERE name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage');

CREATE INDEX events_check_worktrees ON events (ticket_id)
    WHERE name = 'host_check.worktree_made';

CREATE INDEX events_close ON events (at, ticket_id)
    WHERE name IN ('after_merge.done', 'close.requested');

CREATE INDEX events_failures ON events (name, at)
    WHERE name IN ('flake.seen', 'wait_ci.failed', 'ci.tests_failed', 'ci.failure_grouped');

CREATE INDEX events_host_lost ON events (ticket_id, seq) WHERE name = 'parked' AND json_extract(payload, '$.reason') = 'host_lost';

CREATE INDEX events_key_after_job ON events (ticket_id, json_extract(payload, '$.after_job'), name) WHERE json_extract(payload, '$.after_job') IS NOT NULL;

CREATE INDEX events_key_commit ON events (ticket_id, json_extract(payload, '$.commit'), name) WHERE json_extract(payload, '$.commit') IS NOT NULL;

CREATE INDEX events_key_head ON events (ticket_id, json_extract(payload, '$.head'), name) WHERE json_extract(payload, '$.head') IS NOT NULL;

CREATE INDEX events_key_job ON events (ticket_id, json_extract(payload, '$.job'), name) WHERE json_extract(payload, '$.job') IS NOT NULL;

CREATE INDEX events_key_review ON events (ticket_id, json_extract(payload, '$.review'), name) WHERE json_extract(payload, '$.review') IS NOT NULL;

CREATE INDEX events_merged ON events (at, ticket_id) WHERE name = 'merge.done';

CREATE INDEX events_moved_from ON events (json_extract(payload, '$.from'), ticket_id) WHERE name = 'placement.moved';

CREATE INDEX events_name_at ON events (name, at);

CREATE INDEX events_park_moved ON events (at, ticket_id) WHERE name = 'park.moved';

CREATE INDEX events_parked ON events (at, ticket_id) WHERE name = 'parked';

CREATE INDEX events_placement_faults ON events (seq)
WHERE (name = 'parked' AND json_extract(payload, '$.reason') IN ('environment', 'pass_failed'))
   OR (name = 'job.ended' AND json_extract(payload, '$.outcome') IN ('done', 'approved', 'findings'))
   OR (name = 'unparked' AND COALESCE(json_extract(payload, '$.by'), '') NOT IN ('', 'yardd'));

CREATE INDEX events_placement_latest ON events (ticket_id, seq) WHERE name IN ('placed', 'placement.moved');

CREATE INDEX events_questions_done ON events (at, ticket_id) WHERE name = 'questions.done';

CREATE INDEX events_ticket ON events (ticket_id, seq);

CREATE INDEX events_ticket_at ON events (ticket_id, at) WHERE seq > 0;

CREATE INDEX events_ticket_name ON events (ticket_id, name);

CREATE INDEX events_unparked ON events (at) WHERE name = 'unparked';

CREATE INDEX events_worktrees ON events (ticket_id, name)
    WHERE name IN ('placed', 'claim.done', 'worktree.rerooted', 'after_merge.worktree_removed');

CREATE INDEX files_hash ON files (hash);

CREATE INDEX files_post ON files (post);

CREATE INDEX findings_review ON findings (review_id);

CREATE INDEX github_calls_at ON github_calls(at);

CREATE INDEX github_calls_complete ON github_calls(app, id) WHERE rate_resource = 'core'
    AND installation_token = 1 AND remaining IS NOT NULL AND rate_limit IS NOT NULL
    AND rate_reset IS NOT NULL;

CREATE INDEX github_calls_core_reset ON github_calls(app, rate_resource, installation_token, rate_reset);

CREATE INDEX handoffs_ticket ON handoffs (ticket);

CREATE INDEX issue_marks_repo ON issue_marks (repo, ticket);

CREATE INDEX jobs_called_helpers ON jobs (ended_at)
    WHERE kind = 'helper' AND parent IS NULL AND caller IS NOT NULL AND ended_at IS NOT NULL;

CREATE INDEX jobs_costless_model ON jobs (kind, run_id)
    WHERE kind != 'check' AND cost_usd IS NULL;

CREATE INDEX jobs_edit_open ON jobs (id)
    WHERE edit IS NOT NULL AND edit_result IS NULL;

CREATE INDEX jobs_ended_at ON jobs (ended_at) WHERE ended_at IS NOT NULL;

CREATE INDEX jobs_figured ON jobs (ended_at)
    WHERE ended_at IS NOT NULL
      AND (cost_usd IS NOT NULL OR (kind != 'check' AND reason IS NOT 'not started'));

CREATE INDEX jobs_live ON jobs (kind, id) WHERE state IS NULL;

CREATE INDEX jobs_model_run ON jobs (run_id) WHERE kind != 'check';

CREATE INDEX jobs_parent ON jobs (parent) WHERE parent IS NOT NULL;

CREATE INDEX jobs_run ON jobs (run_id);

CREATE INDEX jobs_running ON jobs (id)
    WHERE state IS NULL AND handle IS NOT NULL;

CREATE INDEX jobs_unremoved_edits ON jobs (id)
    WHERE edit IS NOT NULL AND edit_result IS NOT NULL
      AND CASE WHEN json_valid(edit_result)
               THEN json_extract(edit_result, '$.unremoved') = 1 ELSE 1 END;

CREATE INDEX jobs_unremoved_slots ON jobs (id)
    WHERE slot_repo IS NOT NULL AND slot_host IS NOT NULL
      AND state IS NOT NULL AND slot_removed_at IS NULL;

CREATE INDEX journal_activation ON journal (activation);

CREATE INDEX journal_role ON journal (role, id);

CREATE INDEX journal_session ON journal (role, session_id, id);

CREATE INDEX lesson_changes_waiting ON lesson_changes (state, standup);

CREATE INDEX lessons_role ON lessons (role, retired_at);

CREATE INDEX lookups_role ON lookups (role, at);

CREATE UNIQUE INDEX machine_ops_one_open ON machine_ops(machine) WHERE answer IS NULL;

CREATE UNIQUE INDEX machine_runs_one_open ON machine_runs(machine) WHERE ended_at IS NULL;

CREATE INDEX main_states_at ON main_states (at);

CREATE INDEX main_states_repo ON main_states (repo, seq);

CREATE INDEX misses_ticket ON misses (ticket);

CREATE INDEX owner_ticket_changes_at ON events(at)
    WHERE name IN ('ticket.owner_change', 'ticket.priority', 'ticket.merge_hold', 'close.requested')
      AND json_extract(payload, '$.by') = 'owner';

CREATE INDEX owner_ticket_edits_at ON events(at)
    WHERE name = 'ticket.edited' AND json_extract(payload, '$.by') = 'owner';

CREATE INDEX post_events_post ON post_events(post, seq);

CREATE INDEX post_names_post ON post_names (post);

CREATE INDEX post_names_root ON post_names (root);

CREATE INDEX posts_activation ON posts (activation) WHERE activation IS NOT NULL;

CREATE INDEX posts_at ON posts (at);

CREATE INDEX posts_backfilled ON posts (id)
    WHERE kind = 'park' AND body LIKE '%parked before parks had takers';

CREATE INDEX posts_kind ON posts (kind, id);

CREATE INDEX posts_lane_notes ON posts (ticket, id)
    WHERE addressee = 'lane';

CREATE INDEX posts_parks ON posts (ticket) WHERE kind = 'park' AND ticket IS NOT NULL;

CREATE INDEX posts_reopened ON posts (topic, id)
    WHERE kind = 'event' AND sender = 'yardd' AND detail = 'thread reopened';

CREATE INDEX posts_replaces ON posts (replaces) WHERE replaces IS NOT NULL;

CREATE INDEX posts_reply_to ON posts (reply_to);

CREATE INDEX posts_repo_decisions ON posts (repo) WHERE reach = 'repo';

CREATE INDEX posts_role_sender ON posts (sender || '')
WHERE NOT (substr(sender, 1, 7) = 'lane-t-'
    AND substr(sender, 8) <> '' AND substr(sender, 8) NOT GLOB '*[^0-9]*'
    AND length(ltrim(substr(sender, 8), '0')) BETWEEN 1 AND 19
    AND (length(ltrim(substr(sender, 8), '0')) < 19
         OR ltrim(substr(sender, 8), '0') <= '9223372036854775807'));

CREATE INDEX posts_sender ON posts (sender || '');

CREATE INDEX posts_ticket_decisions ON posts (ticket, id) WHERE kind = 'decision';

CREATE INDEX posts_topic ON posts (topic);

CREATE INDEX posts_topic_at ON posts (topic, at)
    WHERE kind NOT IN ('event', 'closed') AND id > 0;

CREATE INDEX posts_topic_visible ON posts (topic, id) WHERE kind <> 'closed';

CREATE INDEX posts_verdicts ON posts (topic) WHERE verdict IS NOT NULL;

CREATE INDEX posts_work ON posts (work);

CREATE INDEX reads_marked ON reads (topic) WHERE marked IS NOT NULL;

CREATE INDEX recent_keys_last ON recent_keys (last_id DESC);

CREATE INDEX refusals_activation ON refusals (activation);

CREATE INDEX reminder_batch_members_commitment ON reminder_batch_members (commitment);

CREATE UNIQUE INDEX rented_machines_live_host ON rented_machines(host) WHERE gone = 0;

CREATE INDEX reports_repo ON reports (repo, at);

CREATE INDEX review_posts_head ON review_posts (ticket_id, head);

CREATE INDEX reviews_ticket ON reviews (ticket_id);

CREATE INDEX role_alerts_key ON role_alerts (key);

CREATE INDEX role_alerts_post ON role_alerts (post);

CREATE INDEX role_batch_members_item ON role_batch_members (kind, item);

CREATE INDEX role_lost_jobs_open ON role_lost_jobs (key) WHERE reconciled_at IS NULL;

CREATE UNIQUE INDEX role_moves_pending ON role_moves (role, subject)
    WHERE state = 'pending';

CREATE INDEX runs_ticket ON runs (ticket_id);

CREATE INDEX sends_activation ON sends (activation, item) WHERE activation IS NOT NULL;

CREATE INDEX sends_item ON sends (item, state);

CREATE INDEX sends_pending ON sends (state) WHERE state = 'pending';

CREATE INDEX session_runs_ticket ON session_runs (ticket);

CREATE UNIQUE INDEX sessions_lane ON sessions(key) WHERE kind = 'lane';

CREATE UNIQUE INDEX shelf_items_shelf_ref
    ON shelf_items (coalesce(work, ''), coalesce(direct, ''), ref);

CREATE INDEX shelf_items_topic ON shelf_items (topic);

CREATE INDEX standups_topic ON standups (topic);

CREATE INDEX status_notes_repo ON status_notes (repo, at);

CREATE INDEX status_preps_open ON status_preps (repo) WHERE note IS NULL;

CREATE INDEX subscriptions_name ON subscriptions (name);

CREATE UNIQUE INDEX summary_jobs_one_live ON summary_jobs (topic)
    WHERE state IN ('queued', 'running');

CREATE INDEX summary_jobs_started ON summary_jobs (started_at);

CREATE INDEX summary_jobs_topic ON summary_jobs (topic, id);

CREATE INDEX ticket_actions_activation ON ticket_actions (activation, seq);

CREATE INDEX ticket_blocks_ended ON ticket_blocks (ended_at);

CREATE UNIQUE INDEX ticket_blocks_open ON ticket_blocks (ticket, blocked_by) WHERE ended_at IS NULL;

CREATE INDEX ticket_counted_members_key
    ON ticket_counted_members (ticket, collection, key);

CREATE INDEX ticket_state_members_key
    ON ticket_state_members (ticket, collection, key);

CREATE INDEX ticket_state_rebuild ON ticket_state (ticket) WHERE rebuild = 1;

CREATE INDEX ticket_waits_ended ON ticket_waits (ended_at);

CREATE UNIQUE INDEX ticket_waits_open ON ticket_waits (ticket) WHERE ended_at IS NULL;

CREATE INDEX tickets_activation ON tickets (activation);

CREATE INDEX tickets_by_state ON tickets (state, id);

CREATE INDEX tickets_filed ON tickets (created_at, repo);

CREATE UNIQUE INDEX tickets_github_issue
    ON tickets (repo, github_issue)
    WHERE github_issue IS NOT NULL;

CREATE INDEX tickets_open_id ON tickets (id) WHERE state <> 'closed';

CREATE INDEX tokens_identity ON tokens (identity);

CREATE INDEX topic_keys_closed ON topic_page_keys (member, place, mine, closed_id DESC) WHERE closed_id IS NOT NULL;

CREATE INDEX topic_keys_last ON topic_page_keys (member, place, mine, last_id DESC);

CREATE INDEX topic_keys_root ON topic_page_keys (root);

CREATE INDEX topic_keys_started ON topic_page_keys (member, place, mine, root DESC);

CREATE INDEX topic_last_direct ON topic_last (direct_role, last_at) WHERE direct_role IS NOT NULL;

CREATE INDEX topic_last_general ON topic_last (last_at)
    WHERE work IS NULL AND owner_sub = 1 AND direct_role IS NULL;

CREATE INDEX topic_last_work ON topic_last (work, last_at) WHERE work IS NOT NULL;

CREATE INDEX topic_page_behind ON topic_last (root) WHERE owner_sub = 1 AND last_id > read_id;

CREATE INDEX topic_page_direct ON topic_last (direct_role, root DESC);

CREATE INDEX topic_page_work_open ON topic_last (work, root) WHERE closed_id IS NULL;

CREATE INDEX topic_roots_ticket ON posts (ticket, id) WHERE topic IS NULL;

CREATE INDEX writes_activation ON writes (activation, seq);

CREATE INDEX writes_ref ON writes (kind, ref);

CREATE INDEX yardd_samples_at ON yardd_samples (at);

CREATE TABLE activation_cap_alerts (
    role TEXT NOT NULL,
    day  TEXT NOT NULL,
    PRIMARY KEY (role, day)
) STRICT;

CREATE TABLE activation_host (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    host TEXT NOT NULL,
    failures INTEGER NOT NULL DEFAULT 0,
    held INTEGER NOT NULL DEFAULT 0 CHECK (held IN (0, 1))
);

CREATE TABLE activation_hosts (
    host TEXT PRIMARY KEY,
    failures INTEGER NOT NULL DEFAULT 0,
    held INTEGER NOT NULL DEFAULT 0 CHECK (held IN (0, 1))
, held_since INTEGER, last_error TEXT);

CREATE TABLE activation_placements (
    activation INTEGER PRIMARY KEY REFERENCES activations(id) ON DELETE CASCADE,
    host TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0)
) STRICT;

CREATE TABLE activation_role_restarts (
    activation INTEGER PRIMARY KEY REFERENCES activations(id)
);

CREATE TABLE activation_skills (
    activation INTEGER NOT NULL REFERENCES activations(id),
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    PRIMARY KEY (activation, name, version)
) STRICT;

CREATE TABLE activations (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    subject_kind TEXT NOT NULL CHECK (subject_kind IN ('topic', 'post', 'park', 'due', 'improve', 'status', 'alerts', 'status_prep')),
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
    call1_input INTEGER,
    call1_cache_write INTEGER,
    call1_cache_read INTEGER,
    for_kept INTEGER NOT NULL DEFAULT 0 CHECK (for_kept IN (0, 1)),
    prompt_cache TEXT CHECK (prompt_cache IS NULL OR prompt_cache IN ('5m', '1h')),
    owner_caused INTEGER NOT NULL DEFAULT 0 CHECK (owner_caused IN (0, 1)),
    owner_again INTEGER NOT NULL DEFAULT 0 CHECK (owner_again IN (0, 1)), wake_model INTEGER NOT NULL DEFAULT 0 CHECK (wake_model IN (0, 1)), hand_up TEXT, to_normal INTEGER NOT NULL DEFAULT 0 CHECK (to_normal IN (0, 1)), handed_from INTEGER REFERENCES activations(id), wake_reason TEXT, owner_thread INTEGER, owner_normal TEXT, picks TEXT, repick INTEGER NOT NULL DEFAULT 0 CHECK (repick IN (0, 1)), post_after_settled INTEGER NOT NULL DEFAULT 0
    CHECK (post_after_settled IN (0, 1)), post_after_settled_owner INTEGER NOT NULL DEFAULT 0
    CHECK (post_after_settled_owner IN (0, 1)), held TEXT, skills TEXT, held_since INTEGER, held_cause TEXT, held_check_version TEXT,
    CHECK ((state = 'ended') = (end_reason IS NOT NULL))
) STRICT;

CREATE TABLE alert_batch_members (
    batch INTEGER NOT NULL REFERENCES alert_batches(id),
    post INTEGER NOT NULL REFERENCES alert_delivery(post),
    PRIMARY KEY (batch, post)
) STRICT;

CREATE TABLE alert_batches (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    sweep_at INTEGER NOT NULL CHECK (sweep_at % 600000 = 0),
    ended_at INTEGER,
    UNIQUE (role, sweep_at)
) STRICT;

CREATE TABLE alert_copies (
    key  TEXT    NOT NULL,
    post INTEGER NOT NULL
) STRICT;

CREATE TABLE alert_delivery (
    post INTEGER PRIMARY KEY REFERENCES posts(id),
    role TEXT NOT NULL,
    answered_by INTEGER REFERENCES posts(id)
, batched INTEGER NOT NULL DEFAULT 1 CHECK (batched IN (0, 1))) STRICT;

CREATE TABLE alert_records (
    post INTEGER NOT NULL REFERENCES posts(id),
    kind TEXT NOT NULL CHECK (kind IN ('park', 'job', 'finding')),
    record INTEGER NOT NULL,
    PRIMARY KEY (post, kind, record)
);

CREATE TABLE alert_work (
    id INTEGER PRIMARY KEY,
    alert INTEGER NOT NULL REFERENCES role_alerts(id),
    -- The ticket or thread; each counts once.
    work TEXT NOT NULL,
    -- The line written in the alert's thread, for a later owner's card.
    line TEXT,
    at INTEGER NOT NULL
);

CREATE TABLE app_approvals (
    code_hash     TEXT    PRIMARY KEY,
    challenge     TEXT    NOT NULL,
    -- `owner_credentials.id` of the passkey that approved.
    credential_id INTEGER NOT NULL,
    name          TEXT    NOT NULL,
    expires_at    INTEGER NOT NULL
) STRICT;

CREATE TABLE app_notification_devices (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL DEFAULT 'app' CHECK (kind = 'app'),
    token TEXT NOT NULL UNIQUE CHECK (length(token) = 64 AND token NOT GLOB '*[^0-9a-f]*'),
    label TEXT NOT NULL
) STRICT;

CREATE TABLE app_reports (
    id TEXT PRIMARY KEY,
    post INTEGER NOT NULL
);

CREATE TABLE app_requests (
    challenge  TEXT    PRIMARY KEY,
    name       TEXT    NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;

CREATE TABLE app_speed_days (
    day TEXT NOT NULL,
    device TEXT NOT NULL,
    app_version TEXT NOT NULL,
    system_version TEXT NOT NULL,
    PRIMARY KEY (day, device)
) STRICT;

CREATE TABLE app_waiting_notifications (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id INTEGER NOT NULL REFERENCES app_notification_devices(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    subtitle TEXT,
    body TEXT NOT NULL,
    thread INTEGER,
    record TEXT,
    created_at INTEGER NOT NULL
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

CREATE TABLE backup_events (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    name    TEXT    NOT NULL CHECK (name IN ('backup_pushed')),
    payload TEXT    NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;

CREATE TABLE between_keys (
 member TEXT NOT NULL, place TEXT NOT NULL, root INTEGER NOT NULL, last_id INTEGER NOT NULL,
 PRIMARY KEY (member, place, root)
) WITHOUT ROWID;

CREATE VIRTUAL TABLE board_text USING fts5 (
    title,
    text,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE 'board_text_config'(k PRIMARY KEY, v) WITHOUT ROWID;

CREATE TABLE 'board_text_content'(id INTEGER PRIMARY KEY, c0, c1);

CREATE TABLE 'board_text_data'(id INTEGER PRIMARY KEY, block BLOB);

CREATE TABLE 'board_text_docsize'(id INTEGER PRIMARY KEY, sz BLOB);

CREATE TABLE 'board_text_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;

CREATE TABLE build_caps (
    id INTEGER PRIMARY KEY,
    host TEXT NOT NULL,
    cap INTEGER NOT NULL,
    at_ms INTEGER NOT NULL
);

CREATE TABLE builds (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL,
    host TEXT NOT NULL,
    repo TEXT NOT NULL,
    ticket INTEGER,
    kind TEXT NOT NULL CHECK (kind IN ('check', 'job')),
    slot INTEGER NOT NULL,
    waited_ms INTEGER,
    taken_ms INTEGER NOT NULL,
    claimed_ms INTEGER,
    freed_ms INTEGER,
    run_ms INTEGER,
    base_ms INTEGER,
    peak_mem_mb INTEGER,
    rerun_peak_mem_mb INTEGER,
    base_peak_mem_mb INTEGER
, test_peak_mem_mb INTEGER, test_disk_mb INTEGER);

CREATE TABLE cache_warmups (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    model TEXT NOT NULL,
    handle TEXT,
    sent_at INTEGER NOT NULL,
    ended_at INTEGER,
    failed INTEGER NOT NULL DEFAULT 0 CHECK (failed IN (0, 1)),
    cost_usd REAL,
    cache_read INTEGER,
    cache_write INTEGER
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

CREATE TABLE check_sightings (
    ticket INTEGER PRIMARY KEY,
    running_at INTEGER NOT NULL,
    still_running INTEGER NOT NULL CHECK (still_running IN (0, 1))
) STRICT;

CREATE TABLE check_sweep_repos (
    repo TEXT NOT NULL,
    host TEXT NOT NULL,
    PRIMARY KEY (repo, host)
) STRICT, WITHOUT ROWID;

CREATE TABLE check_worktrees_left (
    host   TEXT    NOT NULL,
    made   INTEGER NOT NULL CHECK (made IN (0, 1)),
    ticket INTEGER NOT NULL REFERENCES tickets (id),
    PRIMARY KEY (host, made, ticket)
) STRICT, WITHOUT ROWID;

CREATE TABLE ci_ends (
    ticket_id INTEGER NOT NULL,
    commit_sha TEXT NOT NULL,
    draft INTEGER NOT NULL,
    outcome TEXT NOT NULL,
    PRIMARY KEY (ticket_id, commit_sha, draft)
);

CREATE TABLE claims (
    ticket_id  INTEGER PRIMARY KEY REFERENCES tickets (id),
    holder     TEXT    NOT NULL,
    claimed_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
, gen INTEGER NOT NULL DEFAULT 0, seen_seq INTEGER NOT NULL DEFAULT 0) STRICT;

CREATE TABLE closed_order (
    ticket INTEGER PRIMARY KEY REFERENCES tickets (id),
    repo TEXT NOT NULL,
    at INTEGER NOT NULL
) STRICT;

CREATE TABLE commitment_listings (
    activation INTEGER NOT NULL REFERENCES activations (id),
    commitment INTEGER NOT NULL REFERENCES commitments (id),
    PRIMARY KEY (activation, commitment)
) STRICT;

CREATE TABLE commitments (
    id          INTEGER PRIMARY KEY,
    role        TEXT    NOT NULL,
    trigger     TEXT    NOT NULL,
    ticket      INTEGER REFERENCES tickets (id),
    fire_at     INTEGER,
    text        TEXT    NOT NULL CHECK (length(CAST(text AS BLOB)) <= 400),
    state       TEXT    NOT NULL CHECK (state IN ('open', 'fired', 'done', 'dropped', 'met')),
    created_at  INTEGER NOT NULL,
    created_by  TEXT    NOT NULL,
    activation  INTEGER,
    fired_at    INTEGER,
    fired_post  INTEGER REFERENCES posts (id),
    closed_at   INTEGER,
    closed_by   TEXT,
    closed_text TEXT,
    repeat      INTEGER NOT NULL DEFAULT 0 CHECK (repeat IN (0, 1)),
    fires       INTEGER NOT NULL DEFAULT 0 CHECK (fires >= 0),
    closed_activation INTEGER REFERENCES activations (id),
    subject_kind TEXT,
    subject_id   TEXT,
    held_until   INTEGER,
    even_if_closed INTEGER NOT NULL DEFAULT 0 CHECK (even_if_closed IN (0, 1)),
    listed_at    INTEGER
, on_time INTEGER NOT NULL DEFAULT 0 CHECK (on_time IN (0, 1)), waiting_since INTEGER, clean_runs INTEGER NOT NULL DEFAULT 0 CHECK (clean_runs >= 0), about_ticket INTEGER, no_event TEXT, normal_model INTEGER NOT NULL DEFAULT 0
    CHECK (normal_model IN (0, 1)), count_query TEXT, count_last INTEGER, count_read_at INTEGER, count_failures INTEGER, count_armed INTEGER) STRICT;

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

CREATE TABLE console_general_last (
    root INTEGER PRIMARY KEY REFERENCES posts (id),
    last_at INTEGER NOT NULL
) STRICT;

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

CREATE TABLE cpu_readings (
    host TEXT NOT NULL,
    at INTEGER NOT NULL,
    pressure INTEGER NOT NULL CHECK (pressure >= 0)
);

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
    CHECK (json_valid(for_roles)), needs_confirm INTEGER NOT NULL DEFAULT 0, post INTEGER REFERENCES posts(id), recorder_only INTEGER NOT NULL DEFAULT 0 CHECK (recorder_only IN (0, 1)), on_confirm TEXT,
    CHECK (ticket_id IS NOT NULL OR topic IS NOT NULL),
    CHECK ((kind = 'owner_session') = (recorded_by IS NOT NULL AND said_at IS NOT NULL))
) STRICT;

CREATE TABLE deploy_hosts_told (
    request TEXT NOT NULL,
    host TEXT NOT NULL,
    outcome TEXT NOT NULL,
    told_at INTEGER NOT NULL,
    PRIMARY KEY (request, host, outcome)
) STRICT, WITHOUT ROWID;

CREATE TABLE deploys (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    commit_sha TEXT NOT NULL,
    step TEXT NOT NULL CHECK (step IN ('fetch', 'drain', 'yardd', 'workers', 'caps')),
    request INTEGER NOT NULL DEFAULT 0 CHECK (request >= 0),
    caps TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    confirmed_at INTEGER,
    ended_at INTEGER,
    outcome TEXT
, told_at INTEGER, without TEXT NOT NULL DEFAULT '[]', step_at INTEGER, drained_at INTEGER, ending TEXT CHECK (ending IN ('keep', 'undo')), rollback INTEGER NOT NULL DEFAULT 0, schema_before TEXT, own_repo TEXT, asleep TEXT NOT NULL DEFAULT '[]') STRICT;

CREATE TABLE deps (
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    blocked_by INTEGER NOT NULL REFERENCES tickets (id),
    PRIMARY KEY (ticket_id, blocked_by),
    CHECK (ticket_id <> blocked_by)
) STRICT, WITHOUT ROWID;

CREATE TABLE direct_splits (
    root INTEGER PRIMARY KEY REFERENCES posts(id),
    role TEXT NOT NULL
) STRICT;

CREATE TABLE dispatch_events (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    name    TEXT    NOT NULL CHECK (name IN ('dispatch.stopped', 'dispatch.resumed')),
    payload TEXT    NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;

CREATE TABLE dispatch_stops (
    id         INTEGER PRIMARY KEY,
    host       TEXT    NOT NULL,
    node       TEXT    NOT NULL,
    model      TEXT    NOT NULL,
    error      TEXT    NOT NULL,
    count      INTEGER NOT NULL,
    at         INTEGER NOT NULL,
    alert      INTEGER REFERENCES posts (id),
    resumed_by TEXT,
    resumed_at INTEGER
) STRICT;

CREATE TABLE dispatch_streaks (
    host  TEXT    NOT NULL,
    node  TEXT    NOT NULL,
    model TEXT    NOT NULL,
    key   TEXT    NOT NULL,
    error TEXT    NOT NULL,
    job   INTEGER NOT NULL,
    count INTEGER NOT NULL, jobs TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (host, node, model)
) STRICT;

CREATE TABLE entry_rows (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    scope   TEXT    NOT NULL,
    name    TEXT    NOT NULL,
    kind    TEXT    NOT NULL CHECK (kind IN ('set', 'end')),
    version INTEGER,
    text    TEXT,
    by      TEXT    NOT NULL,
    why     TEXT,
    at      INTEGER NOT NULL,
    CHECK ((kind = 'set') = (version IS NOT NULL)),
    CHECK ((kind = 'set') = (text IS NOT NULL)),
    CHECK (kind = 'set' OR why IS NOT NULL)
) STRICT;

CREATE TABLE events (
    seq       INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL REFERENCES tickets (id),
    name      TEXT    NOT NULL,
    payload   TEXT    NOT NULL CHECK (json_valid(payload)),
    at        INTEGER NOT NULL
) STRICT;

CREATE TABLE external_holds (
    ticket_id   INTEGER NOT NULL REFERENCES tickets (id),
    repo        TEXT    NOT NULL COLLATE NOCASE,
    number      INTEGER NOT NULL CHECK (number > 0),
    url         TEXT    NOT NULL,
    state       TEXT    NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
    checked_at  INTEGER NOT NULL,
    comment_at  INTEGER,
    comment_url TEXT,
    set_at      INTEGER NOT NULL, why TEXT,
    PRIMARY KEY (ticket_id, repo, number),
    CHECK ((comment_at IS NULL) = (comment_url IS NULL))
) STRICT, WITHOUT ROWID;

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
, unnamed INTEGER NOT NULL DEFAULT 0) STRICT;

CREATE TABLE findings (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    review_id INTEGER NOT NULL REFERENCES reviews (id),
    body      TEXT    NOT NULL,
    state     TEXT    NOT NULL,
    cause     TEXT    CHECK (cause IS NULL OR cause IN ('implementation', 'regression', 'branch', 'spec_gap', 'test_gap', 'environment', 'older', 'disputed')),
    blocks_main INTEGER NOT NULL DEFAULT 0 CHECK (blocks_main IN (0, 1)),
    follow_up INTEGER REFERENCES tickets (id),
    unasked   INTEGER NOT NULL DEFAULT 0 CHECK (unasked IN (0, 1)),
    severity  TEXT    CHECK (severity IS NULL OR severity IN ('blocks', 'note'))
) STRICT;

CREATE TABLE finds (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    by TEXT NOT NULL,
    session TEXT,
    ticket INTEGER,
    repo TEXT,
    question TEXT NOT NULL,
    answer TEXT NOT NULL,
    chars INTEGER NOT NULL,
    cost_micro_usd INTEGER,
    ms INTEGER NOT NULL,
    sources TEXT NOT NULL,
    activation INTEGER
) STRICT;

CREATE TABLE fire_waits (
    post INTEGER PRIMARY KEY REFERENCES posts(id),
    waiting_since INTEGER NOT NULL
) STRICT;

CREATE TABLE fyi_unstarted (
    post INTEGER NOT NULL REFERENCES posts (id),
    role TEXT    NOT NULL,
    PRIMARY KEY (role, post)
) STRICT;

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
, actor TEXT, outcome TEXT, rate_limit INTEGER, rate_reset INTEGER, rate_resource TEXT, installation_token INTEGER, caller TEXT, account TEXT) STRICT;

CREATE TABLE hand_verdicts (
    repo      TEXT    NOT NULL,
    pr        INTEGER NOT NULL,
    head      TEXT    NOT NULL,
    payload   TEXT    NOT NULL,
    posted_at INTEGER NOT NULL,
    PRIMARY KEY (repo, pr)
) STRICT;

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
    set_at    INTEGER NOT NULL, runs_asked_at INTEGER, why TEXT,
    PRIMARY KEY (ticket_id, kind, issue),
    CHECK ((kind = 'date') = (until IS NOT NULL)),
    CHECK ((kind = 'issue') = (issue > 0))
) STRICT, WITHOUT ROWID;

CREATE TABLE host_build_starts (
    host TEXT PRIMARY KEY,
    started_ms INTEGER NOT NULL
);

CREATE TABLE host_labels (
    ticket  INTEGER PRIMARY KEY,
    by_whom TEXT NOT NULL DEFAULT '{}',
    done    TEXT,
    why     TEXT
) STRICT;

CREATE TABLE host_serves_none_since (
    host  TEXT    PRIMARY KEY,
    since INTEGER NOT NULL
) STRICT;

CREATE TABLE host_workers (
    host    TEXT PRIMARY KEY,
    version TEXT NOT NULL,
    threads INTEGER,
    down_at INTEGER
);

CREATE TABLE issue_imports (
    repo        TEXT PRIMARY KEY,
    began       INTEGER NOT NULL,
    only_label  TEXT,
    had_tickets INTEGER NOT NULL
) STRICT;

CREATE TABLE issue_marks (
    id     INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket INTEGER NOT NULL UNIQUE REFERENCES tickets (id) ON DELETE CASCADE,
    repo   TEXT    NOT NULL
) STRICT;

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
    cost_source        TEXT,
    review_nonce       TEXT,
    review_head        TEXT,
    producer           TEXT,
    worktree_build_mb  INTEGER,
    host               TEXT,
    caller             TEXT,
    edit               TEXT,
    edit_result        TEXT,
    edit_claimed_at    INTEGER, slot_repo TEXT, slot_host TEXT, slot_removed_at INTEGER, keep INTEGER NOT NULL DEFAULT 0 CHECK (keep IN (0, 1)), sent_findings TEXT, verdict_closed INTEGER NOT NULL DEFAULT 0, skills TEXT,
    CHECK (run_id IS NOT NULL OR parent IS NOT NULL OR caller IS NOT NULL)
) STRICT;

CREATE TABLE journal (
    id          INTEGER PRIMARY KEY,
    role        TEXT    NOT NULL,
    activation  INTEGER REFERENCES activations (id),
    session_id  TEXT,
    ticket      INTEGER REFERENCES tickets (id),
    topic       INTEGER REFERENCES posts (id),
    text        TEXT    NOT NULL,
    at          INTEGER NOT NULL,
    closed_by   INTEGER REFERENCES journal (id)
) STRICT;

CREATE TABLE lane_reserves (
    host  TEXT    NOT NULL,
    repo  TEXT    NOT NULL,
    lanes INTEGER NOT NULL CHECK (lanes >= 0),
    PRIMARY KEY (host, repo)
) STRICT, WITHOUT ROWID;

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

CREATE TABLE live_pages (
    name       TEXT PRIMARY KEY,
    role       TEXT NOT NULL,
    page       TEXT NOT NULL,
    revision   INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE live_roots (
    root INTEGER PRIMARY KEY REFERENCES posts (id)
) STRICT;

CREATE TABLE lookups (
    id         INTEGER PRIMARY KEY,
    role       TEXT    NOT NULL,
    activation INTEGER REFERENCES activations (id),
    kind       TEXT    NOT NULL CHECK (kind IN ('search', 'query', 'session_show')),
    rows       INTEGER NOT NULL CHECK (rows >= 0),
    at         INTEGER NOT NULL
) STRICT;

CREATE TABLE machine_costs (
    machine INTEGER NOT NULL REFERENCES rented_machines(id),
    month TEXT NOT NULL,
    service_cost REAL,
    told INTEGER NOT NULL DEFAULT 0 CHECK (told IN (0, 1)),
    PRIMARY KEY (machine, month)
) STRICT;

CREATE TABLE machine_host_capacity (
    machine INTEGER PRIMARY KEY REFERENCES rented_machines(id),
    lanes INTEGER,
    repos TEXT NOT NULL,
    system TEXT
) STRICT;

CREATE TABLE machine_ops (
    id INTEGER PRIMARY KEY,
    machine INTEGER NOT NULL REFERENCES rented_machines(id),
    operation TEXT NOT NULL,
    operation_key TEXT NOT NULL,
    sent_at INTEGER NOT NULL,
    answer TEXT,
    answered_at INTEGER, start_charge REAL,
    CHECK ((answer IS NULL) = (answered_at IS NULL))
) STRICT;

CREATE TABLE machine_runs (
    id INTEGER PRIMARY KEY,
    machine INTEGER NOT NULL REFERENCES rented_machines(id),
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    hourly_price REAL NOT NULL,
    CHECK (ended_at IS NULL OR ended_at >= started_at)
) STRICT;

CREATE TABLE machine_sign_ins (
    host TEXT PRIMARY KEY,
    made TEXT NOT NULL
);

CREATE TABLE machine_watch (
    machine INTEGER PRIMARY KEY REFERENCES rented_machines(id),
    state TEXT NOT NULL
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
, until_trigger TEXT, until_seq INTEGER, until_post INTEGER, until_met_at INTEGER, until_never_at INTEGER) STRICT;

CREATE TABLE merge_locks (
    repo       TEXT    PRIMARY KEY,
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    holder     TEXT    NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;

CREATE TABLE merge_ready (
    repo  TEXT PRIMARY KEY,
    since INTEGER NOT NULL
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

CREATE TABLE moved_conversations (
    role TEXT PRIMARY KEY,
    topic INTEGER NOT NULL UNIQUE REFERENCES posts(id),
    at INTEGER NOT NULL
) STRICT;

CREATE TABLE open_park_roots (
    root INTEGER PRIMARY KEY REFERENCES posts (id)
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

CREATE TABLE park_reminders (
    park_notice INTEGER NOT NULL,
    interval_activation INTEGER NOT NULL,
    post INTEGER NOT NULL,
    PRIMARY KEY (park_notice, interval_activation)
);

CREATE TABLE park_untils (
    ticket_id  INTEGER PRIMARY KEY REFERENCES tickets (id),
    trigger    TEXT    NOT NULL,
    stopped_by TEXT    NOT NULL,
    set_seq    INTEGER NOT NULL,
    set_post   INTEGER NOT NULL,
    set_at     INTEGER NOT NULL,
    met_at     INTEGER,
    outcome    TEXT,
    ended_at   INTEGER
) STRICT;

CREATE TABLE park_untils_held (
    id      INTEGER PRIMARY KEY,
    trigger TEXT    NOT NULL,
    set_at  INTEGER NOT NULL,
    met_at  INTEGER
) STRICT;

CREATE TABLE pause (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    paused_by TEXT NOT NULL,
    reason TEXT,
    since INTEGER NOT NULL
);

CREATE TABLE pictures (
    name  TEXT    PRIMARY KEY,
    type  TEXT    NOT NULL,
    bytes BLOB    NOT NULL,
    size  INTEGER NOT NULL,
    hash  TEXT    NOT NULL,
    at    INTEGER NOT NULL
) STRICT;

CREATE TABLE placement_fault_cursor (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    seq INTEGER NOT NULL
);

CREATE TABLE placement_fault_holds (
    host TEXT PRIMARY KEY,
    detail TEXT NOT NULL
);

CREATE TABLE placement_fault_windows (
    host TEXT NOT NULL,
    fault TEXT NOT NULL,
    ticket INTEGER NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (host, fault, ticket)
);

CREATE TABLE post_events (
    seq INTEGER PRIMARY KEY,
    post INTEGER NOT NULL REFERENCES posts(id),
    name TEXT NOT NULL CHECK (name = 'post.edited'),
    payload TEXT NOT NULL CHECK (json_valid(payload)),
    at INTEGER NOT NULL
);

CREATE TABLE post_names (
    ticket INTEGER NOT NULL,
    root   INTEGER NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    post   INTEGER NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    PRIMARY KEY (ticket, root, post)
) STRICT, WITHOUT ROWID;

CREATE TABLE post_pages (
    post      INTEGER PRIMARY KEY REFERENCES posts (id),
    -- The filled page, JSON v1, at most 512 KiB.
    page      TEXT    NOT NULL,
    -- Its plain form, for a reader that draws no page.
    page_text TEXT    NOT NULL
) STRICT;

CREATE TABLE post_pickups (
    post INTEGER NOT NULL REFERENCES posts (id),
    role TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (post, role)
) WITHOUT ROWID;

CREATE TABLE post_recipients (
    post INTEGER NOT NULL REFERENCES posts (id),
    name TEXT    NOT NULL,
    PRIMARY KEY (post, name)
) STRICT, WITHOUT ROWID;

CREATE TABLE post_skills (
    post INTEGER NOT NULL REFERENCES posts(id),
    name TEXT NOT NULL,
    repo TEXT NOT NULL,
    version TEXT NOT NULL,
    blob TEXT NOT NULL,
    PRIMARY KEY (post, name)
) STRICT;

CREATE TABLE post_waits (
    role TEXT NOT NULL,
    post INTEGER NOT NULL REFERENCES posts(id),
    waiting_since INTEGER NOT NULL,
    PRIMARY KEY (role, post)
) STRICT;

CREATE TABLE "posts" (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    sender    TEXT    NOT NULL,
    addressee TEXT    NOT NULL,
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'answer', 'decision', 'alert', 'post', 'due', 'park', 'event', 'permission', 'closed')),
    ticket    INTEGER REFERENCES tickets (id),
    reply_to  INTEGER REFERENCES "posts" (id),
    body      TEXT    NOT NULL,
    topic     INTEGER REFERENCES "posts" (id),
    tags      TEXT    NOT NULL DEFAULT '[]',
    cc        TEXT    NOT NULL DEFAULT '[]',
    reach TEXT CHECK (reach IN ('ticket', 'repo')), repo TEXT, doc TEXT, doc_ticket INTEGER REFERENCES tickets (id), replaces INTEGER REFERENCES posts (id), work INTEGER REFERENCES works (id), key TEXT, quiet INTEGER NOT NULL DEFAULT 0 CHECK (quiet IN (0, 1)), activation INTEGER REFERENCES activations (id), title TEXT, detail TEXT, lane INTEGER NOT NULL DEFAULT 0 CHECK (lane IN (0, 1)), major INTEGER CHECK (major IN (0, 1)), verdict TEXT CHECK (verdict IN ('ratified', 'objection')), quote INTEGER, card TEXT, card_text TEXT, card_answer TEXT, promoted INTEGER NOT NULL DEFAULT 0 CHECK (promoted IN (0, 1)), revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 1), turn INTEGER NOT NULL DEFAULT 0, fyi TEXT NOT NULL DEFAULT '[]',
    CHECK (kind NOT IN ('answer', 'closed') OR reply_to IS NOT NULL),
    CHECK (kind NOT IN ('answer', 'closed', 'event') OR topic IS NOT NULL),
    CHECK (kind IN ('answer', 'closed', 'event', 'question', 'post') OR topic IS NULL)
) STRICT;

CREATE TABLE pr_written (
    ticket_id INTEGER PRIMARY KEY REFERENCES tickets (id),
    changed   TEXT NOT NULL,
    checked   TEXT NOT NULL
) STRICT;

CREATE TABLE push_delivery (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL
);

CREATE TABLE push_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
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
, kind TEXT NOT NULL DEFAULT 'web'
    CHECK (kind IN ('web', 'apns')), environment TEXT
    CHECK (environment IS NULL OR environment IN ('sandbox', 'production')), device_key TEXT, credential INTEGER REFERENCES owner_credentials (id));

CREATE TABLE quota_history (
    provider     TEXT    NOT NULL,
    quota_key    TEXT    NOT NULL,
    at           INTEGER NOT NULL,
    percent_left INTEGER NOT NULL,
    resets_at    INTEGER,
    PRIMARY KEY (provider, quota_key, at)
) STRICT;

CREATE TABLE "quota_readings" (
    provider  TEXT    NOT NULL,
    status    TEXT    NOT NULL
        CHECK (status IN ('healthy', 'warning', 'critical', 'depleted', 'unknown')),
    left_pct  INTEGER,
    resets_at INTEGER,
    at        INTEGER NOT NULL,
    source    TEXT    NOT NULL CHECK (source IN ('feed', 'job')), service TEXT, label TEXT, period_minutes INTEGER, left_hundredths INTEGER,
    PRIMARY KEY (provider, source)
) STRICT;

CREATE TABLE reaction_windows (
    post_id   INTEGER PRIMARY KEY REFERENCES posts (id),
    opened_at INTEGER NOT NULL
) STRICT;

CREATE TABLE reactions (
    post_id INTEGER NOT NULL REFERENCES posts (id),
    "by"    TEXT    NOT NULL,
    emoji   TEXT    NOT NULL,
    at      INTEGER NOT NULL,
    PRIMARY KEY (post_id, "by", emoji)
) STRICT;

CREATE TABLE reads (
    topic INTEGER PRIMARY KEY REFERENCES posts (id),
    post  INTEGER NOT NULL,
    at    INTEGER NOT NULL
, marked INTEGER) STRICT;

CREATE TABLE recent_keys (
    root    INTEGER PRIMARY KEY REFERENCES posts (id),
    last_id INTEGER NOT NULL
) STRICT;

CREATE TABLE refusals (
    id         INTEGER PRIMARY KEY,
    activation INTEGER NOT NULL REFERENCES activations (id),
    command    TEXT    NOT NULL,
    error      TEXT    NOT NULL,
    at         INTEGER NOT NULL
) STRICT;

CREATE TABLE release_compared (
    commitment_id INTEGER NOT NULL REFERENCES commitments (id),
    tag TEXT NOT NULL,
    sha TEXT NOT NULL,
    PRIMARY KEY (commitment_id, tag)
) STRICT;

CREATE TABLE release_waits (
    commitment_id INTEGER PRIMARY KEY REFERENCES commitments (id),
    failures INTEGER NOT NULL,
    told INTEGER NOT NULL CHECK (told IN (0, 1))
) STRICT;

CREATE TABLE reminder_batch_members (
    batch INTEGER NOT NULL REFERENCES reminder_batches(id),
    commitment INTEGER NOT NULL REFERENCES commitments(id),
    waiting_since INTEGER NOT NULL,
    PRIMARY KEY (batch, commitment)
) STRICT;

CREATE TABLE reminder_batches (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    sweep_at INTEGER NOT NULL CHECK (sweep_at % 600000 = 0),
    ended_at INTEGER,
    UNIQUE (role, sweep_at)
) STRICT;

CREATE TABLE rented_machines (
    id INTEGER PRIMARY KEY,
    host TEXT NOT NULL,
    service TEXT NOT NULL,
    service_id TEXT,
    label TEXT NOT NULL,
    wanted TEXT NOT NULL,
    why TEXT NOT NULL,
    setup_step TEXT,
    leaving_step TEXT,
    question TEXT NOT NULL,
    size TEXT NOT NULL,
    hourly_price REAL NOT NULL,
    storage_price REAL NOT NULL,
    plan TEXT NOT NULL,
    monthly_limit REAL NOT NULL,
    gone INTEGER NOT NULL DEFAULT 0 CHECK (gone IN (0, 1))
) STRICT;

CREATE TABLE repo_pauses (
    repo      TEXT    PRIMARY KEY,
    paused_by TEXT    NOT NULL,
    reason    TEXT,
    since     INTEGER NOT NULL
) STRICT;

CREATE TABLE repo_ticket_labels (
    repo TEXT NOT NULL,
    label TEXT NOT NULL,
    uses INTEGER NOT NULL,
    PRIMARY KEY (repo, label)
) STRICT;

CREATE TABLE reports (
    repo TEXT NOT NULL,
    "by" TEXT NOT NULL,
    at INTEGER NOT NULL,
    body TEXT NOT NULL
);

CREATE TABLE request_days (
    day TEXT NOT NULL,
    kind TEXT NOT NULL,
    tally TEXT NOT NULL,
    PRIMARY KEY (day, kind)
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
, away TEXT, reminded_at INTEGER) STRICT;

CREATE TABLE "role_batch_members" (
    batch INTEGER NOT NULL REFERENCES role_batches(id),
    kind TEXT NOT NULL CHECK (kind IN ('reminder', 'fire', 'alert', 'stop', 'post')),
    item INTEGER NOT NULL,
    waiting_since INTEGER NOT NULL,
    handed INTEGER NOT NULL DEFAULT 0 CHECK (handed IN (0, 1)),
    launched INTEGER NOT NULL DEFAULT 0 CHECK (launched IN (0, 1)), pass_why TEXT,
    PRIMARY KEY (batch, kind, item)
) STRICT;

CREATE TABLE role_batches (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL,
    sweep_at INTEGER NOT NULL CHECK (sweep_at % 60000 = 0),
    part INTEGER NOT NULL CHECK (part >= 1),
    normal INTEGER NOT NULL DEFAULT 0 CHECK (normal IN (0, 1)),
    members INTEGER CHECK (members >= 0),
    handed_why TEXT,
    clean INTEGER NOT NULL DEFAULT 0 CHECK (clean IN (0, 1)),
    ended_at INTEGER,
    UNIQUE (role, sweep_at, part)
) STRICT;

CREATE TABLE role_defaults (
    role TEXT PRIMARY KEY,
    host TEXT NOT NULL
, configured TEXT) STRICT;

CREATE TABLE role_hand_placements (
    role TEXT NOT NULL,
    subject TEXT NOT NULL,
    PRIMARY KEY (role, subject)
) STRICT;

CREATE TABLE role_host_alert_notes (
    root INTEGER PRIMARY KEY,
    roles TEXT NOT NULL
);

CREATE TABLE role_lost_jobs (
    key TEXT PRIMARY KEY,
    move INTEGER NOT NULL REFERENCES role_moves (id),
    activation INTEGER REFERENCES activations (id) ON DELETE CASCADE,
    reconciled_at INTEGER
) STRICT;

CREATE TABLE role_marks (
    role   TEXT    PRIMARY KEY,
    glyph  TEXT    NOT NULL,
    colour TEXT    NOT NULL,
    at     INTEGER NOT NULL,
    UNIQUE (glyph, colour)
) STRICT;

CREATE TABLE role_move_stops (
    activation INTEGER PRIMARY KEY REFERENCES activations (id) ON DELETE CASCADE
) STRICT;

CREATE TABLE role_moves (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    role TEXT NOT NULL,
    subject TEXT NOT NULL,
    from_host TEXT NOT NULL,
    from_generation INTEGER NOT NULL,
    to_host TEXT NOT NULL,
    requested_by TEXT NOT NULL,
    requested_at INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'done', 'abandoned')),
    finished_at INTEGER,
    last_error TEXT
) STRICT;

CREATE TABLE role_names (
    role TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    at INTEGER NOT NULL
);

CREATE TABLE role_placements (
    role TEXT NOT NULL,
    subject TEXT NOT NULL,
    host TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    PRIMARY KEY (role, subject)
) STRICT;

CREATE TABLE role_routes (
    activation INTEGER PRIMARY KEY REFERENCES activations(id) ON DELETE CASCADE,
    key TEXT NOT NULL UNIQUE,
    host TEXT NOT NULL,
    generation INTEGER NOT NULL,
    account TEXT,
    runner TEXT,
    mapping_revision TEXT NOT NULL
) STRICT;

CREATE TABLE role_status (
    name    TEXT    PRIMARY KEY,
    doing   TEXT    NOT NULL,
    since   INTEGER NOT NULL,
    waiting TEXT    NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE role_thread_totals (
    member TEXT PRIMARY KEY,
    total INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE round_alerts (
    ticket INTEGER PRIMARY KEY REFERENCES tickets (id),
    round  INTEGER NOT NULL,
    stop   INTEGER NOT NULL
) STRICT;

CREATE TABLE run_posts (
    activation INTEGER NOT NULL REFERENCES activations (id),
    post INTEGER NOT NULL REFERENCES posts (id),
    PRIMARY KEY (activation, post)
) STRICT;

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

CREATE TABLE send_skills (
    send INTEGER NOT NULL REFERENCES sends(id),
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    PRIMARY KEY (send, name, version)
) STRICT;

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
    sending     INTEGER NOT NULL DEFAULT 0 CHECK (sending IN (0, 1)), revision INTEGER, hand_over INTEGER NOT NULL DEFAULT 0 CHECK (hand_over IN (0, 1)), repick INTEGER NOT NULL DEFAULT 0 CHECK (repick IN (0, 1)),
    UNIQUE (job, item)
) STRICT;

CREATE TABLE service_start (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    at     INTEGER NOT NULL,
    judged INTEGER NOT NULL DEFAULT 0 CHECK (judged IN (0, 1))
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

CREATE TABLE session_log_complete (
    job TEXT PRIMARY KEY,
    at INTEGER NOT NULL
) STRICT;

CREATE TABLE session_posts (
    session INTEGER NOT NULL REFERENCES sessions(id),
    post INTEGER NOT NULL REFERENCES posts(id),
    revision INTEGER NOT NULL CHECK (revision >= 1), given_in INTEGER REFERENCES activations(id), unread INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session, post)
);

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
    transcript_estimated INTEGER CHECK (transcript_estimated IN (0, 1)), shown_action INTEGER, wake_key TEXT,
    CHECK ((kind = 'lane') = (role IS NULL)),
    UNIQUE(role, key)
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

CREATE TABLE shelf_items (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    work      TEXT,
    kind      TEXT    NOT NULL CHECK (kind IN ('file', 'ticket', 'link')),
    ref       TEXT    NOT NULL,
    title     TEXT    NOT NULL,
    by        TEXT    NOT NULL,
    at        INTEGER NOT NULL,
    topic     INTEGER REFERENCES posts (id),
    pinned_by TEXT,
    pinned_at INTEGER, direct TEXT CHECK (direct IS NULL OR work IS NULL),
    CHECK ((pinned_by IS NULL) = (pinned_at IS NULL))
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
, started_ms INTEGER) STRICT;

CREATE TABLE slot_waits (
    ticket INTEGER PRIMARY KEY REFERENCES tickets(id),
    job TEXT NOT NULL,
    cause TEXT NOT NULL,
    count INTEGER NOT NULL DEFAULT 0,
    since_ms INTEGER
);

CREATE TABLE slots (
    host      TEXT    PRIMARY KEY,
    lane_cap  INTEGER NOT NULL CHECK (lane_cap >= 0),
    build_cap INTEGER NOT NULL CHECK (build_cap >= 0)
) STRICT, WITHOUT ROWID;

CREATE TABLE small_pictures (name TEXT PRIMARY KEY, type TEXT NOT NULL, bytes BLOB NOT NULL, size INTEGER NOT NULL, hash TEXT NOT NULL, at INTEGER NOT NULL) STRICT;

CREATE TABLE speed_figures (
    day TEXT NOT NULL,
    source TEXT NOT NULL,
    device TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    value REAL,
    samples INTEGER NOT NULL,
    few INTEGER NOT NULL,
    PRIMARY KEY (day, source, device, name)
) STRICT;

CREATE TABLE stale_quarantine (
    repo    TEXT    NOT NULL,
    path    TEXT    NOT NULL,
    ticket  INTEGER NOT NULL,
    seen_at INTEGER NOT NULL,
    PRIMARY KEY (repo, path)
) STRICT;

CREATE TABLE standing_topics (
    role TEXT PRIMARY KEY,
    topic INTEGER NOT NULL UNIQUE REFERENCES posts(id),
    at INTEGER NOT NULL
) STRICT;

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
, chair_alert INTEGER REFERENCES posts(id));

CREATE TABLE status_notes (
    id    INTEGER PRIMARY KEY,
    repo  TEXT    NOT NULL,
    role  TEXT    NOT NULL,
    by    TEXT    NOT NULL,
    at    INTEGER NOT NULL
, through_event  INTEGER NOT NULL DEFAULT 0, through_post   INTEGER NOT NULL DEFAULT 0, through_ticket INTEGER NOT NULL DEFAULT 0) STRICT;

CREATE TABLE status_preps (
    id    INTEGER PRIMARY KEY,
    repo  TEXT    NOT NULL,
    role  TEXT    NOT NULL,
    by    TEXT    NOT NULL,
    at    INTEGER NOT NULL,
    note  INTEGER REFERENCES status_notes (id)
) STRICT;

CREATE TABLE stop_waits (
    ticket        INTEGER PRIMARY KEY REFERENCES tickets(id),
    stop          INTEGER NOT NULL,
    role          TEXT NOT NULL,
    waiting_since INTEGER NOT NULL
) STRICT;

CREATE TABLE subscriptions (
    topic INTEGER NOT NULL REFERENCES topic_roots (root),
    name  TEXT    NOT NULL,
    since INTEGER NOT NULL,
    PRIMARY KEY (topic, name)
) STRICT;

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
    ended_at  INTEGER, stopping TEXT,
    CHECK ((state = 'failed') = (error IS NOT NULL))
) STRICT;

CREATE TABLE thread_moves (
    seq        INTEGER PRIMARY KEY,
    role       TEXT NOT NULL,
    root       INTEGER NOT NULL,
    activation INTEGER NOT NULL REFERENCES activations (id),
    reason     TEXT NOT NULL,
    from_model TEXT NOT NULL,
    to_model   TEXT NOT NULL,
    at         INTEGER NOT NULL,
    UNIQUE (role, root)
) STRICT;

CREATE TABLE thread_picks (
    root INTEGER PRIMARY KEY REFERENCES posts(id),
    model TEXT NOT NULL DEFAULT 'auto' CHECK (model IN ('auto', 'haiku', 'sonnet', 'opus')),
    effort TEXT NOT NULL DEFAULT 'auto' CHECK (effort IN ('auto', 'low', 'medium', 'high'))
) STRICT;

CREATE TABLE ticket_actions (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id  INTEGER NOT NULL REFERENCES tickets (id),
    action     TEXT    NOT NULL,
    activation INTEGER NOT NULL REFERENCES activations (id),
    at         INTEGER NOT NULL
, event INTEGER) STRICT;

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

CREATE TABLE ticket_comments (
    ticket INTEGER PRIMARY KEY REFERENCES tickets (id),
    root   INTEGER NOT NULL UNIQUE REFERENCES posts (id)
) STRICT;

CREATE TABLE ticket_counted_members (
    ticket     INTEGER NOT NULL REFERENCES tickets (id),
    collection TEXT    NOT NULL,
    ordinal    INTEGER NOT NULL,
    key        TEXT    NOT NULL,
    value      TEXT    NOT NULL,
    PRIMARY KEY (ticket, collection, ordinal)
) STRICT, WITHOUT ROWID;

CREATE TABLE ticket_counted_state (
    ticket INTEGER PRIMARY KEY REFERENCES tickets (id),
    -- The state without its growing collections, as JSON.
    state  TEXT    NOT NULL
) STRICT;

CREATE TABLE ticket_note_sequences (
    post INTEGER PRIMARY KEY REFERENCES posts(id),
    after_seq INTEGER NOT NULL
);

CREATE TABLE ticket_notes (
    ticket_id INTEGER NOT NULL PRIMARY KEY REFERENCES tickets (id),
    text      TEXT    NOT NULL,
    author    TEXT    NOT NULL,
    url       TEXT    NOT NULL,
    at        INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE ticket_state (
    ticket     INTEGER PRIMARY KEY REFERENCES tickets (id),
    -- The last event applied, and the last that is not an annotation.
    seq        INTEGER NOT NULL,
    record     INTEGER,
    -- The state without its growing collections, as JSON.
    state      TEXT    NOT NULL,
    -- The event the state cannot be read past, and why.
    bad_seq    INTEGER,
    bad_name   TEXT,
    bad_reason TEXT,
    -- An append found it kept by another version: fill it again first.
    rebuild    INTEGER NOT NULL DEFAULT 0 CHECK (rebuild IN (0, 1)),
    CHECK ((bad_seq IS NULL) = (bad_name IS NULL)
       AND (bad_seq IS NULL) = (bad_reason IS NULL))
) STRICT;

CREATE TABLE ticket_state_members (
    ticket     INTEGER NOT NULL REFERENCES tickets (id),
    collection TEXT    NOT NULL,
    ordinal    INTEGER NOT NULL,
    key        TEXT    NOT NULL,
    value      TEXT    NOT NULL,
    PRIMARY KEY (ticket, collection, ordinal)
) STRICT, WITHOUT ROWID;

CREATE TABLE ticket_state_version (
    id        INTEGER PRIMARY KEY CHECK (id = 1),
    version   INTEGER NOT NULL,
    unchecked INTEGER NOT NULL DEFAULT 0 CHECK (unchecked IN (0, 1))
) STRICT;

CREATE TABLE ticket_stops (
    ticket    INTEGER PRIMARY KEY,
    -- The stop event that is open.
    seq       INTEGER NOT NULL,
    -- Its `parked` reason, or `spend.stopped`.
    reason    TEXT    NOT NULL,
    -- The first stop of the unbroken run with that reason.
    since_seq INTEGER NOT NULL,
    since_at  INTEGER NOT NULL
) STRICT;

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
    CHECK (rounds_before >= 0), diagnose_first INTEGER NOT NULL DEFAULT 0, fixes_main_by TEXT, fixes_main_why TEXT, fixes_main_at INTEGER, imported_label TEXT, outside INTEGER NOT NULL DEFAULT 0, host_mark TEXT, not_harness TEXT NOT NULL DEFAULT '[]', activation INTEGER REFERENCES activations (id), run_mark INTEGER NOT NULL DEFAULT 0, summary TEXT, visible INTEGER NOT NULL DEFAULT 0 CHECK (visible IN (0, 1))) STRICT;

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

CREATE TABLE topic_last (
    root        INTEGER PRIMARY KEY REFERENCES posts (id),
    work        INTEGER,
    last_at     INTEGER NOT NULL,
    owner_sub   INTEGER NOT NULL,
    direct_role TEXT
, last_id INTEGER NOT NULL DEFAULT 0, closed_id INTEGER, read_id INTEGER NOT NULL DEFAULT 0) STRICT;

CREATE TABLE topic_page_keys (
 member TEXT NOT NULL, place TEXT NOT NULL, mine INTEGER NOT NULL,
 root INTEGER NOT NULL, last_id INTEGER NOT NULL, closed_id INTEGER,
 PRIMARY KEY (member, place, root)
) WITHOUT ROWID;

CREATE TABLE topic_roots (
    root INTEGER PRIMARY KEY REFERENCES posts (id)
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

CREATE TABLE unread_marks (last INTEGER NOT NULL);

CREATE TABLE unstarted_posts (
    post INTEGER NOT NULL,
    role TEXT NOT NULL,
    PRIMARY KEY (post, role)
) WITHOUT ROWID;

CREATE TABLE wait_sequences (
    kind      TEXT    NOT NULL CHECK (kind IN ('question', 'commitment')),
    ref       INTEGER NOT NULL,
    after_seq INTEGER NOT NULL,
    PRIMARY KEY (kind, ref)
) STRICT, WITHOUT ROWID;

CREATE TABLE waiters (
    id        INTEGER PRIMARY KEY,
    name      TEXT    NOT NULL,
    addr      TEXT,
    opened_at INTEGER NOT NULL,
    closed_at INTEGER
, lost INTEGER NOT NULL DEFAULT 0) STRICT;

CREATE TABLE webauthn_challenges (
    challenge   TEXT    PRIMARY KEY,
    action_hash TEXT    NOT NULL,
    state       TEXT    NOT NULL,
    expires_at  INTEGER NOT NULL
, session_hash TEXT) STRICT;

CREATE TABLE work_events (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    work    INTEGER NOT NULL REFERENCES works(id),
    name    TEXT NOT NULL,
    payload TEXT NOT NULL CHECK (json_valid(payload)),
    at      INTEGER NOT NULL
) STRICT;

CREATE TABLE workflow_alerts (
    repo       TEXT    NOT NULL,
    workflow   TEXT    NOT NULL,
    run        INTEGER NOT NULL,
    attempt    INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (repo, workflow, run, attempt)
);

CREATE TABLE works (
    id        INTEGER PRIMARY KEY,
    slug      TEXT    NOT NULL UNIQUE,
    name      TEXT    NOT NULL,
    scope     TEXT    NOT NULL,
    opened_by TEXT    NOT NULL,
    at        INTEGER NOT NULL,
    last_at   INTEGER NOT NULL,
    hidden    INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1))
, answers TEXT) STRICT;

CREATE TABLE writes (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    kind       TEXT    NOT NULL
               CHECK (kind IN ('post', 'decision', 'journal', 'commitment', 'lesson')),
    ref        INTEGER NOT NULL,
    op         TEXT    NOT NULL CHECK (op IN ('new', 'done', 'dropped', 'retired')),
    activation INTEGER,
    at         INTEGER NOT NULL
) STRICT;

CREATE TABLE yardd_outage (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    from_ms INTEGER NOT NULL,
    to_ms   INTEGER NOT NULL
) STRICT;

CREATE TABLE yardd_runs (
    id            INTEGER PRIMARY KEY,
    started_at    INTEGER NOT NULL,
    first_tick_at INTEGER,
    last_seen_at  INTEGER NOT NULL
, version TEXT, live_history TEXT) STRICT;

CREATE TABLE yardd_samples (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    run_started INTEGER NOT NULL,
    now_bytes INTEGER,
    peak_bytes INTEGER,
    cpu_percent REAL
, allocator TEXT) STRICT;

CREATE TABLE yardd_work (
    at INTEGER NOT NULL,
    run_started INTEGER NOT NULL,
    kinds TEXT NOT NULL,
    PRIMARY KEY (at, run_started)
) STRICT;

CREATE TRIGGER activation_placements_immutable BEFORE UPDATE ON activation_placements
WHEN (SELECT state FROM activations WHERE id = OLD.activation) IS NOT 'queued'
    OR EXISTS (SELECT 1 FROM role_routes WHERE activation = OLD.activation)
BEGIN
    SELECT RAISE(ABORT, 'started placements are immutable');
END;

CREATE TRIGGER alert_delivery_reply AFTER INSERT ON posts
WHEN NEW.reply_to IS NOT NULL AND NEW.kind <> 'event'
BEGIN
    UPDATE alert_delivery SET answered_by = NEW.id
    WHERE post = NEW.reply_to AND role = NEW.sender AND answered_by IS NULL;
END;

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

CREATE TRIGGER backup_events_no_update BEFORE UPDATE ON backup_events
BEGIN
    SELECT RAISE(ABORT, 'backup_events is append-only');
END;

CREATE TRIGGER between_keys_added AFTER INSERT ON topic_page_keys WHEN NEW.mine = 0 BEGIN
 INSERT OR REPLACE INTO between_keys SELECT * FROM between_keys_now WHERE root = NEW.root AND member = NEW.member;
END;

CREATE TRIGGER between_keys_removed AFTER DELETE ON topic_page_keys BEGIN
 DELETE FROM between_keys WHERE root = OLD.root AND member = OLD.member;
END;

CREATE TRIGGER board_file_added AFTER INSERT ON files WHEN new.post IS NOT NULL BEGIN
    DELETE FROM board_text WHERE rowid = new.post * 2;
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id = new.post;
END;

CREATE TRIGGER board_file_changed AFTER UPDATE OF post, name, removed ON files BEGIN
    DELETE FROM board_text WHERE rowid IN (old.post * 2, new.post * 2);
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id IN (old.post, new.post);
END;

CREATE TRIGGER board_file_gone AFTER DELETE ON files WHEN old.post IS NOT NULL BEGIN
    DELETE FROM board_text WHERE rowid = old.post * 2;
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id = old.post;
END;

CREATE TRIGGER board_post_added AFTER INSERT ON posts BEGIN
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id = new.id;
END;

CREATE TRIGGER board_post_changed AFTER UPDATE OF body, kind, title ON posts BEGIN
    DELETE FROM board_text WHERE rowid = old.id * 2;
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2, title, text FROM board_post_rows WHERE id = new.id;
END;

CREATE TRIGGER board_post_gone AFTER DELETE ON posts BEGIN
    DELETE FROM board_text WHERE rowid = old.id * 2;
END;

CREATE TRIGGER board_ticket_added AFTER INSERT ON tickets BEGIN
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2 + 1, title, text FROM board_ticket_rows WHERE id = new.id;
END;

CREATE TRIGGER board_ticket_changed AFTER UPDATE OF title, body ON tickets BEGIN
    DELETE FROM board_text WHERE rowid = old.id * 2 + 1;
    INSERT INTO board_text (rowid, title, text)
    SELECT id * 2 + 1, title, text FROM board_ticket_rows WHERE id = new.id;
END;

CREATE TRIGGER board_ticket_gone AFTER DELETE ON tickets BEGIN
    DELETE FROM board_text WHERE rowid = old.id * 2 + 1;
END;

CREATE TRIGGER check_worktree_left_job AFTER INSERT ON jobs
WHEN NEW.kind = 'check' AND NEW.run_id IS NOT NULL BEGIN
    INSERT INTO check_worktrees_left (host, made, ticket)
    SELECT s.host, 0, t.id FROM runs r JOIN tickets t ON t.id = r.ticket_id
    JOIN check_sweep_repos s ON s.repo = t.repo
    WHERE r.id = NEW.run_id
      AND NOT EXISTS (SELECT 1 FROM check_worktrees_left l
        WHERE l.host = s.host AND l.made IN (0, 1) AND l.ticket = t.id)
      AND NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = t.id
        AND e.name = 'after_merge.check_worktree_removed'
        AND json_extract(e.payload, '$.host') = s.host);
END;

CREATE TRIGGER check_worktree_left_made AFTER INSERT ON events
WHEN NEW.name = 'host_check.worktree_made' AND json_type(NEW.payload, '$.host') = 'text' BEGIN
    DELETE FROM check_worktrees_left
    WHERE host = json_extract(NEW.payload, '$.host') AND made IN (0, 1) AND ticket = NEW.ticket_id;
    INSERT INTO check_worktrees_left (host, made, ticket)
    SELECT json_extract(NEW.payload, '$.host'), 1, NEW.ticket_id
    WHERE NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = NEW.ticket_id
        AND e.name = 'after_merge.check_worktree_removed'
        AND json_extract(e.payload, '$.host') = json_extract(NEW.payload, '$.host'));
END;

CREATE TRIGGER check_worktree_left_receipt AFTER INSERT ON check_receipts BEGIN
    DELETE FROM check_worktrees_left
    WHERE host = NEW.host AND made IN (0, 1) AND ticket =
        (SELECT r.ticket_id FROM jobs j JOIN runs r ON r.id = j.run_id WHERE j.id = NEW.job);
    INSERT INTO check_worktrees_left (host, made, ticket)
    SELECT NEW.host, 1, r.ticket_id FROM jobs j JOIN runs r ON r.id = j.run_id
    WHERE j.id = NEW.job
      AND NOT EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = r.ticket_id
        AND e.name = 'after_merge.check_worktree_removed'
        AND json_extract(e.payload, '$.host') = NEW.host);
END;

CREATE TRIGGER check_worktree_left_receipt_gone AFTER DELETE ON check_receipts
WHEN NOT EXISTS (
    SELECT 1 FROM jobs j JOIN runs r ON r.id = j.run_id
    JOIN events e ON e.ticket_id = r.ticket_id AND e.name = 'host_check.worktree_made'
    WHERE j.id = OLD.job AND json_extract(e.payload, '$.host') = OLD.host)
  AND NOT EXISTS (
    SELECT 1 FROM jobs j JOIN runs r ON r.id = j.run_id
    JOIN runs r2 ON r2.ticket_id = r.ticket_id JOIN jobs j2 ON j2.run_id = r2.id
    JOIN check_receipts c ON c.job = j2.id
    WHERE j.id = OLD.job AND c.host = OLD.host)
BEGIN
    INSERT INTO check_worktrees_left (host, made, ticket)
    SELECT l.host, 0, l.ticket FROM jobs j JOIN runs r ON r.id = j.run_id
    JOIN check_worktrees_left l ON l.host = OLD.host AND l.made = 1 AND l.ticket = r.ticket_id
    JOIN tickets t ON t.id = l.ticket
    JOIN check_sweep_repos s ON s.repo = t.repo AND s.host = l.host
    WHERE j.id = OLD.job AND j.kind = 'check';
    DELETE FROM check_worktrees_left WHERE host = OLD.host AND made = 1 AND ticket =
        (SELECT r.ticket_id FROM jobs j JOIN runs r ON r.id = j.run_id WHERE j.id = OLD.job);
END;

CREATE TRIGGER check_worktree_left_removed AFTER INSERT ON events
WHEN NEW.name = 'after_merge.check_worktree_removed' BEGIN
    DELETE FROM check_worktrees_left
    WHERE host = json_extract(NEW.payload, '$.host') AND made IN (0, 1) AND ticket = NEW.ticket_id;
END;

CREATE TRIGGER closed_order_closed AFTER UPDATE OF state ON tickets
WHEN NEW.state = 'closed' AND OLD.state <> 'closed'
BEGIN
    INSERT INTO closed_order (ticket, repo, at)
    VALUES (NEW.id, NEW.repo, COALESCE((SELECT e.at FROM events e
        WHERE e.ticket_id = NEW.id AND e.name IN ('after_merge.done', 'close.requested')
        ORDER BY e.seq DESC LIMIT 1), 0));
END;

CREATE TRIGGER closed_order_inserted AFTER INSERT ON tickets
WHEN NEW.state = 'closed'
BEGIN
    INSERT INTO closed_order (ticket, repo, at)
    VALUES (NEW.id, NEW.repo, COALESCE((SELECT e.at FROM events e
        WHERE e.ticket_id = NEW.id AND e.name IN ('after_merge.done', 'close.requested')
        ORDER BY e.seq DESC LIMIT 1), 0));
END;

CREATE TRIGGER closed_order_reopened AFTER UPDATE OF state ON tickets
WHEN OLD.state = 'closed' AND NEW.state <> 'closed'
BEGIN
    DELETE FROM closed_order WHERE ticket = NEW.id;
END;

CREATE TRIGGER closed_order_repo_changed AFTER UPDATE OF repo ON tickets
WHEN NEW.state = 'closed'
BEGIN
    UPDATE closed_order SET repo = NEW.repo WHERE ticket = NEW.id;
END;

CREATE TRIGGER closed_order_stamped AFTER INSERT ON events
WHEN NEW.name IN ('after_merge.done', 'close.requested')
BEGIN
    UPDATE closed_order SET at = NEW.at WHERE ticket = NEW.ticket_id;
END;

CREATE TRIGGER console_general_post_delete AFTER DELETE ON posts WHEN OLD.topic IS NOT NULL BEGIN
    DELETE FROM console_general_last WHERE root = OLD.topic;
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now WHERE root = OLD.topic;
END;

CREATE TRIGGER console_general_post_insert AFTER INSERT ON posts WHEN NEW.topic IS NOT NULL BEGIN
    DELETE FROM console_general_last WHERE root = NEW.topic;
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now WHERE root = NEW.topic;
END;

CREATE TRIGGER console_general_post_update AFTER UPDATE ON posts BEGIN
    DELETE FROM console_general_last WHERE root IN (COALESCE(OLD.topic, OLD.id), COALESCE(NEW.topic, NEW.id));
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now
        WHERE root IN (COALESCE(OLD.topic, OLD.id), COALESCE(NEW.topic, NEW.id));
END;

CREATE TRIGGER console_general_topic_delete AFTER DELETE ON topic_last BEGIN
    DELETE FROM console_general_last WHERE root = OLD.root;
END;

CREATE TRIGGER console_general_topic_insert AFTER INSERT ON topic_last BEGIN
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now WHERE root = NEW.root;
END;

CREATE TRIGGER console_general_topic_update AFTER UPDATE ON topic_last BEGIN
    DELETE FROM console_general_last WHERE root = OLD.root;
    INSERT OR REPLACE INTO console_general_last SELECT root, last_at FROM console_general_visible_now WHERE root = NEW.root;
END;

CREATE TRIGGER direct_split_last AFTER UPDATE ON topic_last
WHEN EXISTS (SELECT 1 FROM direct_splits s WHERE s.root = NEW.root)
 AND NEW.direct_role IS NOT (SELECT CASE WHEN NEW.work IS NULL THEN role END
                             FROM direct_splits WHERE root = NEW.root)
BEGIN
    UPDATE topic_last SET direct_role = (SELECT CASE WHEN NEW.work IS NULL THEN role END
                                        FROM direct_splits WHERE root = NEW.root)
    WHERE root = NEW.root;
END;

CREATE TRIGGER direct_split_made AFTER INSERT ON direct_splits BEGIN
    UPDATE topic_last SET direct_role = CASE WHEN work IS NULL THEN NEW.role END
    WHERE root = NEW.root;
END;

CREATE TRIGGER dispatch_events_no_delete BEFORE DELETE ON dispatch_events
BEGIN
    SELECT RAISE(ABORT, 'dispatch_events is append-only');
END;

CREATE TRIGGER dispatch_events_no_update BEFORE UPDATE ON dispatch_events
BEGIN
    SELECT RAISE(ABORT, 'dispatch_events is append-only');
END;

CREATE TRIGGER events_no_delete BEFORE DELETE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER events_no_update BEFORE UPDATE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER issue_mark_note_owed AFTER INSERT ON events
WHEN NEW.name = 'after_merge.done' BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.ticket_id;
    INSERT INTO issue_marks (ticket, repo)
    SELECT id, repo FROM tickets
    WHERE id = NEW.ticket_id AND github_issue IS NOT NULL AND NOT internal;
END;

CREATE TRIGGER issue_mark_published_changed
AFTER UPDATE OF title, body, labels, milestone ON issue_published
WHEN OLD.title IS NOT NEW.title OR OLD.body IS NOT NEW.body OR OLD.labels IS NOT NEW.labels
    OR OLD.milestone IS NOT NEW.milestone
BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.ticket_id;
    INSERT INTO issue_marks (ticket, repo)
    SELECT id, repo FROM tickets
    WHERE id = NEW.ticket_id AND github_issue IS NOT NULL AND NOT internal;
END;

CREATE TRIGGER issue_mark_published_made AFTER INSERT ON issue_published BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.ticket_id;
    INSERT INTO issue_marks (ticket, repo)
    SELECT id, repo FROM tickets
    WHERE id = NEW.ticket_id AND github_issue IS NOT NULL AND NOT internal;
END;

CREATE TRIGGER issue_mark_ticket_changed
AFTER UPDATE OF title, body, labels, milestone, state, repo, internal, github_issue ON tickets
WHEN OLD.title <> NEW.title OR OLD.body <> NEW.body OR OLD.labels <> NEW.labels
    OR OLD.milestone IS NOT NEW.milestone OR OLD.state <> NEW.state OR OLD.repo <> NEW.repo
    OR OLD.internal <> NEW.internal OR OLD.github_issue IS NOT NEW.github_issue
BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.id;
    INSERT INTO issue_marks (ticket, repo)
    SELECT NEW.id, NEW.repo WHERE NEW.github_issue IS NOT NULL AND NOT NEW.internal;
END;

CREATE TRIGGER issue_mark_ticket_made AFTER INSERT ON tickets
WHEN NEW.github_issue IS NOT NULL AND NOT NEW.internal BEGIN
    DELETE FROM issue_marks WHERE ticket = NEW.id;
    INSERT INTO issue_marks (ticket, repo) VALUES (NEW.id, NEW.repo);
END;

CREATE TRIGGER live_root_made AFTER INSERT ON topic_roots BEGIN
    INSERT OR IGNORE INTO live_roots (root) VALUES (NEW.root);
END;

CREATE TRIGGER live_root_moved AFTER UPDATE OF topic, sender, kind, detail, reply_to ON posts BEGIN
    INSERT OR IGNORE INTO live_roots SELECT root FROM console_live_candidates WHERE root IN (OLD.topic, NEW.topic);
END;

CREATE TRIGGER live_root_post_deleted AFTER DELETE ON posts
WHEN OLD.topic IS NOT NULL BEGIN
    INSERT OR IGNORE INTO live_roots SELECT root FROM console_live_candidates WHERE root = OLD.topic;
END;

CREATE TRIGGER live_root_posted AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL BEGIN
    INSERT OR IGNORE INTO live_roots SELECT root FROM console_live_candidates WHERE root = NEW.topic;
END;

CREATE TRIGGER live_root_reacted AFTER INSERT ON reactions BEGIN
    INSERT OR IGNORE INTO live_roots SELECT c.root FROM console_live_candidates c
      JOIN posts p ON c.root = COALESCE(p.topic, p.id) WHERE p.id = NEW.post_id;
END;

CREATE TRIGGER live_root_read_insert AFTER INSERT ON reads BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
      AND NOT EXISTS (SELECT 1 FROM console_live_candidates WHERE root = NEW.topic);
    -- Not OR IGNORE: the outer upsert's conflict rule would replace it.
    INSERT INTO live_roots SELECT root FROM console_live_candidates c
      WHERE NEW.marked IS NOT NULL
        AND c.root = (SELECT COALESCE(topic, id) FROM posts WHERE id = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM live_roots l WHERE l.root = c.root);
END;

CREATE TRIGGER live_root_read_update AFTER UPDATE ON reads BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
      AND NOT EXISTS (SELECT 1 FROM console_live_candidates WHERE root = NEW.topic);
    -- Not OR IGNORE: the outer upsert's conflict rule would replace it.
    INSERT INTO live_roots SELECT root FROM console_live_candidates c
      WHERE NEW.marked IS NOT NULL
        AND c.root = (SELECT COALESCE(topic, id) FROM posts WHERE id = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM live_roots l WHERE l.root = c.root);
END;

CREATE TRIGGER live_root_resolved AFTER UPDATE OF detail ON posts
WHEN NEW.topic IS NOT NULL AND NEW.kind = 'event' AND NEW.sender = 'yardd'
    AND NEW.detail = 'card resolved' AND OLD.detail IS NOT 'card resolved'
BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
        AND NOT EXISTS (SELECT 1 FROM reads d CROSS JOIN posts p ON p.id = d.topic
            WHERE d.marked IS NOT NULL AND COALESCE(p.topic, p.id) = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = NEW.topic)
        AND NOT (EXISTS (SELECT 1 FROM standups s WHERE s.topic = NEW.topic)
            AND EXISTS (SELECT 1 FROM console_live_candidates c WHERE c.root = NEW.topic));
END;

CREATE TRIGGER live_root_settled AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL AND (
    (NEW.kind = 'answer' AND NOT EXISTS
        (SELECT 1 FROM posts q WHERE q.id = NEW.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
    OR (NEW.kind = 'event' AND NEW.sender = 'yardd' AND NEW.detail = 'card resolved'))
BEGIN
    DELETE FROM live_roots WHERE root = NEW.topic
        AND NOT EXISTS (SELECT 1 FROM reads d CROSS JOIN posts p ON p.id = d.topic
            WHERE d.marked IS NOT NULL AND COALESCE(p.topic, p.id) = NEW.topic)
        AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = NEW.topic)
        AND NOT (EXISTS (SELECT 1 FROM standups s WHERE s.topic = NEW.topic)
            AND EXISTS (SELECT 1 FROM console_live_candidates c WHERE c.root = NEW.topic));
END;

CREATE TRIGGER live_root_standing AFTER INSERT ON standing_topics BEGIN
    INSERT OR IGNORE INTO live_roots (root) VALUES (NEW.topic);
    UPDATE topic_last SET direct_role = NEW.role WHERE root = NEW.topic;
END;

CREATE TRIGGER live_root_subscribed AFTER INSERT ON subscriptions BEGIN
    INSERT OR IGNORE INTO live_roots SELECT root FROM console_live_candidates WHERE root = NEW.topic;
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

CREATE TRIGGER open_park_root_made AFTER INSERT ON topic_roots
WHEN (SELECT kind FROM posts WHERE id = NEW.root) = 'park'
BEGIN
    INSERT OR IGNORE INTO open_park_roots (root) VALUES (NEW.root);
END;

CREATE TRIGGER open_park_root_settled AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL AND (
    (NEW.kind = 'answer' AND NOT EXISTS
        (SELECT 1 FROM posts q WHERE q.id = NEW.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
    OR (NEW.kind = 'event' AND NEW.sender = 'yardd' AND NEW.detail = 'card resolved'))
BEGIN
    DELETE FROM open_park_roots WHERE root = NEW.topic;
END;

CREATE TRIGGER post_events_no_delete BEFORE DELETE ON post_events BEGIN
    SELECT RAISE(ABORT, 'post events are append-only');
END;

CREATE TRIGGER post_events_no_update BEFORE UPDATE ON post_events BEGIN
    SELECT RAISE(ABORT, 'post events are append-only');
END;

CREATE TRIGGER recent_keys_delete AFTER DELETE ON topic_last BEGIN
    DELETE FROM recent_keys WHERE root = OLD.root;
END;

CREATE TRIGGER recent_keys_insert AFTER INSERT ON topic_last BEGIN
    INSERT OR REPLACE INTO recent_keys SELECT root, last_id FROM recent_keys_now WHERE root = NEW.root;
END;

CREATE TRIGGER recent_keys_post AFTER UPDATE OF addressee, turn ON posts BEGIN
    -- `topic_page_changed` does not run for `turn`, which `last_id` passes over.
    UPDATE topic_last SET last_id = (SELECT last_id FROM topic_page_facts f WHERE f.root = topic_last.root)
        WHERE root = COALESCE(NEW.topic, NEW.id);
    DELETE FROM recent_keys WHERE root = COALESCE(NEW.topic, NEW.id);
    INSERT OR REPLACE INTO recent_keys SELECT root, last_id FROM recent_keys_now
        WHERE root = COALESCE(NEW.topic, NEW.id);
END;

CREATE TRIGGER recent_keys_update AFTER UPDATE OF owner_sub, last_id, closed_id ON topic_last BEGIN
    DELETE FROM recent_keys WHERE root = OLD.root;
    INSERT OR REPLACE INTO recent_keys SELECT root, last_id FROM recent_keys_now WHERE root = NEW.root;
END;

CREATE TRIGGER repo_ticket_labels_delete AFTER DELETE ON tickets BEGIN
    UPDATE repo_ticket_labels SET uses = uses - 1
    WHERE repo = OLD.repo AND label IN (SELECT value FROM json_each(OLD.labels));
    DELETE FROM repo_ticket_labels WHERE uses = 0;
END;

CREATE TRIGGER repo_ticket_labels_insert AFTER INSERT ON tickets BEGIN
    INSERT INTO repo_ticket_labels(repo, label, uses)
    SELECT NEW.repo, value, 1 FROM json_each(NEW.labels) GROUP BY value
    ON CONFLICT(repo, label) DO UPDATE SET uses = uses + 1;
END;

CREATE TRIGGER repo_ticket_labels_update AFTER UPDATE OF repo, labels ON tickets BEGIN
    UPDATE repo_ticket_labels SET uses = uses - 1
    WHERE repo = OLD.repo AND label IN (SELECT value FROM json_each(OLD.labels));
    DELETE FROM repo_ticket_labels WHERE uses = 0;
    INSERT INTO repo_ticket_labels(repo, label, uses)
    SELECT NEW.repo, value, 1 FROM json_each(NEW.labels) GROUP BY value
    ON CONFLICT(repo, label) DO UPDATE SET uses = uses + 1;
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

CREATE TRIGGER role_routes_immutable BEFORE UPDATE ON role_routes BEGIN
    SELECT RAISE(ABORT, 'role job routes are immutable');
END;

CREATE TRIGGER role_thread_total_add AFTER INSERT ON topic_page_keys
WHEN NEW.place = '' AND NEW.mine = 1 AND NEW.member <> ''
BEGIN
    INSERT INTO role_thread_totals (member, total) VALUES (NEW.member, 1)
    ON CONFLICT (member) DO UPDATE SET total = total + 1;
END;

CREATE TRIGGER role_thread_total_drop AFTER DELETE ON topic_page_keys
WHEN OLD.place = '' AND OLD.mine = 1 AND OLD.member <> ''
BEGIN
    UPDATE role_thread_totals SET total = total - 1 WHERE member = OLD.member;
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

CREATE TRIGGER slot_wait_claimed AFTER UPDATE OF claim_by_ms ON slot_holds
WHEN NEW.claim_by_ms IS NULL AND instr(NEW.key, '.slot.') > 0
BEGIN
    DELETE FROM slot_waits WHERE ticket = NEW.ticket;
END;

CREATE TRIGGER slot_wait_unparked AFTER INSERT ON events
WHEN NEW.name = 'unparked'
BEGIN
    DELETE FROM slot_waits WHERE ticket = NEW.ticket_id;
END;

CREATE TRIGGER ticket_stop_opened AFTER INSERT ON events
WHEN NEW.ticket_id IS NOT NULL AND NEW.name IN ('parked', 'spend.stopped')
BEGIN
    INSERT INTO ticket_stops (ticket, seq, reason, since_seq, since_at)
    VALUES (
        NEW.ticket_id,
        NEW.seq,
        CASE
            WHEN NEW.name = 'spend.stopped' THEN NEW.name
            WHEN NOT json_valid(NEW.payload) THEN ''
            WHEN json_type(NEW.payload, '$.reason') = 'text'
                THEN json_extract(NEW.payload, '$.reason')
            ELSE ''
        END,
        NEW.seq,
        NEW.at
    )
    ON CONFLICT (ticket) DO UPDATE SET
        seq = excluded.seq,
        since_seq = CASE WHEN reason = excluded.reason THEN since_seq ELSE excluded.since_seq END,
        since_at = CASE WHEN reason = excluded.reason THEN since_at ELSE excluded.since_at END,
        reason = excluded.reason;
END;

CREATE TRIGGER ticket_stop_released AFTER INSERT ON events
WHEN NEW.ticket_id IS NOT NULL AND NEW.name IN ('unparked', 'close.requested')
BEGIN
    DELETE FROM ticket_stops WHERE ticket = NEW.ticket_id;
END;

CREATE TRIGGER topic_keys_delete AFTER DELETE ON topic_last BEGIN
 DELETE FROM topic_page_keys WHERE root = OLD.root;
END;

CREATE TRIGGER topic_keys_insert AFTER INSERT ON topic_last BEGIN
 INSERT INTO topic_page_keys SELECT * FROM topic_page_keys_now WHERE root = NEW.root;
END;

CREATE TRIGGER topic_keys_update AFTER UPDATE OF work, owner_sub, direct_role, last_id, closed_id ON topic_last BEGIN
 DELETE FROM topic_page_keys WHERE root = OLD.root;
 INSERT INTO topic_page_keys SELECT * FROM topic_page_keys_now WHERE root = NEW.root;
END;

CREATE TRIGGER topic_last_channel AFTER UPDATE OF work ON posts
WHEN OLD.work IS NOT NEW.work AND NEW.topic IS NULL BEGIN
    UPDATE topic_last SET work = NEW.work,
        direct_role = COALESCE((SELECT role FROM standing_topics s WHERE s.topic = NEW.id), CASE WHEN NEW.work IS NULL
              AND (SELECT COUNT(*) FROM subscriptions m WHERE m.topic = NEW.id) = 2
              AND EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = NEW.id AND m.name = 'owner')
              AND NOT (EXISTS (SELECT 1 FROM triage_notes n WHERE n.post = NEW.id)
                       AND EXISTS (SELECT 1 FROM json_each(NEW.tags) j WHERE j.value <> 'owner'))
             THEN (SELECT m.name FROM subscriptions m WHERE m.topic = NEW.id AND m.name <> 'owner')
        END)
    WHERE root = NEW.id;
END;

CREATE TRIGGER topic_last_made AFTER INSERT ON topic_roots BEGIN
    INSERT OR REPLACE INTO topic_last
        (root, work, last_at, owner_sub, direct_role, last_id, closed_id, read_id)
    SELECT r.id, r.work,
        COALESCE((SELECT p.at FROM posts p WHERE p.topic = r.id
            AND p.kind NOT IN ('event', 'closed') AND p.turn = 0
            ORDER BY p.id DESC LIMIT 1), r.at),
        0, NULL, f.last_id, f.closed_id, f.read_id
    FROM posts r JOIN topic_page_facts f ON f.root = r.id WHERE r.id = NEW.root;
END;

CREATE TRIGGER topic_last_moved AFTER UPDATE OF topic ON posts
WHEN OLD.topic IS NOT NEW.topic BEGIN
    UPDATE topic_last SET last_at = COALESCE(
        (SELECT p.at FROM posts p WHERE p.topic = topic_last.root
            AND p.kind NOT IN ('event', 'closed') AND p.turn = 0 ORDER BY p.id DESC LIMIT 1),
        (SELECT r.at FROM posts r WHERE r.id = topic_last.root))
    WHERE root IN (OLD.topic, NEW.topic);
END;

CREATE TRIGGER topic_last_posted AFTER INSERT ON posts
WHEN NEW.topic IS NOT NULL AND NEW.kind NOT IN ('event', 'closed') AND NEW.turn = 0 BEGIN
    UPDATE topic_last SET last_at = NEW.at WHERE root = NEW.topic;
END;

CREATE TRIGGER topic_last_subscribed AFTER INSERT ON subscriptions BEGIN
    UPDATE topic_last SET
        owner_sub = EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = NEW.topic AND m.name = 'owner'),
        direct_role = (SELECT COALESCE((SELECT role FROM standing_topics s WHERE s.topic = r.id), CASE WHEN r.work IS NULL
              AND (SELECT COUNT(*) FROM subscriptions m WHERE m.topic = r.id) = 2
              AND EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner')
              AND NOT (EXISTS (SELECT 1 FROM triage_notes n WHERE n.post = r.id)
                       AND EXISTS (SELECT 1 FROM json_each(r.tags) j WHERE j.value <> 'owner'))
             THEN (SELECT m.name FROM subscriptions m WHERE m.topic = r.id AND m.name <> 'owner')
        END) FROM posts r WHERE r.id = NEW.topic)
    WHERE root = NEW.topic;
END;

CREATE TRIGGER topic_last_triaged AFTER INSERT ON triage_notes BEGIN
    UPDATE topic_last SET direct_role = NULL
    WHERE root = NEW.post
      AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = NEW.post)
      AND EXISTS (SELECT 1 FROM posts r, json_each(r.tags) j WHERE r.id = NEW.post AND j.value <> 'owner');
END;

CREATE TRIGGER topic_last_unsubscribed AFTER DELETE ON subscriptions BEGIN
    UPDATE topic_last SET
        owner_sub = EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = OLD.topic AND m.name = 'owner'),
        direct_role = (SELECT COALESCE((SELECT role FROM standing_topics s WHERE s.topic = r.id), CASE WHEN r.work IS NULL
              AND (SELECT COUNT(*) FROM subscriptions m WHERE m.topic = r.id) = 2
              AND EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner')
              AND NOT (EXISTS (SELECT 1 FROM triage_notes n WHERE n.post = r.id)
                       AND EXISTS (SELECT 1 FROM json_each(r.tags) j WHERE j.value <> 'owner'))
             THEN (SELECT m.name FROM subscriptions m WHERE m.topic = r.id AND m.name <> 'owner')
        END) FROM posts r WHERE r.id = OLD.topic)
    WHERE root = OLD.topic;
END;

CREATE TRIGGER topic_page_changed AFTER UPDATE OF topic, kind, detail, sender, reply_to ON posts BEGIN
    UPDATE topic_last SET (last_id, closed_id) =
        (SELECT last_id, closed_id FROM topic_page_facts f WHERE f.root = topic_last.root)
    WHERE root IN (OLD.topic, NEW.topic, OLD.id, NEW.id)
       OR root IN (SELECT p.topic FROM posts p WHERE p.reply_to = NEW.id AND p.kind = 'answer');
END;

CREATE TRIGGER topic_page_deleted AFTER DELETE ON posts WHEN OLD.topic IS NOT NULL BEGIN
    UPDATE topic_last SET (last_id, closed_id) =
        (SELECT last_id, closed_id FROM topic_page_facts f WHERE f.root = topic_last.root)
    WHERE root = OLD.topic;
END;

CREATE TRIGGER topic_page_posted AFTER INSERT ON posts WHEN NEW.topic IS NOT NULL BEGIN
    UPDATE topic_last SET (last_id, closed_id) =
        (SELECT last_id, closed_id FROM topic_page_facts f WHERE f.root = topic_last.root)
    WHERE root = NEW.topic;
END;

CREATE TRIGGER topic_page_read AFTER INSERT ON reads BEGIN
    UPDATE topic_last SET read_id = NEW.post WHERE root = NEW.topic;
END;

CREATE TRIGGER topic_page_reread AFTER UPDATE OF post, topic ON reads BEGIN
    UPDATE topic_last SET read_id = COALESCE((SELECT post FROM reads WHERE topic = root), 0)
    WHERE root IN (OLD.topic, NEW.topic);
END;

CREATE TRIGGER topic_page_unread AFTER DELETE ON reads BEGIN
    UPDATE topic_last SET read_id = 0 WHERE root = OLD.topic;
END;

CREATE TRIGGER wait_sequences_commitment AFTER INSERT ON commitments BEGIN
    INSERT INTO wait_sequences (kind, ref, after_seq)
    SELECT 'commitment', NEW.id, COALESCE(MAX(seq), 0) FROM events;
END;

CREATE TRIGGER wait_sequences_question AFTER INSERT ON posts
WHEN NEW.kind = 'question' BEGIN
    INSERT INTO wait_sequences (kind, ref, after_seq)
    SELECT 'question', NEW.id, COALESCE(MAX(seq), 0) FROM events;
END;

CREATE TRIGGER work_events_no_delete BEFORE DELETE ON work_events
BEGIN
    SELECT RAISE(ABORT, 'work_events is append-only');
END;

CREATE TRIGGER work_events_no_update BEFORE UPDATE ON work_events
BEGIN
    SELECT RAISE(ABORT, 'work_events is append-only');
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

CREATE VIEW between_keys_now AS
SELECT k.member, CASE WHEN n.none THEN 'none' ELSE k.place END AS place, k.root, k.last_id
FROM topic_page_keys k JOIN topic_last l ON l.root = k.root
JOIN (SELECT 0 AS none UNION ALL SELECT 1) n
WHERE k.mine = 0 AND (k.place = '' OR k.place LIKE 'w:%')
 AND (n.none = 0 OR (k.place = '' AND l.work IS NULL))
 AND (EXISTS (SELECT 1 FROM posts r WHERE r.id = k.root AND r.sender <> 'yardd' AND r.kind NOT IN ('event','closed'))
  OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = k.root AND p.sender <> 'yardd' AND p.kind NOT IN ('event','closed')));

CREATE VIEW board_post_rows (id, title, text) AS
SELECT id,
       coalesce(title, CASE WHEN length(CAST(line AS BLOB)) > 140
                         THEN CAST(substr(CAST(line AS BLOB), 1, 137) AS TEXT) ELSE line END),
       coalesce(text, '')
         || coalesce((SELECT ' ' || group_concat(f.name, ' ') FROM files f
                      WHERE f.post = q.id AND f.removed = 0), '')
FROM (
    SELECT id, title, head, text, trim(substr(head, 1, instr(head || char(10), char(10)) - 1)) AS line FROM (
    SELECT p.id, p.title,
           CASE WHEN p.kind = 'question' AND json_valid(p.body)
                THEN coalesce(json_extract(p.body, '$.title'), '')
                ELSE p.body END AS head,
           CASE WHEN p.kind = 'question' AND json_valid(p.body)
                THEN (SELECT group_concat(t.value, ' ') FROM json_tree(p.body) t
                      WHERE t.type = 'text')
                ELSE p.body END AS text
    FROM posts p
    WHERE p.kind NOT IN ('event', 'closed')
    )
) q;

CREATE VIEW board_ticket_rows (id, title, text) AS
SELECT id, 't-' || id || ' ' || title, body FROM tickets;

CREATE VIEW console_general_visible_now AS
SELECT l.root, l.last_at FROM topic_last l JOIN posts r ON r.id = l.root
WHERE l.work IS NULL AND l.owner_sub = 1 AND l.direct_role IS NULL
  AND (r.sender <> 'yardd'
    OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id
               AND p.kind NOT IN ('event', 'closed') AND p.sender <> 'yardd')
    OR (r.kind = 'alert' AND NOT EXISTS
        (SELECT 1 FROM posts e WHERE e.topic = r.id AND e.kind = 'event'
         AND ((e.sender = 'yardd' AND e.detail = 'card resolved')
           OR (e.sender = 'owner' AND e.detail = 'alert dismissed'))))
    OR (r.kind IN ('question', 'park') AND NOT EXISTS
        (SELECT 1 FROM posts c WHERE c.topic = r.id AND
          ((c.kind = 'answer' AND NOT EXISTS
             (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
           OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))))
    OR (NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
          ((c.kind = 'answer' AND NOT EXISTS
             (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
           OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')))
        AND EXISTS (SELECT 1 FROM posts q WHERE q.topic = r.id
          AND q.kind = 'question' AND q.addressee = 'owner'
          AND NOT EXISTS (SELECT 1 FROM posts a WHERE a.topic = r.id
                          AND a.kind = 'answer' AND a.reply_to = q.id))));

CREATE VIEW console_live_candidates AS
SELECT r.id AS root FROM posts r
WHERE r.topic IS NULL AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
AND (
  NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
    ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
     OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))
    AND NOT EXISTS (SELECT 1 FROM posts o WHERE o.topic = c.topic AND o.id > c.id
        AND o.kind = 'event' AND o.sender = 'yardd' AND o.detail = 'thread reopened'))
  OR EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = r.id)
  OR EXISTS (SELECT 1 FROM reads d CROSS JOIN posts p ON p.id = d.topic
      WHERE d.marked IS NOT NULL AND COALESCE(p.topic, p.id) = r.id)
  OR (EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = r.id AND m.name = 'owner')
      AND (EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id AND p.sender <> 'owner'
                    AND p.kind NOT IN ('event', 'closed') AND p.turn = 0
                    AND p.id > COALESCE((SELECT d.post FROM reads d WHERE d.topic = r.id), 0)
                    -- In a stand-up only what is for the owner, as
                    -- `TELLS_OWNER` says it (D-1503-1).
                    AND (NOT EXISTS (SELECT 1 FROM standups s WHERE s.topic = r.id)
                      OR p.id = (SELECT s.summary FROM standups s WHERE s.topic = r.id)
                      OR p.addressee = 'owner'
                      OR EXISTS (SELECT 1 FROM json_each(p.tags) WHERE value = 'owner')
                      OR EXISTS (SELECT 1 FROM posts o WHERE o.id = p.reply_to AND o.sender = 'owner'))
                    AND (EXISTS (SELECT 1 FROM standups s WHERE s.topic = r.id) OR p.id > COALESCE((SELECT c.id FROM posts c WHERE c.topic = r.id AND
                      ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
                       OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')) ORDER BY c.id DESC LIMIT 1), 0)))
        OR EXISTS (SELECT 1 FROM posts p JOIN reactions x ON x.post_id = p.id
                    WHERE (p.id = r.id OR p.topic = r.id) AND p.sender = 'owner' AND x."by" <> 'owner'
                    AND x.at > COALESCE((SELECT d.at FROM reads d WHERE d.topic = r.id), 0)
                    AND x.at > COALESCE((SELECT c.at FROM posts c WHERE c.topic = r.id AND
                      ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
                       OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')) ORDER BY c.id DESC LIMIT 1), 0))))
);

CREATE VIEW recent_keys_now AS
SELECT l.root, l.last_id FROM topic_last l JOIN posts r ON r.id = l.root
WHERE l.owner_sub = 1
  AND EXISTS (SELECT 1 FROM topic_page_notice_visible n WHERE n.root = l.root)
  AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = l.root)
  AND (r.turn = 0 OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id
       AND p.kind NOT IN ('event', 'closed') AND p.turn = 0));

CREATE VIEW topic_page_facts AS
SELECT r.id AS root,
    COALESCE((SELECT p.id FROM posts p WHERE p.topic = r.id
        AND p.kind NOT IN ('event', 'closed') AND p.turn = 0
        ORDER BY p.id DESC LIMIT 1), r.id) AS last_id,
    (SELECT c.id FROM posts c WHERE c.topic = r.id AND
        ((c.kind = 'answer' AND NOT EXISTS
            (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
         OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))
        AND NOT EXISTS (SELECT 1 FROM posts o WHERE o.topic = c.topic AND o.id > c.id
            AND o.kind = 'event' AND o.sender = 'yardd' AND o.detail = 'thread reopened')
        ORDER BY c.id DESC LIMIT 1) AS closed_id,
    COALESCE((SELECT d.post FROM reads d WHERE d.topic = r.id), 0) AS read_id
FROM posts r WHERE r.topic IS NULL;

CREATE VIEW topic_page_keys_now AS
WITH members AS (
 SELECT root, '' AS member FROM topic_last
 UNION ALL SELECT topic, name FROM subscriptions WHERE name <> ''
), places AS (
 SELECT root, '' AS place FROM topic_last
 UNION ALL SELECT l.root, CASE WHEN l.work IS NOT NULL THEN 'w:' || l.work
    WHEN l.direct_role IS NOT NULL THEN 'd:' || l.direct_role ELSE 'g' END
 FROM topic_last l WHERE l.work IS NOT NULL OR
   (NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = l.root)
    AND (l.direct_role IS NOT NULL OR EXISTS (SELECT 1 FROM topic_page_notice_visible n WHERE n.root = l.root)))
)
SELECT m.member, p.place, l.owner_sub AS mine, l.root, l.last_id, l.closed_id
FROM topic_last l JOIN members m ON m.root = l.root JOIN places p ON p.root = l.root;

CREATE VIEW topic_page_notice_visible AS
SELECT r.id AS root FROM posts r WHERE r.topic IS NULL AND (
 r.sender <> 'yardd'
 OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id AND p.kind NOT IN ('event', 'closed') AND p.sender <> 'yardd')
 OR (r.kind = 'alert' AND NOT EXISTS (SELECT 1 FROM posts e WHERE e.topic = r.id AND e.kind = 'event' AND
     ((e.sender = 'yardd' AND e.detail = 'card resolved') OR (e.sender = 'owner' AND e.detail = 'alert dismissed'))))
 OR (r.kind IN ('question', 'park') AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
     ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
      OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved'))))
 OR (NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND
     ((c.kind = 'answer' AND NOT EXISTS (SELECT 1 FROM posts q WHERE q.id = c.reply_to AND q.kind = 'question' AND q.topic IS NOT NULL))
      OR (c.kind = 'event' AND c.sender = 'yardd' AND c.detail = 'card resolved')))
     AND EXISTS (SELECT 1 FROM posts q WHERE q.topic = r.id AND q.kind = 'question' AND q.addressee = 'owner'
         AND NOT EXISTS (SELECT 1 FROM posts a WHERE a.topic = r.id AND a.kind = 'answer' AND a.reply_to = q.id)))
);

