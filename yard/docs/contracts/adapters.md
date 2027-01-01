## Adapters

- `JobRunner::scrub_handoff` passes an authenticated denied job-end form to its running supervisor in memory, and returns it with that job's secret inventory removed before the store writes it.
  The supervisor accepts this request only from its launching process, and an unavailable supervisor or unverifiable launcher refuses the handoff rather than writing it unredacted.
  A supervisor surviving its launcher's restart cannot authenticate the new process and fails closed.

- `JobRunner::ended_session_events` reads batches of a job's already-redacted session events from a line cursor.
  It reports the log whole only when the host observed the supervisor's exit before reading, the reader reached EOF, and no partial line remains; an unavailable log cannot verify a refused command.
  The conductor ingests those batches before deciding whether a denied park's command is verified.

- `Git::set_aside_saved_copies` is a write, forwarded to the lane's worker like other worktree calls.
  The conductor calls it only after a succeeded merge repair passes lineage and marker checks, before `Git::changed` decides whether to park.
  It retains unchanged recorded copies outside the working files; the ownership and preservation rules are in parks.md, "Starting from a saved commit".
  `changed` itself still reports every uncommitted file, with no suffix exceptions.

- Outside-main alerts use the latest non-cancelled finished push run for each workflow among the most recent 10 pages and its failed Actions checks, with commit and run id.
  Page 1 is read each minute; pages 2–10 are read at yardd's start and once an hour, stopping at a short page.
  Between history scans, the newest finished result per workflow stays in memory, and a selected run's failed checks are kept by run id and attempt.
  A new completed attempt replaces those checks.
  Failed checks with no known Actions run (statuses, other Apps, or an unavailable job lookup) are also read on the base head once none of its push runs is unfinished, including when it has no Actions runs; their alert names the commit without inventing a run id.
  The dispatcher reads each repo at most once a minute, sharing one head, push-run and check reading (in that order) for colour, failed-check details and outside-main alerts through `GitHub::main_reading`; `base_finished_run` remains available for a separate alert reading.
  Outside-main results do not determine main's colour (repos.md section 4).
- `GitHub::commit_ci`, which `deploy pick` and `start` read, ignores an unfinished `check-macos` or `check-macos-due` check run; a failed one still counts.
  Both judge it over every run of that name (`filter=all`), each check suite by its newest attempt not skipped.
  `GitHub::commit_check_passed` says whether such a run ended `success` and none failed, which `deploy start` asks of `check-macos` when a Mac is in the deploy (worker.md section 9a, t-2337).
- The minute refresh of ticket PR state lists all open PRs once per repo, all pages.
  A PR on the list is open; one missing is read by `GitHub::pr_state`, without checks or statuses.
  A failed list or state read retains the last observation.
  `ticket_pr_snapshot` still reads the full snapshot.
  Successful Actions job metadata is shared across adapters by repo and job id, capped at 10,000 entries; missing jobs and errors are never cached.
  Unfinished run conclusions are still read afresh.
- Ticket passes share one reading of main per repo and base branch (`GitHub::base_reading`, kept in `GitHub::main_state_cache`): `base_ci`, and unless green `base_failed` and `base_head`, at most 60 s old.
  Callers that need the same reading at once make one set of requests; a failed read is not kept; yard's own merge and its reruns of a run drop the repo's reading.
  A read that decides a merge in the merge step does not use it.
  The two brief texts read from GitHub (main's known failing tests and the work on the ticket's branch), and a check repair's note that main is red, are read only as a job starts, once for that job (`JobRunner::start_filled` and `resume_filled` call their `fill` once the start is let through), so a pass that starts no job asks GitHub nothing for a brief (order.md section 4).
- GitHub: the agents App opens PRs, reads them and merges; the reviewer App only posts commit statuses: the review status, under the context `yard/review`, and, for a repo with `ci_verdict`, the CI verdict under `yard/ci`.
  The port reads a commit's Actions runs (`commit_runs`), a run's jobs and a named artifact of a run (`run_artifact`, its files by name), and posts `yard/ci` (`post_ci_status`); `open_prs` lists the open PRs against a base branch, each with its head, head branch and whether it comes from a fork, for the `yard/ci` on PRs no ticket owns (ci-throughput.md section 1, "Which PRs get `yard/ci`").
  Merge is a squash merge sent with the head `sha`, the title and the message (descriptions.md section 4a): 409 is `HeadMoved`, 405 `NotMergeable` (#13), and a 403 whose message names a workflow and a permission `WorkflowRefused`: the PR changes a file under `.github/workflows/`, and the App lacks `workflows` (t-909).
  A 5xx answer or a connection that fails (refused, DNS, timeout, a body cut short) is `RateLimited` with a 60 s wait, so a GitHub outage is a wait and not a pass error (#172).
  For a merge it is `Unknown` instead, as is a success that cannot be read: GitHub may still carry the merge out, so the adapter does not send it again (t-1847).
  A PR read is three calls (the PR, check runs, commit statuses), each paged until a short page, plus one call per failed Actions check for its run, attempt and platform (#13, #17).
  Green CI with no `wait_ci.rerun` for the commit adds one listing of the commit's Actions runs, and and the first-attempt logs of each run past its first attempt (`GitHub::past_reruns`).
  An installation token is scoped to one repo and renewed 50 minutes after it was made (#13).
  Each is asked for with its permissions written out (t-3235; identities.md section 5, "How the tokens are kept apart").
  The adapter keeps two per repo: the agents App's working token, asked for within the installation's grant, which is read again for each new one, and the reviewer App's posting token, with `statuses` write alone.
  They stay two when both tables name the same App.
  An answer that lists no permissions, or more than was asked (`metadata` read aside), drops the token: the call fails, and the request's `github_calls` row has the outcome `wrong_permissions`.
  `scoped_token`, behind `yard gh-token`, refuses `statuses`, `checks` or `administration` write before it asks GitHub.
  The JWT's times are taken after the key is read, just before signing; a 401 is retried once with a fresh JWT and token, and a second 401 fails (#29).
  Two reads serve the release hold (`docs/design/order.md`, Amendment 2026-12-09): `workflow_runs` lists a workflow's runs on a branch (`GET /repos/{repo}/actions/workflows/{workflow}/runs?branch=<branch>&per_page=20`, one page), each with its id, newest attempt, event, branch, status, conclusion, creation time and page, and `run_jobs` lists one attempt's jobs with their conclusions.
- Rate limits: a 429, a 403 that gives a wait, or a 403 that names a secondary rate limit is retried up to 3 times while the waits of one call add up to at most 60 seconds; a response that gives no wait gets a default one.
  A longer wait is not slept: the call returns `PortError::RateLimited` with the time GitHub gave, and the conductor ends the pass as `Wait::RateLimited`, not as an error.
  A wait `yardd` sets itself (every build slot taken, or a merge held while main or the release run is red) comes with port `yardd` and ends the pass as `Wait::Held`, which is no GitHub outage.
  A plain 403 is a permission error and is not retried (#13).
  Every request, retries included, goes to the `github_calls` log, tagged with the ticket it was made for (#13).
  Migration `202612261201_github_rate_limit` adds nullable `rate_limit`, `rate_reset` (Unix seconds), `rate_resource` from `x-ratelimit-limit`, `x-ratelimit-reset`, `x-ratelimit-resource`, and `installation_token` (true for installation-token requests, false for App-signed calls, null on old rows and handouts).
  Missing headers stay null; `remaining` continues to keep `x-ratelimit-remaining`.
  Migration `202612312232_github_call_account` adds nullable `account` to `github_calls`; rows recorded before the migration keep a null account.
  Calls for a repository, including App-signed requests, `yard gh` and `gh-token` handouts, record its owner as the account; calls for no repository keep null.
- Git: one writer per clone.
  Prune, fetch, worktree add, push and worktree removal, which write the clone's shared refs or worktree list, each take an exclusive lock on a file under `<clones>/.yard-locks/`, and block rather than fail; a commit or a merge in a lane's worktree writes only that lane's branch and takes no lock (#32).
  The repo must be exactly `owner/name`, so it cannot place a worktree outside the roots (#11).
  `merge_main` leaves a conflicting merge in progress and reports the main commit and the paths, and `abort_merge` or `reset` drops it; `take_main` resolves the given paths of that merge to `MERGE_HEAD`'s copy, staged, removing one `MERGE_HEAD` does not have (t-838), and running it again on the same paths succeeds and changes nothing, so a repair retried after it stops still passes (t-889); `commit` fails when nothing changed; `push` sends `<sha>:refs/heads/<branch>` for the head it returns and never forces; `push_empty` pushes one empty commit on a named head, only while the remote branch is at that head, and returns the same commit when asked again (t-1847).
  Every command has a timeout, runs with every inherited `GIT_*` variable removed and `GIT_TERMINAL_PROMPT=0`, and reads its output from temp files, so a hook's child that holds the output does not hold the call (#11).
  `Git::branch_lines` reads a worktree's lines added and deleted per file against the merge base with main, `git diff --numstat -M` (rename detection at git's default threshold; a renamed file under its new path with only its changed lines; a binary file as 0), for `conductor::split::size`.
  `Git::moved_lines` reads the same diff with git's move detection, `git diff --color-moved=zebra` with its colours set by yard, and gives each file's lines removed and added as moves (a removed line that reappears unchanged elsewhere in the diff), so that size counts a moved line once (t-1151).
  `Git::lines_between` reads the same per-file lines between two commits of a worktree, for the verify that resumes its reviewer (pipeline.md section 4, "Reviewers").
- `Git::wip_tree` computes the tree a WIP save would contain, including deferred work, without pushing a ref or changing the worktree, index or branch; it serves the pre-job change comparison.
  It may write unreachable Git objects, as a WIP snapshot does.
- A failed local check whose JUnit case reports a failed build keeps that case failed for repair, not as a flake, even when the rerun passes; without a report, an explicit build-failure message applies to the check's named failures, and an unnamed build failure is not a check flake on a passing rerun.
  The message markers and the corresponding CI grouping rule are in pipeline.md, "One failure on many tickets".
- The local check runs as a child of `yardd` in its own process group, with a cleared environment: `PATH`, `HOME`, `USER`, `LANG`, `CARGO_HOME`, `RUSTUP_HOME`, the names in `check_env`, and a per-lane `TMPDIR`.
  Its name under `check_tmp` is at most 12 bytes, so the Unix sockets a test opens under it fit a socket path: the job's number, then `t` for a split check's test job and `b` for a base run or `r` for a rerun (t-1442).
  An activation gets a `TMPDIR` under `check_tmp` too, `a` and its id, by the same length rule (roles.md section 7).
  `[repos.<name>]` may set `check_timeout_secs`, `base_timeout_secs` (the base run's, default the repo's check timeout), `check_env`, `failed_test_pattern` (a regex whose one group names a failed test in each line of the check's log, or a list of them, each line read with the first that matches; default the libtest line `test <name> ... FAILED`; one that does not compile or has no group, or an empty list, fails config load) `running_test_pattern` (the same for a test still running when the check was killed at its timeout, default libtest's `test <name> has been running for over 60 seconds`, checked the same way) and `test_report` (the JUnit file, from the worktree root, the job runner reads a check run's failed and passed tests from in place of the log; none by default); each unset key falls back to `[jobs]` (`docs/design/repos.md` section 2).
  Briefs are read at run time from the installed briefs directory (#14); `{{base}}` in a brief is the repo's `base_branch`, and both review briefs read the merge-base diff `origin/{{base}}...HEAD`, so what main gained after the branch's base never reads as the branch's (t-506).
  `yardd` refuses to start while a directory it writes is not writable or a brief is unreadable; `[jobs] path` is the `PATH` of model jobs and the check, on which a bare harness `program` is looked up (#178), and `worker.toml`'s `path` is the same on a worker's host.
  The job runner puts the directory of the `yard` build it runs first on that `PATH` (once, dropped from later in it), so a job's or activation's plain `yard` is the running build and not an older one the configured `PATH` finds first (t-1105).
  Both are required and not empty: a config without one fails load, naming the key and the file and printing the starting process's `PATH` as a `path = "..."`
  line to copy in, and nothing falls back to that `PATH`.
  `yardd` sets its own `PATH` to `[jobs] path` at start, before any thread, so its own git finds its programs there too (settings.md (What a check runs with)).
  `yard settings` (every role and admin; no lane and no worker) prints, per host in the config's order and then the review worker while connected, a line `host <name>: runs in yardd, version <v>; test_threads <n>`, `host <name>: connected, worker version <v>; ceilings lanes <n>, builds <n>, jobs <n>; test_threads <n>` (`none` for no ceiling, `ceilings not yet sent` before the worker's first `capacity`) or `host <name>: not connected; test_threads <n>`, and in its JSON `hosts` as `{name, in_process, connected, version, ceilings: {lanes, builds, jobs}, test_threads}`: the worker's version as its `register` gave it and its ceilings as its latest `capacity` did.
- An author job formats its own change before the check sees it (pipeline.md section 1; t-540).
  `[repos.<name>] format` (optional, default none, so a repo without it is untouched) is a shell command that writes the repo's formatting.
  A build or fix job's order carries it, a check repair's included; a merge repair's does not, so the resolution its review measures is its own, and no other kind's does.
  The job's supervisor runs it with `/bin/sh -c` in the worktree once the session ended on its own, or was stopped by the idle watchdogs after it (`idle_secs`, `tool_idle_secs`: an idle end's handoff decides the job, and its change is committed as an exited one's, t-1226), but not when stopped otherwise, timed out or lost, before it writes the job's `exit`, so the conductor's commit of the job's work holds the formatting and the local check runs on a formatted head.
  A job that made a commit of its own and left nothing uncommitted has the formatter's changes amended into that commit (`git commit --amend --no-edit`): no review or record has named that head yet.
  A formatter that fails, cannot start or runs past 10 minutes, or an amend that fails, writes one line, `yard: the repo's format command `<command>` failed, ...`
  with how it ended and the last line of its output, to the job dir's `format` file, which the job's log (`text`) ends with, and to its `stderr`.
  Nothing else changes: the job is judged as it would be, nothing parks, and the check, which keeps the formatter's check mode as a guard, fails as before and its repair sees the error.
- A job's environment, for how its `yard` reaches `yardd` (ticket 360).
  On a host that runs in process, a job started with a lane token (a model job, a check or a base run) gets `YARD_TOKEN` set to it, `YARD_URL` set to `yardd`'s network API, and no `YARD_CONFIG`, whatever `yardd`'s own environment holds; an activation's job gets the same `YARD_URL` beside its own `YARD_TOKEN`, and the network API accepts a token bound to a running activation as its role.
  The address is `[client] url` when set, else `http://` and `[console] listen`.
  With neither, such a job does not start: the start fails naming both settings, and its `yard` never reaches the socket, where `yardd`'s own user is admin; `yard doctor` fails the check `network API address for jobs in process` when any host runs jobs in process, and prints it as not applicable when every host has a `worker_token`.
  A job with no token keeps `yardd`'s environment.
  The CLI reaches `yardd` at `YARD_URL` when set, else `[client] url`, else the config's socket: the environment wins over a config (t-350, D27); `YARD_URL=socket`, which every job in a role's own account has, is the config's socket whatever `[client] url` says (t-2000), and a URL with no token (`YARD_TOKEN`, else the file `YARD_TOKEN_FILE` names, else `[client] token_file`) fails naming what is missing.
  A request on the socket needs no token: the peer's uid is its credential, as the actor rule below has it, and `yard credential --socket` sends none.
  On a worker, every job and git process gets `YARD_URL` set to `worker.toml`'s `url`, the lane's `YARD_TOKEN` and no `YARD_CONFIG`.
  A model job whose harness has `carries_env = false`, whose session gets none of this environment by itself, is given it another way.
  A new Fiber session's `YARD_SLOT_JOB_FILE` names its running job's key through the conversation path; `yard slot run` uses it only when neither `--job` nor `YARD_JOB` supplies a key.
  Old session records keep their keyed command, and the same running-job and token authorization checks apply.
  The lane's token is written to a file in the job dir, mode 0600, until the run ends.
  A Fiber session is started with `YARD_URL` or `YARD_CONFIG`, `YARD_TOKEN_FILE`, `YARD_WORKTREE`, the slot waits' variable and an empty `YARD_TOKEN` in its environment, never the token's value and no `YARD_JOB`, and its prompt gives the `yard` program's path and the job's key; `YARD_TOKEN_FILE` and the slot waits name a path of the conversation that leads to the running job's dir.
  A Fiber session started without them is told the address and the token file in its prompt, and its commands set them; `yard` reads a token from the file `YARD_TOKEN_FILE` names when `YARD_TOKEN` is unset or empty, ahead of `[client] token_file` (harness.md, section 1, "One harness refused").
  Every job also gets the git variables below.
  `yardd`'s own git gives its credential helper the config `yardd` was started with (`--config`), never `$YARD_CONFIG`, and removes `YARD_URL`; its helper is `yard --config <that config> credential --socket`, which asks `yardd` on the config's socket whatever `[client] url` says, so it gets the App's token with no token of its own.
- Harnesses (`docs/design/harness.md` section 1): every model of every list, `[models]` and the roles', is served by exactly one `[harness.<name>]`, whose `models` holds its name or a prefix; a model served by none or by two fails config load, naming it (and both entries).
  `yard supervise --builtin` starts and holds every model job's harness through the `harness` crate; a `[harness.<name>]` whose name has no driver (`claude`, `fiber`, `grok` and `antigravity` have one) fails config load, and so does the `via` key, `[jobs] delegate` or `worker.toml`'s `delegate`, which went with the `delegate` path.
  A builtin job writes `session`, `events.jsonl` (the session log below) and `record.json` in its job dir, keeps the harness's own error or limit text in `stderr` and, with its secrets removed, in the log's `end` line, listens on `ctl` for `stop`, is stopped after `[jobs] idle_secs` (300) without output, `tool_idle_secs` (1800) while a tool runs, or `job_timeout_secs`, and carries `DELEGATE_JOB_ID` and `DELEGATE_JOB_CHAIN` set to its key.
  A provider 5xx, or one 401, is resumed at most twice; usage and cost are summed over the attempts, and a cost the harness did not report is estimated from the usage.
  `worker.toml` `refuse_harness` lists harnesses a host runs no job on: its worker sends the list in `capacity`, yardd's pick passes their entries over for that host, and the runner refuses such a job.
  yard reads nothing of `delegate`'s own settings.
  The jobs table keeps `session_id`, `harness`, `harness_version`, `model_reported` and `retries`; a resumed run's usage is its own turns only.
  Config load also checks the tool of every model each activating role can reach, fallbacks included, against what its driver declares, and refuses one that can't run a role, or has no reviewer while the role lacks its own `account` or `[identity] enforce` is not `on` (harness.md, "How config names a tool, and what it refuses").
  `yard doctor` asks a runner `tool` {`harness`, `program`}, answered with `found` and `signed_in` (null when unknown), for the program on the runner's `path` and its login; it starts no model.

- An idle or tool-idle stop keeps the parser's last observed in-flight state in the stop note and `record.json` under `/yard/inFlight`: `kind` is `tool_call` with `name`, `model_request` with optional `after_tool`, or `neither`.
  Other ends have a null field.
  `model_request` means a turn is running with no open call, not that a request was proven sent (harness.md section 1).

- The session log (`docs/design/harness.md` section 3).
  A builtin job's supervisor writes one line per event to `events.jsonl`: `told` (each attempt's prompt, whole), `said` (the model's text, whole; never its reasoning), `tool` (`name`; `text`, its input cut at `[session_log] tool_input_max_bytes`, default 2,000; `result`, the first `tool_result_max_lines` lines, default 20, cut at 2,000 bytes; `failed`; `left_out`, the bytes cut; on Fiber, `action`, its id of the call), `permission` (Fiber only, from a call's first `permission_resolved`: `text`, the reason, empty when none; `action`, `decision`, `decided_by`, and `reviewer_model` and `stage` when the reviewer decided), `reviewer_usage` (Fiber only, one of the reviewer's model calls: `generation`, `purpose`, `action` (absent on `compaction`), `model`, `input`, `output`, `cache_read`, `cache_write`, `cost`, null when unknown, and `subscription`; a late cost is a second line with the same `generation`, of which a reader counts the last; an identical repeat is not written; `usage` already counts these tokens, so the two are never added), `compacted`, `usage`, `call1_usage` (nullable `input`, `cache_read` and `cache_write`) and `end` (the outcome and the harness's own message), each with `at`.
  Secrets are removed from the whole text before the cuts, and a cut that would fall inside a marker falls before it: each value of the job's environment whose name holds `TOKEN`, `SECRET`, `PASSWORD`, `API_KEY` or ends `_KEY`, and the lane token, matched exactly (kind `secret`); GitHub tokens, provider API keys, a `Bearer` value, a PEM private key and an AWS access key (`github`, `api_key`, `bearer`, `pem`, `aws`); and each `[session_log] remove` pattern (`pattern`, checked at config load).
  Each leaves `[removed:<kind>]`, and a line that removed any carries `removed`, its count.
  The job's user's home directory is written `~`; that is no removal and is not counted.
  The worker sends the lines with `log.append` (worker.md section 2); `yardd` reads its own jobs' dirs on the dispatcher's tick.
  A job with a `runner` mark is instead read through that runner's authenticated socket with `Message::Events`, off the tick, then appended at the store's next event number; this also recovers historical marked jobs.
  `session_log_complete` (`job`, primary key; `at`) records ended jobs read through EOF without a partial line, independently of an `end` event; failed reads are retried and whole logs are not requested again after restart.
  Empty batches at the expected number retain a run row, so empty ended logs can be listed; their start uses the job or activation's start when known.
  A completion receipt fills a missing `ended_at` from the job or activation's end, otherwise the receipt time, so a run without an `end` event is not shown as still running.
  `session-log:<role>` alerts on incomplete sessions ended over 15 minutes ago within 24 hours, including empty ones, routed like `yardd:cpu` (parks.md section 1).
  Store: `session_runs` (`job`, the key, unique; `session_id`, `ticket`, `role`, `kind`, `side` `author` or `review`, `outside`, `harness`, `model`, `started_at`, `ended_at` from the `end` line or the completion receipt's fallback above, `removed` summed, `events` the count stored and so the next number, `pruned_at`) and `session_events` (`run`, `n`, `at`, `kind`, `text`, `meta` the rest as JSON), with the FTS5 table `session_events_fts` (`text`, and a tool's `result` apart).
  Each tick deletes the events of runs ended more than `[session_log] keep_days` (default 90) ago, keeping the row and its counts, unless the run's ticket is open or closed (its last event) less than 30 days ago.
- Reading the session log (`docs/design/harness.md` section 3).
  Readers, by the caller's token: the owner and admin read every run; a role every run but one whose activation's session is another role's standing topic with the owner (`sessions.kind` `dm`), which only the owner and that role read; a job whose token names a build, fix, diagnose or questions job reads its own ticket's `side` `author` runs, the one it is in included, unless the run or the ticket is `outside`: their `told` and `said` events, and each `tool` event with its `name` and input (`text`) and no field of its result (`result`, `failed`, `left_out`) and no `action`, never `permission`, `reviewer_usage`, `usage`, `compacted` or `end`, and the run itself with no `host` and no `cost_usd`.
  A review, verify or behaviour job, a lane token that names no job, a worker, the review worker and a caller with no token (a helper job) read nothing: every command and route refuses them.
  For a job, `show` of a run it may not read and `--ticket` naming another ticket (or its own when it is `outside`) are refused; for a role, `show` of another role's standing-topic run is refused; `list` and `search` with no such filter leave unreadable runs out.
  `yard session list [--ticket <id>] [--role <r>] [--since <n>h|d]` prints one line per run, newest first, tab-separated: `id`, `session_id`, ticket, role (the run's), `kind`, `side`, `harness`, `model`, started and ended (`-` for none); `no runs` when none.
  `yard session show <run> [--from <n>] [--kind told|said|tool|permission|reviewer_usage]` takes a run's id or a job's key (`t-<n>-...`, which shows that job's run) and prints that line, then one line per event from number `n`: `#<n>`, time, kind, the tool's name or `-`, the text escaped, then for a reader who may see them `failed`, `result: <lines>` and `<n> bytes left out`, a tool's `action: <id>` when it has one, and the meta of `usage`, `permission`, `reviewer_usage`, `compacted` and `end`; a run past `keep_days` says when its events were deleted.
  A role's `show` is a `lookups` row of kind `session_show`.
  `yard session search <words> [--ticket <id>] [--role <r>] [--since <n>h|d] [--limit <n>]` prints the events holding every word, newest first, 50 unless `--limit`: `run <id> #<n> <kind> <ticket> <role> <age> ago: <snippet>`; a job's search reads only `text` of `told`, `said` and `tool` events, never a tool's result.
  The three are for the owner, admin, a role and a lane under every `enforce` value; the store refuses what the reader may not read (exit 1, with the reason).
  The console API's `GET /api/tickets/{id}/sessions` (`{ticket, runs[]}`), `GET /api/sessions/{run}/events[?after=<n>]` (`{run, events[]}`, the events numbered above `n`) and `GET /api/sessions/search?q=<words>[&limit=<n>]` (`{hits[]}`, each `{run, n, kind, ticket, role, at, snippet}`) take the owner's console session (cookie or bearer), or a bearer that is a live lane token or a running activation's token, as `POST /v1/command` takes them, and apply the same readers: 401 `sign_in` with no reader, 403 `forbidden` for a refusal, 404 for no such run.
- Helper jobs (harness.md (A role's helper jobs)): `yard job run --model <m> --prompt-file <f> [--cwd <dir>] [--keep]`, from an activation's token (or, below, the chief's or an `owner` token outside any activation), writes a `jobs` row of kind `helper` with `run_id` NULL and `parent` the activation (migration `202612101930_helper_jobs`, which also adds `reason`), and starts it on the activation's job runner, key `t-0-helper-<ms>-<id>`, with `YARD_ACTIVATION`, `YARD_DELEGATED=1` and no `YARD_TOKEN` or `YARD_JOB` (one of a role on another machine has both: "Starting a placed role"), until the activation's limit; it prints the job's id.
  It is refused for a lane's or another token with no activation, for an activation not running, for a model no harness serves and for one whose harness has `carries_env = false`.
  `yard job wait <id>`, for the parent's role (or admin) only, blocks until the job ends: done prints its final text and exits 0 (no text: nothing on stdout, `the helper ended with no text` on stderr); failed or cancelled prints nothing, exits 1 and puts `failed: <reason>` or `cancelled: <why>` on stderr.
  The engine records a helper's end on each tick whether or not anyone waits, and when the activation ends it stops each helper still running (a kept one only when the activation was stopped), recorded `cancelled: activation A-<id> ended (<why>)`.
  A helper's tokens count against the role's `max_tokens_per_day` (NULL adds 0); an activation's `delegated` (`jobs`, `tokens`, `unknown`) is summed over its helper rows, `tokens` the known rows' sum and `unknown` how many reported none.
  A helper takes no job slot.
- Kept helpers (harness.md (A role's helper jobs), A kept helper; roles.md section 3, An activation delegates; t-1446): `--keep`, from an activation, sets `jobs.keep` (migration `202612222201_kept_helpers`) and records, in the same call, an open commitment with trigger `job:<id>:ended` that holds the activation's subject in `commitments.subject_kind` and `subject_id`, NULL on every other commitment.
  The command's note says so.
  Such a job runs until `[jobs] job_timeout_secs` and goes on when its activation ends, unless that ended `stopped`.
  `Store::wake_ended_kept`, run where a job or an activation ends and on each tick, fires the commitment of an ended one: an activation of the role on the held subject, or a `due` post when that subject can take none.
  It waits while the starting activation, or another of the role on the subject, runs, and until `commitments.held_until` (ms), which a `yard job wait` or `yard job kill` by the role sets while it works.
  One activation is started for at most `KEPT_NAMED` (4) ended helpers, the number an ask names; the rest stay open for the next.
  That read, once its answer is written to the client, or that kill closes the commitment `done`, a kill also when the job had already ended, and drops the activation that end queued if it has not started: the `due` one, or the one marked `activations.for_kept`, a mark any other event on the subject clears, once no other fired helper on it is unread.
  The role's running kept helpers are at most its `max_parallel`.
  Refused for the chief, the `owner` token and with `--edit`.
- Callers' jobs and edit jobs (harness.md (A role's helper jobs, Edit mode); t-1211): the chief (the role with `chief = true`, which needs `activations = false`; by its role token) and an `owner` token run `yard job run` outside any activation.
  Migration `202612201302_job_caller` rebuilds `jobs` with `caller` (the caller's name; a helper row has `run_id`, `parent` or `caller`), `edit`, `edit_result` and `edit_claimed_at`.
  The chief, not the owner token, may add `--slot` (t-2938), which runs it on a lane host as below.
  Such a job has `parent` NULL, no `YARD_ACTIVATION`, runs until `[jobs] job_timeout_secs`, counts against the chief's `max_tokens_per_day` (the owner's is uncapped) and is shown under the caller in `yard activation cost`.
  `yard job wait` and `yard job kill <id>` take its caller or admin; for an activation's helper, its role or admin.
  `yard job run --edit --repo <owner/repo> [--base <ref>] [--gate <command>]`, for those two callers only (`--cwd` conflicts), makes the job's worktree with `Git::job_worktree(repo, job, base)` (branch `job/<id>` from the commit the remote's base ref names, any ref, no credential helper), records `jobs.edit`, and after the job ends a tick claims it (`edit_claimed_at`) and runs the gate, `Git::push_job(repo, job, base, message)` (commit what is left, push `job/<id>` from the service host's Git adapter, never forced; an in-process branch already at that commit is no error, while a worker-backed push refuses every existing remote job branch; no change pushes nothing) and `Git::remove_job_worktree(repo, job)`, recording `jobs.edit_result` (`branch`, `head`, `diff_stat`, `gate` `{passed, tail}`, `error`).
  `yard job wait` on an edit job waits for that result and prints it after the helper's; exit 1 when the gate failed or a step went wrong.
  The fake git makes worktrees only under a root a test sets.
  On a worker-backed service host these job-keyed calls and `Git::run_job_gate` use `job_git`, separate from ticket-keyed `git`: the runner owns the credential-free worktree, runs the gate and bundles only `refs/heads/job/<id>`; the worker validates its single ref and commit and pushes from its protected bare repo, with no local fallback.

`yard job run --slot [--repo <r>] [--host <name>]` (t-1224, t-2938; harness.md (A role's helper jobs), With a build slot) starts a helper that builds, from an activation or the chief: `yardd` takes `--host`, refused with its name and reason when it is not in the config, not connected, does not serve the repo or has no build slots, or else picks the connected host with the most free build slots (ties by name; none free, the fewest builds waiting or running) with `builds` above 0 that serves the repo and is not `only_marked`; makes a scratch checkout of `origin/<base_branch>` there (refused with the reason when there is no such host, no base head or no checkout), records the repo and host on its row (migration `202612211201_slot_helpers`: `jobs.slot_repo`, `slot_host`, `slot_removed_at`) and starts it on that host's job runner.
It runs with a token of identity `helper:<key>` (prefix `yard_helper_`, scope `{"job": <key>}`, `activation_id` its activation, or NULL for a kept helper or the chief's, expiring at the helper's limit, revoked when it ends), `YARD_JOB` its key, `YARD_WORKTREE` its checkout, and no credential that can push or open a PR.
With no push credential held by the runner user, a push fails for want of credentials, as for a lane job (D-1224-4).
That token may send only reads allowed to helpers by the authorization table and `slot run` for its own job (`yard slot run` takes, waits for and frees a build slot on the job's host as a lane's build does); everything else is refused.
The tick removes its checkout once it has ended and records `slot_removed_at`.
The command names the host on stderr (stdout is the id), and `yard job show <id>` shows a slot helper's host and state.
- Bounded helper output transfer (t-1295, D-1295-1, D-1295-2; contract only, not yet implemented): `yard job run --slot --output` opts in; worker creates `<job dir>/out` and sets `YARD_OUTPUT_DIR`.
  The runner collects direct files before scratch checkout removal, opening the job directory as the root and opening `out` and its direct entries relative to that root without following symlinks.
  `[jobs] output_max_files` (default 40), `output_max_mb` (default 4 MB/file), `output_total_mb` (default 32 MB/job) and `output_keep_days` (default 7) are validated at config load; yardd resolves collection limits into launch `outputs: {files, mb, total_mb}`.
  Missing/replaced/unreadable/non-directory `out` yields an empty manifest; `bad name`, `unreadable`, `not a regular file`, `over file size`, `over file count` and `over total size` are skip reasons.
  Skips do not fail a job.
  The runner creates manifest `{kept: [{name, size}], skipped: [{name, reason}]}`; worker forwards it in `finished`/`result` and serves fetches.
  Yardd stores the manifest at `jobs/<key>/outputs/outputs.json` and kept files at `jobs/<key>/outputs/files/<name>`, so the name `outputs.json` is available to helpers; these are removed when older than `output_keep_days`, independent of session-log retention and after restart.
  `fetch` takes exactly one of `file` or `output`; fixed `FILES` and manifest-listed outputs are separate namespaces, so reserved job filenames can be output names.
  Output reads preserve bytes without log truncation.
  `yard job output <id>` lists kept and skipped entries (a helper still running, with no manifest yet, is refused and names `yard job wait <id>`; an empty manifest says it kept nothing, and an ended helper with no manifest says its outputs are not available: none were kept, or they were removed after `output_keep_days` (t-3268); with `--file`, either is the missing-file error); an id that is a job but not a helper is refused, and the refusal names the command that reads it: `yard job log <id>` for a check job, `yard session show <job key>` for any other kind (t-3448); `yard job output <id> --file <name>` writes a kept file.
  Authorization is helper-role-wide (later activations allowed), chief/owner caller for caller-owned helpers, or admin.
  No new helper posting or caller execute right.
  See worker.md section 4 and harness.md (Bounded helper output files).
  The runner retains the output identity only in process memory and uses the resolved limits held there instead of trusting the job-writable order; a recovered opted-in job with no identity has an empty manifest.
  It removes non-regular entries at the manifest path before publication (D-1303-2).
- `jobs.reason`: a ticket job that ends `failed` records why, from its form, its harness's end or `yardd`'s own end of it; one that succeeds leaves it NULL.
  The values: `docs/design/pipeline.md` (Why a job failed).
- A job runner's result carries `DeniedEnding` when Fiber's reviewer denied the last `yard job end` call: the command's first line only and the reason, never the form.
  A recorded handoff wins; otherwise the conductor parks `denied` without a retry (parks.md section 1).
- `JobRunner::ready` says whether the runner a job of that key would start on can be reached, and starts nothing; the error names the runner.
  An activation asks it before it records its start (roles.md section 7).
  A runner in `yardd`'s own process is always ready.
- `JobRunner::hub_answers` says whether the Fiber hub a job connects to, by the environment in its order, takes a connection and says `hub_hello` within the time the caller gives, 5 seconds at most.
  It starts no session and nothing else.
  A remote runner asks the job's worker (worker.md section 2).
- `JobRunner::stop_session` stops the one Fiber session whose id the caller gives, on the hub the job's order connects to, within the time the caller gives, and answers whether it is known to run no more, with the tokens its log gave (`SessionStop`).
  It sends commands to that session alone and never stops the hub.
  A runner that cannot stop one answers that it did not.
  A remote runner asks the job's worker (worker.md section 2).
- A message to a running job (`docs/design/harness.md` section 2): `JobRunner::send` gives a builtin job's session a text and answers `sent` (the harness showed the model was given it), `held` (given in one more turn of the session before the job's end is reported) or `ended` (the run is over; a decision is then in the next brief's Amendments).
  Claude Code is started with `--input-format stream-json --replay-user-messages`, its standard input kept open until a turn ends with nothing waiting; Fiber takes it as the hub's steer request.
  The worker writes `send <JSON string>` to the job dir's `ctl` (mode 0660) and replies over the worker protocol's `send` message.
  The supervisor takes a `send` only from a uid not its own, unless the worker started it with `--own-uid-sends` (a host where the worker is the jobs' user: an unconfined runner, or `yardd`'s own runner); a refused one is closed unanswered and counted as `sendsRefused` in `record.json` and the jobs table's `sends_refused`.
  `[hosts.<name>] send_mid_run` (default true) false answers every `send` for that host `ended` without asking its worker.
- What is sent (`docs/design/harness.md` section 2, migration `202612071500_sends`).
  `yardd` runs one deliverer thread.
  Every 2 seconds it queues, for each model job of a ticket that runs and has a handle, each Amendments line of the ticket that came into force at or after the job's `jobs.briefed_at` (a decision post or a minor decision when recorded, a team decision when ratified), and, for an author-side job (build, fix, diagnose, questions), each note to the lane no job has read.
  `jobs.briefed_at` is set in the transaction that starts the job: the earliest in-force time of an Amendments line its brief lacks, else then.
  A post is queued for each running activation in the transaction that writes it, when it is in the activation's subject (its topic, its post's topic, or its ticket's park topic) or is a decision that replaces one the activation's session recorded, as the boundary prompt gives it: whole when addressed to the role, tagging it, replying to one of its posts or correcting it, else one line with `yard read --topic <id>`; never to the activation that wrote it, nor to another session of its role but for a correction.
  Only a post by a configured role or `owner`, with `posts.lane` 0 and not of kind `park`, `due`, `event` or `action`, is ever queued: `yardd`'s own posts, outside text among them, never are.
  Each message is `[yard] <kind> <id> by <sender>, while you work:` and the text.
  Table `sends`: `id`, `job` (the job's key), `ticket` or `activation`, `item` (`P-<post>` or `D-<ticket>-<n>`; unique per job), `kind` (`decision`, `note`, `post`), `text`, `state` (`pending`, then `sent`, `held`, `ended`, or `briefed` for a note put in a brief), `rearm`, `at`, `answered_at`.
  A job's messages go through `Lanes::send` (the runner its passes use, a review on the review worker; an activation's on `[service] host`'s) one at a time, oldest first.
  `sent` or `held` on a ticket's job appends `message.delivered` {`job`, `decision` or `post`, `how`: `mid_run` or `at_end`}; on an activation it appends the same with `activation` (its id) to the activation's ticket's record, when it has a ticket, and the row is the record.
  A send with the supervisor (`sending` 1) when its activation ends stays pending for the answer.
  A decision post on a ticket is also queued in the transaction that writes it, for each running job whose brief was built before it, so a decision replaced before the next poll is still sent.
  A note is put under `## Notes` only once its job is launched on that brief.
  A host that is not connected keeps the message pending; any other error, a job that ended first, or an activation's end answers `ended`.
  A post sent to a running activation does not set `again`; answered `ended`, it sets `again` while the activation runs, or queues its subject once it has ended.
  `posts.lane` is 1 for a post written with a lane's token.
