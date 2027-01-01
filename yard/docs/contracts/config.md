## Config

- A macOS `yardd` running as `yard` refuses startup and reload when an activating role has no distinct non-`yard` account or uses a tool unsupported without a login Keychain, a host lacks `worker_token`, or either GitHub App uses `key_path`.
  The refusal names all faults and settings; reload retains the prior config.
  Inactive roles need no account; an installation with no repo and no App is accepted.
  Linux and other macOS accounts are unchanged (identities.md section 3, Mac home).

- `[repos.<name>] access_only` is a boolean, default `false`, file only and never role-set.
  It keeps the repo's existing required keys and token access, but disables factory automation and its GitHub reads.
  Loading never consults stored work.
  Existing jobs finish and save, then the pass releases its claim, lane and slot wait without starting another job; tickets and worktrees remain.
  Requested closes use the unconfigured-repo close path without GitHub.
  Repo conditions and alerts resolve on the first tick and retained main/release state is unused and omitted from views.
  `ticket new` and issue import refuse with the repo and `access_only`.
  Status exposes `access_only_repos[]` and `<repo>: access only`; existing tickets remain listed.
  Clearing the key on normal reload resumes saved work and fresh reads, independently of a stored repo pause.
  See repos.md section 2.

- `[network]` and `[hosts.<name>.rented]` configure rented lane hosts as specified in machines.md section 5.
  They require a known rental and private network, a worker listener, a positive finite monthly limit and an idle time of at least one minute; the service host and a host with a worker token cannot be rented.
  Keys are validated but not read at load.
  Doctor checks that only `yardd`'s user can read each key, that each service answers, that each host's price can be read, and that `worker_lease_secs` and 10 minutes more fit the account's longest deadline.
- `[rentals.<name>]` and `[check_machines]` configure opt-in check machines as in machines.md, Check-machine settings.
  Loading checks references, limits and credential file names but never reads a rental key; with `enabled` true, a listed repo's check that would wait goes to a machine (machines.md, Sending a check).
  Machine-only `env` (default empty) never enters local `check_env`; `need_free_gb` (default 32, nonzero decimal GB) is the preparation floor.

- `[github]` (`docs/design/setup.md` section 8): may be left out while `[repos]` is empty; a repo with no `[github]` fails config load.
  With none, no App key is loaded and nothing calls GitHub (no poll, and no wait condition, alert or repeated log line about it); `yard gh-token`, and `yard deploy` when it would read yard's own repo, exit non-zero saying `GitHub is not connected`; `yard doctor` and `yard check-perms` print `GitHub: not connected yet` as a note and still pass.
  A configured `key_credential` whose content, trimmed, is `not-connected` (what `yardd.service` sets for a key file that is not there) is a missing key: `yardd` exits at start naming the credential and `/etc/yard/credentials`.
  One that holds no PEM RSA private key stops it too, saying what is wrong and never quoting the file, and a reload refuses it.
- `[roles] standup_chair` and `standup_wait_minutes` (default 30, at least 1) sit in `[roles]` beside the roles' tables (`docs/design/roles.md`, section 4).
  A chair named that has no `[roles.<name>]` table fails config load.
  Unset, the chair is the one role with a table; with two or more, config load fails naming the key and the roles; with none, there is no chair.
- Shared charter groups (`roles.md` section 6): `[shared_charters.<group>]` names `members` and a `charter` file relative to the config.
  The file must be readable and nonempty, each member must be configured and occur in only one group, and their effective `prompt_cache` values must agree.
  A member's charter file is its role part, so it need not contain `## May decide`; the shared charter is not changed by the per-role charter-apply command.
  Common and member text together fit the role's charter budget.
  Unconfigured roles retain the existing checks and layout.
- `[roles.<name>.owner_threads]` also accepts optional `prompt_cache`, `5m` or `1h`; invalid values fail config load.
  It overrides wake cache for covered threads on each model and those sessions use the harness TTL for size-independent resume, including after a recorded `5m` run.
  Absent the key, existing cache and session-age rules apply.
- `[roles.<name>.owner_threads]` (roles.md section 1): optional, with required `start` (`model`, `opus`, or a supplied `haiku` or `sonnet`) and optional `haiku`, `sonnet` and `opus` model steps.
  `model` names the role's own model; `opus` names its entry when present, otherwise the role's own model.
  An `opus` entry is refused when the role's model is Claude.
  Unknown keys, missing start entries, non-Claude names (not beginning `claude-`), and entries refused as role models fail config load.
  It is independent of `wake_models`.
  It picks the model of the owner's own threads (roles.md section 10, "Owner threads"); migration `202612261300_owner_threads` keeps a run's thread in `activations.owner_thread` (the root post) with the role's `model` then in `owner_normal`, and such a session's `wake_key` names its owner-thread entry.
- The owner's thread picks (console-api.md, "Model picks"; migration `202612272141_thread_picks`).
  `thread_picks` holds one row for each thread root the owner set a pick on: `model` and `effort`, each `auto` until set.
  Run selection reads it (roles.md section 10, "The owner's pick").
  Only covered owner threads and lane sessions compare recorded models without effort for session age; other role sessions compare the full recorded model.
  Migration `202612290001_thread_pick_runs` adds `activations.picks`, on a run of a covered thread the recorded models each pick named at its start (null on any other), `activations.repick`, 1 once a message changed the pick under the run, and `sends.repick`, 1 on each such message.
- `thread_moved`: one row of `thread_moves` for each thread a role moves to `model`, unique by role and root: `role`, `root` (post), `activation` (the run that handed up or was sent what needs `model`, else the first run that needed it), `reason` (`asked`, `corrected`, `required`, `repeated_error` or `run_failed`; the last two are read from the job's `Usage::repeated_error_at`, which the builtin supervisor writes as `record.json`'s `yard.repeatedErrorAt`, the time the repeat was seen,, and `Usage::failure`, when the activation ends; roles.md section 10), `from_model`, `to_model` and `at` (`Store::thread_moves`).
  The same fields go on the audit record as the action `thread_moved`, by `yardd`: in the same transaction when that run has ended, else in the transaction that ends it, after a `repeated_error` seen earlier in it has replaced the reason and `at`.
  It is not a ticket event, since a thread has no ticket.
- `[roles.<name>.wake_models]` (roles.md section 1 and section 10, "The model of a session"): `reminder`, `alert`, `status`, `status_prep`, `post`, `topic`, `wake_on` and `park.<reason>`, each in the form of `model`.
  A topic without an entry falls back to `post`; the owner and ratification safeguards still require the role's model, as does a preparation run that includes a refused command.
  An unknown key, an unknown park reason, or an entry `model` would be refused for fails config load.
- Models by wake reason (roles.md section 10, "The model of a session"; migration `202612250100_wake_models`).
  `activations.owner_caused` is 1 when an owner's post, answer or decision caused the run, and `activations.owner_again` when one arrived while it ran, carried to the run that follows.
  `sessions.wake_key` is the `wake_models` key the session's model came from, `normal` once on the role's `model`, NULL before its first run; the migration set `normal` on each session that had run.
  `commitments.normal_model` is set by `yard commitment add --normal-model` and `yard commitment mark <id> --normal-model` (`--clear` undoes it).
  An activation's `model` is that of the run, and may be set again as it starts, before its job is launched.
- Handing a cheaper run's subject to the normal model (roles.md section 10, "Boundaries"; migration `202612251800_hand_up`).
  `yard activation hand-up --why <line>` sets `activations.hand_up`, and with `--corrected` also `activations.corrected`; `activations.wake_model` is 1 while the run is on another model than the role's `model`, and `activations.to_normal` when something that needs `model` was sent into it.
  Either of the last two, or `activations.repick`, ends the run with one following run in place of a restart or resume; `activations.handed_from` on that run names the one that left it the subject.
  `sends.hand_over` marks such a message: the job runner is given it with `harness::NO_MORE_TURN` in front and yard's line (`briefs/hand-over-message.md`) after it.
  A send with `sends.repick` too has `briefs/repick-message.md` after it instead.
  The supervisor takes the mark off and, unless the message is given mid-run, answers `held` and never gives it in a further turn.
- `[roles.<name>] ratifier` (roles.md section 2b): the role that takes the role's major decision in its own area when `--to` is left out.
  Unset, it is the chief of staff, the role with `chief = true` (D-1708-1).
  The chief itself has no default and needs `--to`, and so has every role when no role is the chief.
  A ratifier that is the role itself or not a configured role fails config load.
- `[repos.<name>] role` (repos.md section 2; parks.md section 2; D-1064-1): the role that owns the repo, required.
  It takes every park of the repo's tickets that no fixed route and no role's `parks` list takes, and triages the repo's imported issues unless `[repos.<name>.import] triage` names another.
  A repo without it, or one naming a role that is not configured, fails config load naming the repo.
- `[questions]` (pipeline.md section 2): `design`, `process` and `tools`, each a configured role, takes a `question` park of that kind before a role whose `parks` lists `question`; unset, the park goes as any reason does, to a listing role, else the repo's role.
  Another key, or a role not configured, fails config load.
- `[skills]` (skills.md): optional.
  `repo = "<owner>/<name>"`, the GitHub repo of the owner's skills pack, which need not be in `[repos]`.
  Kept: file only, in force at `yard config reload`, which also reads the pack.
  Unset: no pack is read, `yard skill` says so and exits non-zero, and no brief names it.
- `[alerts]` (console-api.md (Alerts a role acts on)): every role key takes a role's name or a list of names, the first taking the alert and the rest a copy; beside the five role alerts, `yardd` (unset: `host`'s; parks.md section 1), `main`, `release`, `workflow_failed`, `ci` and `check_outside_main` (unset: the repo's role, `[repos.<name>] role`, alone), `quota` and `github` (unset: the chief of staff), `fit` (unset: `host`'s), `stall` and `churn` (unset: the role of the ticket's repo, alone, whether or not a `coordinator` is configured; D-1598-1) and `idle` (unset: the chief of staff), the last three being the watch's (pipeline.md section 8), route the wait conditions' alerts and the dispatcher's red check outside main; `github` also routes the low-allowance warning.
  The five role alerts' keys, unset, also name the chief of staff.
  The chief of staff here is the role with `chief = true`, alone; with no such role, it is the role `[tickets] unknown_filer` names (D-1708-1).
  A name not configured, or an empty list, fails config load.
  No role is built in: the configured roles are the `[roles.<name>]` tables and nothing else, so a config with no such table fails to load, since `[tickets] unknown_filer` and each repo's `role` must name one (D-1708-1).
- `[status] every_hours` (default 4; 0 turns the schedule off) and `yard status --note <repo> [--by <name>]` (roles.md section 3, The status note; t-1181, D-1181-1; migrations `202612210401_status_notes` and `202612210402_status_note_marks`, table `status_notes` and subject kind `status`; t-1772, D-1772-1; migration `202612251121_status_prep`, table `status_preps` and subject kind `status_prep`; table `wait_sequences` keeps the newest event seq as each question post and commitment is written, so whether one was made after a park's release follows write order): every `every_hours`, at the activations tick, `yardd` queues one `status` activation for the role of each repo in `[repos]` that has had pipeline activity since its last note, the role having activations on; any other repo is skipped with no word.
  `yard status --note <repo>` is open to a role, the owner and admin, a lane refused, under every `enforce` value; it takes no `--role`, `--doing` or `--waiting`.
  It queues the note's activation and prints its id (`A-<id>`; JSON `{activation, repo, preparation}`), without waiting for the post; it is refused, writing nothing and naming the reason, when the repo has no role, its role has activations off, or its last note or preparation run is still queued or running.
  When the role has a park or a repeated failure to handle first, either start queues a `status_prep` activation instead, the preparation run: the command prints its id and that the note follows it, `preparation` is true, and the note is queued when that run ends, whatever its end.
  The note's row, written when the note is queued, resets the repo's clock.
- `[jobs]` helper output settings (harness.md, Bounded helper output files): `output_max_files` (default 40), `output_max_mb` (default 4 MB per file), `output_total_mb` (default 32 MB per job), `output_keep_days` (default 7).
  Each value is a positive integer; zero, negative, non-integer or malformed values fail config load.
  Yardd resolves collection limits into launch `outputs: {files, mb, total_mb}`; output retention is on yardd's host and independent of session-log retention.
- `[session_log]` (`docs/design/harness.md` section 3): `keep_days` (90), `remove` (regular expressions, default none; one that does not compile fails config load), `tool_input_max_bytes` (2,000), `tool_result_max_lines` (20).
  An order carries all but `keep_days` to the supervisor.
- Operating settings (`docs/design/settings.md`): `yard set <key> <value> --why <text>` (value as TOML; `--why` at most 200 bytes), `yard set <key> --clear --why <text>`, `yard set <repo key> <value>|--clear --dry-run` (prints the old and new state, writes nothing) and `yard settings [--json]`, for every role and admin, never a lane or a worker, under every `enforce` value.
  The keys today: `models.<step>` and `models.<step>.<tier>`, `roles.<name>.model` (a role with a `[roles.<name>]` table), `jobs.job_timeout_secs` and `jobs.check_timeout_secs` (60 to 86400), `waits.alert_after_minutes`, `waits.ci_minutes`, `parks.absent_minutes`, `service.host_alert_secs`, `repos.<name>.ci_start_minutes`, `repos.<name>.fix_cancel_after_secs`, `repos.<name>.share_milestones`, `repos.<name>.share_percent`, `repos.<name>.pr_title`, `repos.<name>.commit_message`, `repos.<name>.overlap_wait_minutes` and `repos.<name>.failure_group_hours` (a role sets a `repos.<name>.*`
  key only for a repo it owns, under every `enforce` value; settings.md, Repo settings), `alerts.owner_after_minutes` and `alerts.present_minutes` (each at least 1), `alerts.host`, `alerts.github_repo`, `alerts.ci_queued`, `alerts.activation_failed`, `alerts.token_cap`, `alerts.yardd` (a configured role), `store.wait_days` (1 to 90), `store.github_call_days` (at least 1), `merge_lock_lease_secs` (60 to 600), `service.lane_wait_move_secs` (0, which turns the move off, or 300 to 86400), `service.pages` (true or false), and with a `[console]` table `console.file_max_bytes` (1024 to 104857600), `console.files_max_total_bytes` (up to 10737418240, and at least `console.file_max_bytes` in force) `console.file_kinds` (a non-empty list of the kinds the console knows, each once) and `console.stuck_minutes` (at least 5), `console.silent_minutes` (10 to 1440), `console.yardd_replies_to` (a configured role) and `console.workflow_diff_max_lines` (at least 20), and `limits.pass_errors` (1 to 20), `limits.no_progress` (2 to 20), `limits.merge_refusals` (1 to 50), `limits.spend_factor` (1 to 20), `limits.saved_work_days` (at least 1), `limits.git_timeout_secs` (30 to 7200) and `limits.github_timeout_secs` (5 to 300); the repo-key list is extended below.
  Any key outside these groups is refused, naming the list.
  Four `limits` keys are one-way: a role may set `pass_errors`, `no_progress`, `merge_refusals` or `spend_factor` at or below the file's value, never above it, and `saved_work_days` at or above it, never below, which is refused naming the file's value; admin and the owner are not bound by it, and at start a role's stored value above the file's is ignored.
  The upload checks read the file keys in force.
  A set model list names models only: each takes its whole entry from `[[models.pool]]` (one row per model name, else the load fails), else from the one entry the file's `[models]` and `[roles.<name>] model` lists give it; a name the file lacks, or whose entries differ with no pool row, is refused.
  A value is held to its bound, then the file with every set value applied is checked as a load checks it; a refusal gives that message and writes nothing.
  A value set by the configured chief (`chief = true`) is changed or cleared only by that chief, admin or the owner; one set by admin or the owner from the console (`POST /api/settings`) is changed or cleared only by admin or the owner.
  A refusal names the setter and time, and the lock covers the overlapping model keys.
  A key in force is the set value, else the file's: the dispatcher reads it at each tick and a pass when it starts, so a running job keeps what it started with.
  At start each stored value is checked alone against the file, then table by table with those taken; one that fails is marked ignored (`yard settings` shows why) with `setting.ignored`, and `yardd` starts.
  A file that fails alone still fails the start.
- Repo settings (settings.md, Repo settings; built through t-2046): a role sets or clears only its own repo's operating keys, under every `enforce` value.
  Alone: the earlier keys plus `pull_requests.labels`, `split_lines`, `merge_method`, `close_issue`, `file_flake_tickets`, `alert_workflows` (whole inline-table arrays).
  `deep_paths` must preserve every exact file entry, with or without a decision; retaining all entries now in force needs none, dropping a previously added one, including by clear, needs one.
  Setting either `pull_requests.draft` or `pull_requests.draft_checks`, or clearing it when the value in force changes, needs a ratified decision.
  Every other repo key is refused; repo rules name repo-policy.md section 3.
  Chief-set values remain protected from other roles; admin- and owner-set values remain protected from all roles.
- A successful `yard config reload` includes `ignored: [{key, reason}]` in JSON, empty when no set values became ignored, and prints each such key and reason after the existing text.
  At start or reload, one alert names all newly ignored values and reasons to the chief, or the owner without a chief; a changed reason alone is not new (settings.md, `yard config reload`).
- `yard set --dry-run` runs every check except approval and prints old and new lines, saying when approval is needed.
  `--decision <post>` must be the caller's own post, posted as major, ratified by the authorized addressed role other than the caller, with no objection or replacement.
  It holds the exact new line as a whole line, ignoring surrounding whitespace and backticks, and was ratified strictly after the key's last `setting.changed`, including clears.
  The reusable line check reads parsed verdicts on posts, never the `decisions` table, in the write transaction.
  Supplying an unnecessary decision is refused; admin needs none.
  `yard settings`, its JSON and `setting.changed` carry `decision` (post id, null when none was needed).
- `[owner] permission_wait_secs` and `[owner] permission_open` are removed (t-1183): config load and `yard set` refuse each by name, with a message naming t-1183.
- `[limits]` (`docs/design/settings.md`), operating settings whose defaults were constants in code: `pass_errors` (default 3, 1 to 20): passes in a row that end in an error before `yardd` parks the ticket `pass_failed`; `no_progress` (default 3, 2 to 20): equal events in a row before `no_progress`; `merge_refusals` (default 5, 1 to 50): merges GitHub refuses before `merge_refused`; `spend_factor` (default 8, 1 to 20): the spend brake's multiple of the median, written as `factor` in `spend.stopped`; `saved_work_days` (default 30, at least 1), `git_timeout_secs` (default 600, 30 to 7200) and `github_timeout_secs` (default 30, 5 to 300); these last three are parsed and not read yet, so constants of 30 days, 600 s and 30 s are in force (settings.md).
  `[service] lane_wait_move_secs` (default 1800) is 0 or 300 to 86400.
  `[service] pages` (default true) is true or false.
  A value outside its bound, or an unknown key, fails the load.
  A pass reads them once when it starts, so a running job's parks keep the values it started with and the next pass takes a set value (D-265-1).
- `[service] own_repo = "<owner>/<name>"` (worker.md section 9a; P-11806): yard's own repo, the one a deploy works in and `deploy pick` reads with no `--repo`.
  Optional; unset, the one repo served, and with several `deploy start` refuses.
  A name with no `[repos]` table fails config load.
  `yard config reload` takes it with no restart.
- `[service] role_move_after_minutes` (default 15, at least 1): how long a host's worker may be gone before `yardd` moves the waiting threads of a role with a `hosts` list off it (`docs/design/role-machines.md`, section 5).
  0 fails the load.
- `[service] tick_secs` (default 30): the most the dispatcher pauses between ticks, the backstop for what nothing signals.
  The least it pauses after a tick when a wake signal ends the pause early is fixed at 2 seconds, capped at `tick_secs`.
  What raises the signal, and how wakes coalesce: `docs/design/pipeline.md` section 7.
- A long tick (D-1694-1).
  Once the dispatcher's tick has run for 5 minutes (`LONG_TICK_MINUTES` in `src/dispatcher/progress.rs`, a constant with no config key), counted on the monotonic clock from that tick's start, `yard status` prints `dispatcher: this tick has run <age>, now <step>` under the launching lines, with the step in plain words ("reading main's CI"), and its JSON has `long_tick: {running_secs, step}`, else null.
  Both are read from memory shared with the dispatcher, so a stuck step need not write anything.
  The line goes when the tick ends, also in an error or a panic; the pause between ticks never counts, and nothing alerts.
- A stopped or stalled dispatcher (D-2603-2).
  The same shared memory keeps when the last tick ended, `yardd`'s start before the first; a tick that ends in an error or a panic counts.
  While no tick runs, none has ended for 5 minutes, or for twice `[service] tick_secs` when that is longer, and yard is not paused, `yard status` prints `dispatcher: stopped: no tick has finished since <time>`; its JSON gains nothing.
  `GET /api/system`'s `stalled` and the nav state `stalled` also cover a running tick past the 5 minutes, with its step, which is never called stopped (console-api.md).
  Both go when a tick ends, and nothing alerts.
- `[console] stuck_minutes` (default 60, at least 5; a lower value fails the load), an operating setting: how long a job runs before System calls it stuck.
- `[store] wait_days` (default 90, from 1 to 90; a value outside fails the load): how many days closed rows of `ticket_waits` and ended rows of `ticket_blocks` are kept (`docs/design/worker.md`, section 6b; `docs/design/parks.md`, section 5a).
- `[store] github_call_days` (default 30, at least 1; 0 fails the load): how many days a row of `github_calls` is kept.
  The dispatcher deletes older rows once a day, except each App's last row that reported a budget (t-350, D21).
- `[owner] once_days` (default 7, at least 1; 0 fails the load), a kept setting: days a `once` owner answer on a topic, and a `pending` one, holds before it is `expired`, counted from when it was written (`docs/design/identities.md`, section 4a).
- `[repos."<owner>/<name>"] open_pr_limit` optionally caps new starts at the lower of this positive value and the connected serving hosts' lane count; unset uses the lane count.
  It can be set live and applies next tick (docs/design/order.md section 3).
- `[repos."<owner>/<name>"] milestones` (a list of names) is read once, to rank the store's `milestones` at the first open after migration `202612112000_milestones`, and not after.
  The config still loads with it, a name listed twice included, and `yard doctor` says it is no longer read.
- `[repos."<owner>/<name>"] close_issue` (repos.md section 2): `always` (default), `merged` or `never`: which closes of a ticket close its issue.
  The resolution note is posted whichever it is; a close the key leaves open records no `after_merge.issue_closed`, and the sync leaves the issue open (move.md section 5).
  Any other value fails config load.
- `[repos.<name>] host_for_label = { "<label>" = "<kind>" }` (default none): a ticket carrying the label is placed only on a host of that kind, the `os` the host's worker sends in `capacity` (yardd's own for a host in process), and one carrying none prefers the other kinds; labels naming two kinds hold it, and a `host:` mark overrides it (worker.md section 6).
  A kind other than `mac` or `linux` fails config load.
- `[repos.<name>] linux_checks = ["<check>"]` (default none): Linux CI checks; a failure exclusively in these moves an eligible yardd-marked Mac ticket to an unmarked Linux host, or keeps a role-marked ticket or one that cannot move on Mac with a warning.
  The same entry in both lists fails config load.
  In both lists, `*` matches any text and all other characters, including brackets, are literal; a check matched by both lists counts as neither (repos.md section 2).
- `[repos.<name>] mac_checks = ["<check>"]` (default none): checks that run only on macOS, with the same wildcard and dual-match rules as `linux_checks`; a CI failure only in them sends the next fix job to a connected Mac host, or parks `ci_failed` with none (repos.md section 2).
  Yard's `check-macos` runs on a timer and not on pull requests, so it reaches a pushed head only when started by hand (t-2337).
- `[repos.<name>] generated = [{ paths = "<glob>", regenerate = "<command>" }]` (repos.md section 2; t-838): generated files and the command that writes them, default none.
  `paths` is a glob as `merge_uncounted`'s; an empty `regenerate`, a glob that does not parse or an unknown key fails config load.
  A glob that matches no file `git ls-files` lists in the repo's clone is a warning at load and at `yard config reload`, not a refusal; a host with no clone checks nothing.
- At worker registration, worktree cleanup skips tickets with listed pending or running jobs.
  A failed removal logs the ticket and paths, leaves it for later retry and does not disconnect the worker (repos.md section 2; worker.md section 5).
- `[repos.<name>] split_lines` (repos.md section 2; t-955): default 800, at least 1 (0 fails the load).
  A questions job estimating more lines ends with a split, and a branch over twice it parks `too_big` at PR open.
- `[repos.<name>] overlap_wait_minutes` (default 240; repos.md section 2; t-948): how long a conflict waits for an overlapping ticket ahead before it is repaired anyway, recorded as `merge.overlap_done` `timeout`; a stale failure after the waiting ticket's reviews may end the wait sooner as `failed`.
  Values under 60 minutes still time out first.
- `[repos.<name>] ci_verdict` (ci-throughput.md section 1, Settings): unset (the checks decide, as before), `"known_failing"` or `"strict"`; changes with `yard config reload`.
  `[repos.<name>] ci_test_jobs = [{ job = "<job name>", artifact = "<suite>-junit-<os>", parts = ["<part name>"] }]` names each test job, its artifact holding `junit.xml` and `binaries.json`, and its optional parts (default empty); the list itself defaults to none.
  Part names must be unique and cannot also be test job names.
  A failed part is judged by its failed test job's report in the same run, retaining the test job's identity; otherwise unsuccessful parts remain failures (ci-throughput.md section 1, Prerequisites).
- `[repos.<name>] quiet_close = { days = <n>, base_runs = <m> }` (move.md section 4a): `days` required, `base_runs` default 0; absent, no ticket closes `quiet`.
- `[repos."<owner>/<name>"]` takes `pr_title` (default `"{title}"`) and `commit_message` (default: the PR's title), templates over `{id}`, `{title}` and `{issue}` (the bare issue number) for the PR's title and the squash commit's subject before ` (#N)` (`docs/design/repos.md`, section 2).
  An unknown placeholder fails config load.
  The text is made one line, trimmed and cut at 80 characters.
  A template naming `{issue}` on a ticket with no linked issue parks `no_issue` at the step that fills it.
  Each is read from the config in force at the PR step and the merge, so `yard config reload` changes it.
- `[repos."<owner>/<name>".release_hold]` (order.md (A red release run holds merges)): `workflow` (the workflow's file name, such as `release.yml`; required), `events` (the run events that may count; default `["schedule", "workflow_dispatch"]`), `jobs` (job names a run must each have, by the whole name or its start, with a conclusion other than `skipped`, to count; default none: every run of a listed event counts).
  Absent, no release run holds anything and none is read.
  A `release_hold` with no or a blank `workflow`, an empty `events`, or an empty name in `events` or `jobs` fails config load, naming the key.
- `[[repos."<owner>/<name>".alert_workflows]]` (order.md (A failed listed workflow starts the repo's role)): `workflow` (required, no `:`), `events` (default as `release_hold`'s) and `jobs` (asked of a green run only).
  Config load fails on a blank `workflow`, an empty `events`, an empty name in `events` or `jobs`, a workflow listed twice, or the workflow of `release_hold`, naming the key.
- `[repos."<owner>/<name>".second_review]` (`docs/design/move.md`, A second review for named paths): `paths` (path prefixes, matched by whole components as `deep_paths` are; default none), `role` (required, not blank) and `check_paths` (prefixes whose change changes what a required check does; default none).
  Whatever `check_paths` holds, a change under `.github/workflows/` always changes what a required check does.
  The files a required check runs are also the first word of the repo's `check`, `check_build`, `check_test`, `check_tests`, `format` and `merge_check` when it holds a `/` and is not absolute (`./` dropped); yard reads no further into a command.
  An empty prefix or a blank `role` fails the load naming the key.
  A pushed head whose diff touches `paths` waits at merge with reason `merge` and cause `second_review` until a second review ends with no open finding, or `role` approves the head.
  Under `[models] review_family = "different"` (models.md section 1) that review is by a model family none of the ticket's build, fix and first review jobs used (a failed first review attempt included), and it stands only while its family wrote no fix after it.
  Under `"prefer_different"` it takes the first usable entry of such a family, else one of a first reviewer's family that wrote nothing, else an author's, and whichever ran it, it stands and a later fix does not void it (move.md section 10); one that touches a check file waits for `role`'s approval whatever the paths.
  The review takes the `review` list; under `"different"`, with no family left the wait's detail says no third model family is configured, until `role` approves, and under `"prefer_different"` it waits only as any review does, when no entry is usable.
  `yard status` lists each such ticket on a `merge waits on a second review:` line and as `second_review[]` (`ticket`, `detail`, `since`).
  Absent, no head waits for one.
- `[[repos."<owner>/<name>".host_checks]]` (`docs/design/repos.md`, section 2; t-917): `name`, `host`, `paths` (globs) and `command`, all required, and optional `after` naming a CI check.
  A blank `after` fails load.
  At `wait_ci`, a host check with `after` starts only once the named check's latest run on the pushed head succeeds, is skipped or neutral; all entries with that name must pass when several are reported.
  An already running host check is adopted.
  Merge ignores `after`, and the receipt key excludes it.
  A blank one, an empty `paths`, a bad glob or a repeated `name` fails the load naming the key.
  A ticket not built on `host` whose pushed head's diff with the base touches `paths` runs `command` on `host` (`OtherHosts` in `src/conductor/drive/host_checks.rs`, given the conductor by the service) as a check job in a scratch checkout of the pushed head there (`GitCall::ScratchCheckout`, apart from the ticket's worktree), under that host's build slot, at its CI wait and again at merge unless a receipt for head, base, name and command is kept.
  A failure records `check.failed` and `host_check.failed` for the pushed head, and the first fix runs on the ticket's own host, told the check and its host; a failure of the same check `name` on a later head after a done build or fix job, since the last unpark with a ruling, or one of a ticket already marked for `host`, marks the ticket for `host` (the t-823 placement), so the fix round runs there; one that cannot then be marked parks `ci_failed` with `seen` naming the check, the host, the last 20 lines and why; a run with no result parks `job_failed`; a host not connected or not configured parks `environment` naming the host and the check, and an unpark runs it again; no free slot is `Wait::HostCheck` (reason `merge`, cause `host_check`).
  A conductor with no `OtherHosts` (no yardd) ends as `NeedsYardd`.
  A host check records `host_check.worktree_made` (`host`) before it makes its scratch checkout, passed or not.
  The close removes the ticket's worktrees on each host so recorded (or a receipt names, for an older ticket), whether or not the repo's `host_checks` still name it, the scratch checkout with them, recording `after_merge.check_worktree_removed` (`host`); a host that does not answer is skipped and its next registration, or yardd's next tick for a host it runs in-process, removes them, and so does each tick for a host yardd runs in-process or has connected, at most 20 a tick (t-1121), which covers a ticket returned with `yard return`, whose close takes none of the conductor's steps (its own worktree, kept on the host it is placed on, stays: only its scratch checkout goes there, by `Git::remove_scratch_checkout`).
  A sweep also takes the closed tickets of a repo whose `host_checks` name the host that ran a check job and have no `after_merge.check_worktree_removed` for it, once: they predate the event and may have no receipt (t-1065).
  `yard status` lists each waiting ticket on a `merge waits on a host check:` line and as `host_check[]` (`ticket`, `host`, `detail`, `since`).
- `[repos.<name>]` takes `lanes` and `builds` (default none: the whole host), `build_mem_gb` and `build_free_gb` (default 0: only the host's floors), promised per slot hold (`docs/design/repos.md`, sections 2 and 5), `job_build_dir` (`slot`, the default, `worktree`, or `slot_copy`: `docs/design/repos.md`, Builds inside a job's session take a slot too) and `cache_max_gb` (default none), the size at which a slot's `{slot_dir}` is removed, before its next build or by the hourly sweep (`docs/design/repos.md`, section 3), `park_clean` (default unset: every tagged `target` at any depth; set, only the listed ones), the build directories relative to the worktree an idle worktree loses, an absolute path or one with `..`
  failing config load, and `park_clean_after` (default `"24h"`, `<n>h` or `<n>d`; malformed or zero fails config load, naming the key), how long a park keeps them (`docs/design/repos.md`, section 3, Idle worktrees).
  `check_env` values take the placeholders `{slot}`, `{cache}` and `{slot_dir}` (`docs/design/repos.md`, section 3).
- `worker.toml` takes `[[disks]]` (`path`, `min_free_gb`; the lanes disk, `worktrees`, is guarded at 20 GB unless an entry names it), `min_avail_mem_pct` (default 10), `max_mem_pressure` (default none; Linux only), `clear_below_gb` (default 30: below the higher of it and the lanes disk's `min_free_gb` on the lanes disk, idle worktrees' build output is cleared before a launch, so a host its disk guard holds still clears; a value under the floor loads but has no effect, and `yard doctor` says so for a host in process, and for a worker with `--worker <worker.toml>` run where the file is) and `check_env` (default none), entries appended after the order's own `check_env` when the runner launches a check: a name the check inherits, or `NAME=value`, which sets it and overrides the repo's, such as `CARGO_BUILD_JOBS=2`.
  These keys take a restart of the worker.
  A host that runs in process takes the three guard keys in `[hosts.<name>]`, as `[[hosts.<name>.disks]]`, `min_avail_mem_pct` and `max_mem_pressure`, read against the config's `worktrees`.
  A host with a worker takes `[hosts.<name>] clear_below_gb` (`yard.toml`, unset by default), which wins over the worker's `clear_below_gb` for that host's heartbeats (repos.md section 5).
- `max_cpu_pressure` and `build_threads` (`docs/design/repos.md`, section 5), in `worker.toml` and in `[hosts.<name>]` for a host that runs in process, default none.
  `max_cpu_pressure` is the ceiling on the 10-second `some` average of `/proc/pressure/cpu`, rounded up, which the heartbeat carries as `gauges.cpu_pressure` (Linux only; a macOS host sends none and the guard never holds it): past it the host is offered no ticket and starts no build, as the wait condition `host:<name>:cpu` (a build so held waits with `build_slot` cause `guard_cpu`), and on any host that sends a reading, ceiling set or not, a build waits until 30 seconds after the last build started on the host (cause `spacing`; kept across a restart of `yardd` while that build holds its slot).
  `build_threads`, set, is each check's `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` unless its `check_env` names them; unset, a check gets the host's cores over its `builds` cap.
  A worker rereads both on `SIGHUP`; `[hosts.<name>]` takes them with `yard config reload`.
  `[hosts.<name>] test_slots` (default 0) and `test_slot_threads` (default none), for any host, a worker's too, and `[repos.<name>] test_mem_gb` and `test_free_gb` (default 0), are the test slots of `docs/design/ci-throughput.md` section 5: a split check's `check_test` runs in one with `NEXTEST_TEST_THREADS` set to `test_slot_threads`, and every check gets `YARD_FAILED_FIRST`, the tests its ticket's last failed check named, when there are any.
  `yardd` samples each connected host's `cpu_pressure` (a worker host that is not connected is not sampled) at most once a minute into `cpu_readings` (`host`, `at`, `pressure`; kept 7 days), and `GET /api/system` gives `hosts[].cpu_pressure`: `{median, p90, samples}` over those 7 days, or null with no sample.
- `[hosts.<name>] display_name` (default none) is what people see for the host: in the console data the app shows, the app, `yard status` text, notices and the posts `yard` writes.
  It is one line, not empty, else config load fails.
  `<name>` stays the host's key everywhere else: stored rows and tickets, commands and their arguments, `host:<name>` marks and conditions, JSON `name` keys, logs, config errors, the hosts a diagnosis is given to pick from, and `worker.toml`.
  A host with no `display_name` shows its key.
  `yard config reload` takes a change.
- `[hosts.<name>] worker_token` names `yardd`'s fallback copy of the worker's token, read only while no `worker:<host>` token is issued; the file need not exist.
  `[identity] worker_token_days` is at least 14, so an issued worker token starts above the worker's 7-day rotate threshold; under 14 fails config load.
  `worker.toml` `token_file` is in a directory the worker writes (`/var/lib/yard-worker/worker.token` on the box), since the worker rotates it through `<token_file>.next`.
- `worker.toml` `test_threads` (default 4) is the `RUST_TEST_THREADS` every model job the worker launches gets, set over the order's environment and the host's unless the repo's or the worker's `check_env` names it; an activation, a check and a base run get none, and 0 sets nothing.
  A Fiber job gets it through `start`'s `env` (`docs/design/worker.md`, section 6c).
  It takes a restart of the worker.
  A host that runs in process takes it in `[hosts.<name>]`.
- `[hosts.<name>] ci_released` (default half the host's lane cap in effect, rounded down), for any host, a worker's too: the most of its tickets that may wait on GitHub's checks without a lane; 0 lets none give its lane up (`docs/design/worker.md`, section 6a).
- `[hosts.<name>] role_sessions` (default none: no cap), for any host, a worker's too: the most role sessions that may run on it at once, all roles together; 0 lets none start.
  Only the placing of new work of a role with a `hosts` list obeys it (`docs/design/role-machines.md`, section 8).
- `[roles.<name>] hosts` (default none) is the ordered list of hosts the role's new work may be placed on, in place of `host`; `needs` (default none) is the system each must report, `linux` or `macos`.
  `docs/design/role-machines.md`, section 1, "A list of machines", has what load refuses.
- `yard config reload` (admin only, under every `enforce` value; it needs `yardd`; `docs/design/settings.md`) makes `yardd` read its config file again and puts it in force in one step.
  The file is loaded and given a start's checks (the places it names, its key credentials, its worker tokens, review trust); a failure is printed and changes nothing.
  A file that changes `database`, `[service] socket`, `[service] worker_listen`, `[console] listen` or `[console] time_zone`, or that adds or removes the whole `[github]` table (named `github`; this comes before the key checks), is refused, naming the key and saying a restart is needed.
  Each component of `yardd` reads the config in force at each use (`config::Live`): a request, a dispatcher tick, a pass, a delivery, a worker call.
  A running pass keeps the config it started with.
  An applied reload appends `config.reloaded` to the `audit` record (it has no ticket): `actor` the caller, `subject` the JSON object {`by`, `changed`, `roles`}, `roles` the names of the roles the file now holds, `changed` the dotted names of the file's keys that differ (`waits.alert_after_minutes`, `repos."o/r".check`; an array is one key), never their values.
  A zone the system's database lacks fails the reload's checks, as it fails a start.

- Roles in `roles.d` (roles.md (Where a role's table lives)): `roles.d/<name>.toml`, beside the config file, holds the keys of one `[roles.<name>]` table with no header, and the file's name is the role's; `roles.d/<name>.md` is its charter, which the file's `charter` key names, read against the config file's directory as every path is.
  Config load reads the config file, then each `roles.d/*.toml` in name order (subdirectories are not read); a role there is the same to every reader as one in the file.
  A file that is not one role's table fails the load naming that file; a name with a table in both places fails the load naming the role and both paths.
  A `[roles.<name>]` table in the config file still loads, with one warning per table at each load naming the role and `roles.d/<name>.toml`.
  `[roles]` itself (`standup_chair`, `standup_wait_minutes`) stays in the config file.
- `yard role add <name> --charter <file> --model <name> --max-tokens-per-day <n>` (admin only, under every `enforce` value; it needs `yardd`, and the client sends the charter's text) writes `roles.d/<name>.toml` (`charter`, `model`, `max_tokens_per_day`; every other key takes its default) and `roles.d/<name>.md`, mode 0640, checks the whole config with them and puts it in force as `yard config reload` does.
  Refused, leaving no file: a name that is not 1 to 32 bytes of `a-z`, `0-9` and `-` starting with a letter, a configured role's name, `owner`, `admin`, `yardd`, `all`, `lane`, `worker` and `review`; a charter with no `## May decide` line; a model that no `[models]` list or `[[models.pool]]` row names (its entry is copied whole); a missing `--max-tokens-per-day`; and a config that fails the reload's checks with the files, whose error it prints.
  It issues no token.
  It appends `role.added` to the `audit` record: `actor` the caller, `subject` {`name`, `by`}.
- Charter edits by decision (roles.md section 4, Decided item 9).
  `[roles] authority` names the authority file, read against the config file's directory, and `authority_max_bytes` (default 6000) caps it; config load fails naming `authority` when it is unset while any role with `activations` on has a charter, with or without a model, and fails when the named file is missing or over the cap, and its cap counts in each role's sum within `brief_max_bytes`.
  Every activation brief and the `improve` brief carry it whole, as `## Authority`, before the charter.
  A role's charter outside a shared-charter group with no `## May decide` heading fails config load naming the role.
  `yard role charter apply <role> --decision <id>` (a role's command, from the ratifier) applies the decision's unified diff to the role's charter file and appends `charter.changed` to the `audit` record: `actor` the caller, `subject` {`role`, `by`, `decision`, `bytes`, `old`}.
  Refused, writing nothing and naming the reason: a role with no charter or whose charter is the authority file, a post that is not a decision or not ratified, a ratifier who is the proposer or the charter's own role, a caller who is not the ratifier, a decision applied before, a decision a later one replaces (`--replaces`), a target that is the ratifier's own charter file, a body that is not a headed unified diff with parsing hunks (a `---` and a `+++` line naming the same file, headers closed by `@@`, no empty hunk), a diff of another file or that does not apply cleanly (a hunk with a line past its header's counts included), one that adds, removes or changes a line of a `## May decide` section or its heading or adds another such section, and a result over `charter_max_bytes`.
  The applies run one at a time.
  An apply appends `charter.applying` {`role`, `by`, `decision`, `old`, `new`} first, replaces the file whole by swapping in a copy and comparing the file it displaces with the text the diff was applied to (an owner's edit before the swap is swapped back, kept, and the apply refused; a host with no swap is refused, the charter unchanged), then appends `charter.changed`; the next apply of a decision with an intent and a file equal to its `new` appends only `charter.changed`.
  `yard post --kind decision --to owner` with a charter's diff is accepted (the owner applies an edit that gives more power in `## May decide` by editing the file; any other edit of that section goes to a role, and the chief installs it by hand once ratified): no role ratifies it and `yard role charter apply` refuses it as not ratified.
  A charter that is the authority file, by path or by hard link, fails config load.
  The stand-up ledger reads the `audit` record.
  The next brief reads the file as written; an owner's edit to the authority file is in the next brief without a restart.
  `[roles] auto_mode_rules` names the owner's auto-mode rules file, read against the config file's directory; while a role that can activate (activations on, a charter and a model) can reach Claude Code through its `model`, `wake_models` or `owner_threads`, config load fails naming the key when `auto_mode_rules` is unset, and naming the file when it is missing, not valid JSON or without an `autoMode` object.
  Each activation on Claude Code launches with `--settings` naming one file in its job directory: the rules' `autoMode`, one more `environment` entry holding the authority file whole, and `cleanupPeriodDays` (roles.md section 1).
- `yard role remove <name>` (admin only, under every `enforce` value; it needs `yardd`) is refused for a role with no file in `roles.d` (one in the config file, with a line saying to move its table first), and while the role has a running activation, is the taker of an open park, or holds an open or fired commitment, listing each.
  Otherwise it moves `roles.d/<name>.toml` and, when it is in `roles.d`, the charter to `roles.d/removed/<name>-<ms>.toml` and `.md`, and reloads; a reload that fails (a stand-up chair, an alert or report owner that names the role) moves them back, changes nothing and prints the load error.
  Then it revokes every live `role:<name>` token, resolves each open alert thread whose root is addressed to the role, with an `event` from `yardd` saying the role was removed (any other thread, including Direct threads and the standing topic, stays open), and appends `role.removed` to the `audit` record: `subject` {`name`, `by`, `tokens_revoked` (token ids), `topics_closed` (topic roots)}.
  The role's posts, decisions, lessons and journal stay; a post to the name is refused as one to any name that is not a role, and a role added again under it has its lessons in its briefs.
- Repo settings (`docs/design/repo-policy.md`, section 2): `repos.d/<owner>--<name>.toml` beside the config holds `repo = "<owner>/<name>"` and the repo's existing keys without a header.
  Load, check and reload read files in name order, ignore subdirectories and dotfiles, and accept a missing directory.
  The filename must match `repo`; keys join with the main config one key at a time, and a key in both fails with both paths.
  The resulting settings work as if in the main file.
- The rules of a repo (`docs/design/repo-policy.md`, sections 1 to 3): `added_checks` entries require `name` and `decision`; their names join `required_checks` for enforcement.
  Load refuses blank or duplicate names, names already required, and a nonempty list with `ci_verdict`.
  `review` accepts `"different"`, `"prefer_different"` or `"off"` but is refused until built; `merge_approval` accepts `"none"` (default) or `"owner"` (refused until built); `on` defaults to true and false is refused until built.
  `no_ci` is not built.
- `yard repo rules`, `yard repo checks`, `yard ticket ask-merge` (`docs/design/repo-policy.md`, sections 3 and 4) and `yard repo look`, `add`, `try`, `status`, `on`, `remove` (`docs/design/repo-add.md`, section 4): **not built**; inputs, answers and refusals are there.
