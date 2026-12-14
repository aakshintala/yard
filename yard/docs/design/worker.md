# Design: the yard worker

Status: proposal, 2026-12-02. Makes spec 4.9 real.

## The problem

`yardd` runs every conductor pass on `[service] host`. A pass calls four ports. Two of them touch the lane's disk: `Git` (worktree, commit, push, merge main) and `JobRunner` (each job runs `yard supervise` in the worktree). Today both are in-process adapters, so a lane can only run on the box. `yard run --host` with `--direct` can run a pass elsewhere, but that needs the database file, which breaks the single-writer rule.

## The shape

The conductor stays in `yardd`. Only the two disk ports move.

- `yardd` keeps the store, the dispatcher, every conductor pass, the `GitHub` port and the `Clock`. The conductor still reads the event log and the PR on every pass and keeps nothing.
- A worker, `yard worker`, runs on each lane host. It connects out to `yardd` and serves the `Git` and `JobRunner` calls for lanes on its host, using the live adapters that exist today (`LiveGit`, `LiveJobRunner`, `yard supervise`).
- In `yardd`, two new adapters, `RemoteGit` and `RemoteJobRunner`, implement the existing traits by sending each call over the worker's connection. `Gated` (build slots, spend brake) and `HoldMerges` wrap them unchanged.

Rejected: running the conductor on the lane host. It would need a remote store client, claim-checked writes over the network and buffered events, which is the hardest part of spec 4.1 for no gain. This design drops the spec 4.1 line "A conductor on the Mac buffers its events locally": no lane host writes events. Edit that line in slice 1.

Rejected: keeping worktrees on the box and syncing the lane host through GitHub. Every build would need a push and a fetch, and unpushed work would live in two places.

## 1. Transport

One long-lived TCP connection per worker, opened by the worker to `yardd`'s address on the tailnet. Frames are JSON lines, the same framing as the CLI socket. Calls from `yardd` carry an `id`; the worker answers each on its own thread, so a slow `git fetch` does not block a `find`. Calls about one ticket (`launch`, `cancel`, `git`) take that ticket's lock in the worker first, so two of them never interleave, whatever order their threads run in and whichever connection carried them. A `launch` or `git` call belongs to the connection that carried it: once that connection drops, the call does nothing when its turn at the lock comes, and its pass has already had `HostDown` (section 5).

| Option | Verdict |
|---|---|
| TCP over the tailnet, JSON lines | Chosen. `std::net`, threads, no new dependency, no async runtime (rule 10). Both sides see a drop at once. |
| TCP with TLS on top | Rejected for now. The tailnet already encrypts and authenticates hosts (WireGuard); TLS adds `rustls`, certificates and their renewal for no new protection. Add it if the listener ever leaves the tailnet. |
| HTTP long-poll | Rejected. Needs an HTTP server and client without an async runtime, a second channel for results, and one request per git call. Its one gain, crossing proxies, does not apply on a tailnet. |
| SSH-forwarded Unix socket | Rejected. The lane host would hold an SSH key for the box, which spec 4.9 forbids, and the tunnel is one more process to keep alive. |

`yardd` listens only on the address in `[service] worker_listen`, which is the box's tailnet address. Each worker proves its host with a token: `register` carries it, `yardd` resolves it in the tokens table as `worker:<host>` (identities.md (A worker's token on its link)), and a wrong token gets `refused` and a closed connection. Only while the store holds no row for `worker:<host>`, live or not, does `yardd` compare it in constant time with the file named by `[hosts.<name>] worker_token`, which need not exist; a link held on the file closes at the first heartbeat after a row appears. A link held on an issued token is served only while that token is live: `yardd` takes no line and writes no order once it is revoked or expired, and a revoke closes the link at once. The worker rotates its token with under 7 days left, through `<token_file>.next`, and registers with the new one.

Until its token is proven the peer is anyone who can reach the address, so `yardd` limits what it accepts from it (#116):

- The first line must arrive whole within 5 s of connecting; otherwise the connection is closed unanswered. `yardd` reads at most 64 KiB of it before the token is proven. A `register` lists the job dirs the worker holds (every pending, running or lost one, and ended ones newest key first until the entries reach 8 MiB, so the line always fits the 16 MiB limit) and puts `jobs` last, so a longer line still carries its token in those 64 KiB: once they prove it, `yardd` reads the rest, at most 16 MiB in all (t-538). A first line that is too long without a proven head, or malformed, is answered `refused` and the reason, with the line's size and the limit, goes to `yardd`'s log; the worker logs that the reason is there. At most 16 connections that have not registered are open at once; one over the cap is closed unanswered.
- A refusal before the token is proven (not `register`, unknown host, no or unusable token file, wrong token) says only `refused`; the detail goes to `yardd`'s log. A refusal after it (version, roots, a host already connected) names the reason, for a register over 64 KiB as for a short one.
- A token file whose trimmed content is shorter than 32 bytes accepts no token, and `yardd` refuses to start with one.
- After `registered`, each line is at most 16 MiB (a `fetch` reply carries 4 MiB as base64), and a worker silent for 45 s is dropped.

## 2. Messages

One JSON object per line, with a `type`. Calls from `yardd` have an `id`; the worker answers each with `reply {id, ok}` or `reply {id, error: {kind, message}}`, where `kind` is `failed`, `head_moved`, `rate_limited` (with `wait_secs`), `not_mergeable`, `claim_lost`, `branch_missing` or `no_tools`, matching `PortError`.

| Message | From | Fields | When and why |
|---|---|---|---|
| `register` | worker | `host`, `token` (resolved as `worker:<host>`, or `worker:review`, in the tokens table; the file `worker_token` names only while no `worker:<host>` row exists), `version`, `scope` (`{review: true}` for the review worker, else absent), `clones`, `worktrees`, `jobs`: `[{key, state}]`, `state` one of `pending`, `running`, `ended`, `lost` | First line on every connection. `jobs` lists every job dir under the worker's state root, so `yardd` can rebuild slots and wake waiting passes after either side restarts |
| `registered` | yardd | `lease_secs`, `stop`: `[key]`, `token_expires_at` (Unix ms; only for a link on an issued token) | The worker is accepted. `stop` lists each `running` or `pending` job in `register.jobs` whose ticket is closed, being closed, or not placed on this host; the worker stops them, and leaves a `STOPPED` tombstone for each `pending` one, before it reads another line. A key ending `-base` is a check's base run: the worker stops it by stopping its check, which owns it, even when the check itself has ended. A stop that fails ends the connection, so the worker serves no call until a later `register` has the stop done; the same job is named again then. `lease_secs` is `[service] worker_lease_secs`; see section 5 |
| `refused` | yardd | `reason` | Bad token, unknown host, a host already connected, or a `version` other than `yardd`'s. `yardd` logs it and closes. Before the token is proven the reason is only `refused` (section 1) |
| `capacity` | worker | `lanes`, `builds`, `repos` (`owner/name` with a clone present), `only_marked` (the host takes only tickets marked for it; identities.md section 3) | After `registered`, and again after the worker rereads its config (`SIGHUP`). The host's own ceiling; see section 6 |
| `launch` | yardd | `id`, `key`, `order` (below) | `RemoteJobRunner::start`. Under the ticket's lock, at the moment of start, the worker checks the fences of section 5 (connection live, order within `start_within_secs`, lease not past, no `closed/<ticket>`, no `STOPPED` for the key) and replies `failed` if one has moved. Otherwise it writes the job dir and starts `yard supervise`, as `LiveJobRunner::start` does today |
| `started` | worker | `id`, `key`, `handle`; from a `review` registration also `nonce` and `head` | The reply to `launch`: the job dir is locked and running. For the review worker it is the receipt (identities.md (Review trust comes from the worker's receipt)), as are its `find` answer with a handle and its `result` answer, which carry `nonce` and `head` too. An order to the review worker carries `nonce` |
| `finished` | worker | `key`, `state` (`succeeded`, `failed`), `exit` (the supervisor's `exit` file: `0`, `exit <n>`, `signal`, `timeout`, `cleanup`, `stopped` or `lost`), `tokens`, `output` (the parsed `JobOutput`), `log` (the name of the file `LiveJobRunner::result` returns: `stdout` for a check, `text` for a model job, `stderr` for a failed launch), `files` (`[{name, bytes}]` in the job dir: `text`, `stdout`, `stderr`, `base/stdout`) | Sent once when the worker sees a job end. Not acknowledged: after a reconnect `register.jobs` says what ended, and `yardd` asks with `result` |
| `find` | yardd | `id`, `key` | `JobRunner::find`. Reply: `handle` or `null`; from a `review` registration, `{handle, nonce, head}` or `null` |
| `result` | yardd | `id`, `key` | `JobRunner::result`. Reply: the same fields as `finished` |
| `tokens` | yardd | `id`, `key` | `JobRunner::reported_tokens`. Reply: the total the job has reported so far (a running job's `tokensSoFar`, an ended job's input plus output), or `null` when it has reported none. An activation's daily cap counts it (roles.md section 3) |
| `send` | yardd | `id`, `key`, `text` | `JobRunner::send` (harness.md section 2). The worker writes `send <text as a JSON string>` itself, not through the runner, to the job's socket in the send directory, which is `runner` with its extension `send` (`/run/yard-runner/runner.send`, mode 0750, the runner's user and the worker's group): the supervisor listens there as well as on `ctl`, because `state` is a directory only the runner's user enters when the worker is another user. Messages for one job are written in the order they arrived, and each is answered `sent`, `held` or `ended`. A job with no socket there (ended, or not on a `builtin` harness) is `ended`. A host with `[hosts.<name>] send_mid_run` false is answered `ended` by `yardd`, which sends nothing. Not counted as a call in flight: a restart does not wait on one |
| `fetch` | yardd | `id`, `key`, `file`, `offset`, `max` | Copy a job file to `yardd`. Reply: `data` (base64), `eof` |
| `cancel` | yardd | `id`, `key`, `kind` | `JobRunner::stop`. Under the ticket's lock: stops a running job; for a key with no job dir, creates the dir and takes its lock with `STOPPED`, a tombstone, so a `launch` for that key handled later starts nothing and reports the job `stopped`. A check also tombstones its base key. Replies once the job no longer runs and the tombstone is on disk |
| `git` | yardd | `id`, `op`, `repo`, `ticket`, `worktree`, `args` | One `Git` port call: `op` is the name of a method of the `Git` port, such as `worktree`, `commit`, `push` or `remove_worktree`. The port's trait is the list; this document does not repeat it. Reply: the method's return value. `remove_worktree` writes `<state>/closed/<ticket>` before it removes anything; after that, every `git` call for the ticket but the ones that clean up after it (`remove_worktree`, `delete_branch`, `save_closed`, `delete_closed`) fails, so a late `push` or `worktree` from a dead pass cannot bring the branch or worktree back |
| `heartbeat` | worker | `seq`, `running` (jobs running), `gauges`: the host's guarded disks (`disks[]`: `path`, `free_gb`, `min_free_gb`, `lanes`, `unreadable`, the lanes disk first; a disk that could not be read is kept, `unreadable`, and counts as past its floor), its memory (`memory`: `total_mb`, `avail_mb`), `mem_pressure` (Linux), `cpu_pressure` (Linux; repos.md, Amendment 2026-12-12), and its floors `min_avail_mem_pct`, `max_mem_pressure` and `max_cpu_pressure` (repos.md section 5); `guards`: the keys of the slot guards the runner finds running, as in `register`, absent when it could not tell; yardd drops the dead holds they show (repos.md, The command) | The first as the connection opens, then every 15 s. A heartbeat sent after the worker's finished for a job never counts that job in running. |
| `heartbeat_ack` | yardd | `seq`, `token_expires_at` (as in `registered`) | Reply to each heartbeat, renewing the host's lease (section 5). A worker that reads no line from `yardd` for 45 s drops the connection and reconnects (a `yardd` that sends calls and no acks is not dropped, and the lease then runs out instead); `yardd` drops a worker it has not heard from in 45 s |
| `log.append` | worker | `job` (the key), `from`, `events` (lines of the job's `events.jsonl`, secrets already removed) | The session log (harness.md section 3). Sent while a model job runs and once more at its end, one batch per job at a time, about 1 MiB at most. `yardd` stores a batch only when `from` is the number it expects next, and only for a job that ran on the worker's host (the review worker: a review side job). An empty batch asks for the number alone, as the worker does for each job on a new connection |
| `log.next` | yardd | `job`, `next`, `closed` (absent when false) | Reply to `log.append`: the number the job's next event must have. The worker sends again from it, so a restart on either side loses and repeats nothing. `closed` says the job's ticket is closed in the store, merged or not; a parked ticket is open. The worker sends an empty `log.append` for an ended check too, and again about once a minute for an ended job whose log is whole, so it learns when the ticket closes; then it has the job's directories removed (`remove`, below; harness.md section 3, t-620) |
| `restart` | yardd | none | The console's restart-workers button. The worker reads no further line, lets every call in flight finish writing its record and answer, closes the connection, and re-execs its own binary with its own argv; the message carries nothing it executes. Not answered: the new process registers. Jobs outlive the restart (section 5) |

The `order` in `launch` is everything policy decides, resolved by `yardd`, so the worker needs no models, briefs or repo table:

- all kinds: `kind`, `ticket`, `repo`, `worktree`, `findings` (ids sent), `start_within_secs` (how long the order stays valid, counted by the worker from the moment the line arrived; `yardd` sends 60);
- model jobs: `prompt` (the filled brief text), `model`, `effort`, `job_timeout_ms` (from `[jobs] job_timeout_secs`; absent in older orders, which then run with no limit);
- checks: `check`, `check_tests`, `base_branch`, `check_timeout_secs`, `check_env` (names).
- review, behaviour review and verify jobs sent to the review worker: `review` (`repo`, `commit`: the head `yardd` reviews, `base_branch`), and no lane token and no worktree.

The review worker (identities.md section 3) speaks the same protocol. It registers with `scope.review` and the `worker:review` token, as host `worker:review`, which `yardd` accepts only once `yard review trust-on` has run. It takes only `launch` orders carrying `review`, and a lane-host worker takes none. On each, the worker first has its runner hold the order and answers `started` with the order's `nonce` and `head`, which `yardd` checks against the job row and records as the job's receipt (identities.md (Review trust comes from the worker's receipt)); then it asks `yardd` for a `gh-token` for `review.repo` with its own token, naming the job (`--job <key>`), and `yardd` grants `contents` read only for the repo of a job with a receipt that has not ended, so the receipt is what the request is checked against. With the token, the worker sends the order again and the runner fetches and starts the job; if it cannot, it stops the job. It asks on `yardd`'s socket (`socket` in its config), or by `url` where it is on another host. The worker hands the token to its runner inside the order, which the runner keeps out of `order.json` and puts in git's environment only (`http.<remote>/.extraheader`) while it fetches `commit` into `<worktrees>/<owner>/<name>/<ticket>`, each directory 0700, and checks it out detached. The job then runs there with no yard token. Its `finished` carries only the job's output: `yardd` writes the `review.done` or `verify.done` with the ticket and head of the job it sent, as actor `worker:review`. `yardd` checks the token again at every message the connection sends: once the token is revoked or expired, it refuses the next message, drops that message and closes the connection, so a revoked worker's result counts for nothing. The runner's own `git` commands read no global or system git config, so a job that writes the runner user's `~/.gitconfig` changes no later checkout. The review worker has no lane cap, build slots, gauges or `git` calls. While it is down or has never connected, review and verify jobs wait as on a down host and the down alert fires; a failed job takes the normal retry, then a `job_failed` park.

This splits `LiveJobRunner::start` in two: `prepare(spec) -> Order` (model pick, cross-family refusal, brief fill; stays in `yardd`) and `launch(key, order)` (job dir, supervisor; runs in the worker). `wait_for`, `result` and output parsing run in the worker as today.

Every message gets a version: `register.version` must equal `yardd`'s `CARGO_PKG_VERSION`. A skewed worker is refused, which is stricter than spec 4.1's alert and simpler: one parse rule at a time.

## 3. Worktrees, clones, git and GitHub

Each lane host has its own clones and worktrees, at the roots in its `worker.toml` (`clones`, `worktrees`). The paths in `claim.done` are paths on the lane host. Nothing on the box reads them.

| Step | Side | Why |
|---|---|---|
| Claim, events, decisions, reviews, findings, slots | yardd | The store has one writer |
| Worktree add, commit, current head, changed paths, merge main, push, is-ancestor fetch, worktree removal, remote branch delete | worker (`git` call) | They read or write the lane's disk |
| Clearing an idle worktree's build output (`git` call `clear_build`; repos.md section 3) | runner | It owns the worktrees, so it deletes their `target/` directories; yardd decides when (t-435) |
| Every job: diagnose, build, check and its base run, questions, review, behaviour review, fix, verify | worker (`launch`) | A job reads the worktree; reviews and verifies read the diff there |
| Open PR, read PR, review status, merge, rerun CI, resolution note, close issue or PR, main's CI | yardd (`GitHub` port) | The App keys stay on the box (spec 4.6) |

No git command that writes to the remote runs where a lane can write (identities.md section 5). Every git command in a lane's worktree or its clone runs in the runner with the lane's token only. A push, a wip or closed snapshot and a remote branch delete run in the worker, from its own bare repository of the repo under `bare` in `worker.toml` (optional; default `bare` in the directory of the lease, which is `<state>/bare` when `lease` is unset). The worker makes that directory at start, mode 0700, and refuses to start when it has another owner or a wider mode, or when any directory above it is one another user could write (a lane that can write the parent can rename the directory and put its own in its place); a directory others can write is accepted only with the sticky bit, and every directory above must be the worker's or root's. The lease's directory is one the worker writes, so an existing `worker.toml` that sets `lease` outside a `state` only the runner's user can enter starts unchanged; one that sets neither `lease` nor `bare` there needs `bare` set, and the worker's error says so. To push, the worker asks the runner for a bundle of the commit (`git` call `bundle`), refuses a bundle that holds anything but `refs/yard/bundle/<ticket>` at the expected commit, fetches it into its bare repository, and pushes by refspec from there with its own token. No hook, `core.fsmonitor`, credential helper or `insteadOf` a lane plants runs with that token, since none of them is in the bare repository. The runner refuses the write calls themselves.

The push keeps the fences of section 5. The worker takes its bare repository's lock first, and only then asks the runner for the bundle, which the runner makes under the ticket's lock with the connection and `closed/` checks; a push that waited behind another ticket's therefore finds, after the wait, its connection gone or its ticket closed, and pushes nothing. A remote branch delete takes the same lock, so it runs before a push's fetch or after its push, never between. The branch a push goes to is not read from the worktree's config, which a lane can write: it is the ticket's own `yard/<ticket>`, or the branch yardd imported the ticket on, which the worker records (in `<bare>/.imported/<ticket>`) when it forwards `worktree_on` or `locate` with that branch. A worktree that tracks any other branch is refused.

The conductor does not change: it still calls `self.git` and `self.jobs`, and still reads only the event log and `GitHub::read_pr`. The pass lock in `<jobs.state>/passes` stays on the box, since every pass runs there.

Git on the lane host authenticates to GitHub for fetch and push with tokens from `yardd`. Every git process yard starts has `yard credential` as its only helper for `github.com`. That helper asks `yardd` for a 1-hour agents-App installation token for the repo (`gh-token`), over the socket or, on a host reached by URL, the network API (identities.md sections 3 and 5, and identities.md (The network API)). A lane's token gets `contents` read. The worker's token gets the conductor's set, for the push from its bare repository. No lane host holds a GitHub credential, and no clone stores one. This is required before a host runs a repo other than yard's own.
- Superseded: `yardd` sending a token with each `git` call, which the worker handed to git through `GIT_ASKPASS` (`yard askpass`). The helper asks for the token when git needs it, so a long call never holds a stale one. yard drops `GIT_ASKPASS` from every git process it starts. There is no `askpass`.
- Rejected: each host's clone holds its own push credential, as the box's do today. A lane can read it, and on the Mac it is the owner's own login.

## 4. Output and findings

- Findings, verify answers, questions and failed tests travel inside `finished` and `result` as the parsed `JobOutput`. The store gets them through the conductor, as today.
- Files: `RemoteJobRunner::result` copies each file listed in `files` with `fetch` into `yardd`'s own `<jobs.state>/<key>/`, then returns a `JobResult` whose `log` is the copy of the file `finished.log` names, `<jobs.state>/<key>/<log>`: a file, as `LiveJobRunner` returns today, never the directory. Park reports, `fix.done.report` and the roles therefore see box paths, as today. A file over 64 MiB keeps its last 64 MiB, after a line saying so.
- Two places read a report by path. The verify brief reads the fix report on the box: the copy is there. The build brief names the diagnose report's path, which the build job on the lane host would read: change the build brief to inline the report text, as the verify brief already does for the fix report.
- `yardd` never opens a path a worker names. `result` refuses a `finished.log` or `files` name outside `FILES`, and `prepare` quotes a failed check's log in a repair brief only when the log resolves, symlinks followed, inside `yardd`'s own `[jobs] state`; any other path is not read (#113).

## 5. Recovery

The rule that makes this work already exists: a job is recorded under a key before it starts (contracts rule 11), its supervisor outlives whoever started it, and its job dir is the truth. The worker keeps no state either: on start it reads its job dirs and its `closed/` tombstones.

Four fences replace what the pass lock gives an in-process runner, since a call can now outlive the pass that sent it, and a `launch` can wait on a ticket's lock behind a slow `git` call. The worker checks all four under the ticket's lock immediately before it starts a job, never only when the call arrives:

- Per connection: a `launch` or `git` call runs only while the connection that carried it is the worker's live one. A drop fails every call in flight with `HostDown` in `yardd`, so the pass that sent it no longer waits on it; a reconnect is a new connection, so nothing accepted before a partition starts after it. `register.jobs` lists such calls as `pending` until their threads give up, and `registered.stop` may name them.
- Per order: a `launch` that has not started within its `start_within_secs` replies `failed` and starts nothing, however healthy the connection and the host's lease are. An order that waited behind a slow `git` call is therefore dead after a minute, and the pass that sent it starts a new one under its current claim. `yardd` waits that long, after stopping a ticket's jobs, before it treats the ticket's host as quiet.
- Per key: `cancel` leaves a `STOPPED` tombstone and runs under the ticket's lock with `launch` (section 2), so a `launch` still in flight when a close stops the ticket's jobs never starts.
- Per host, a lease: on each `heartbeat_ack` the worker writes `<state>/lease`, the time it sent the acknowledged heartbeat plus `lease_secs`. The worker refuses a `launch` once that time is past, and each `yard supervise` reads the file before it starts its job and every 10 s after, stopping the job, exit `lost`, once the time is past. A worker cut off from `yardd`, or dead while its supervisors live, therefore runs nothing after the lease ends. `yardd` counts the same lease from the last ack it sent, which is no earlier than the heartbeat it answers, so `yardd`'s view never ends before the host's. `yard host forget` waits 60 s past the lease, longer than the supervisors' 10 s check. Config load requires `worker_lease_secs` of at least 120, so a live connection (dropped after 45 s of silence) never outlasts the lease.

A ticket's host is recorded before anything touches its disk: the Claim step appends the new event `placed {host}` under the claim, then calls `git.worktree` on that host. `LiveGit::worktree` returns a worktree that already exists, so a pass that died between the two finds it again.

| Event | What happens |
|---|---|
| Worker restarts mid-job | Supervisors run in their own sessions and outlive it (`KillMode=process` on Linux, `AbandonProcessGroup` on macOS). The worker reconnects and sends `register` with every job dir. A restarted worker has no threads, so it has no `pending` calls. A job whose supervisor died with no `exit` is stopped and reported `lost`, as `LiveJobRunner` does today. Waiting passes wake on the `finished` it sends for each job that ended while it was down. |
| yardd restarts mid-job | Passes die; jobs do not. The worker reconnects with backoff (1 s doubling to 30 s). On `register`, `yardd` runs `reserve_unfinished` for that host against `register.jobs` instead of a local runner. The dispatcher relaunches the host's held tickets; each pass finds its job by key and waits on it. |
| Network down for an hour | Jobs keep running on the lane host until the lease ends (`[service] worker_lease_secs`, default 7200). A pass waiting in `wait_for` gets `None` while the worker is gone and keeps renewing its claim. Any other call to a host with no connection fails with the new `PortError::HostDown { host }`, which the conductor turns into the new `Wait::HostDown`; like `RateLimited`, it does not count toward `pass_failed`. The dispatcher launches nothing for a disconnected host, and a close of a ticket there waits: its `cancel` gets `HostDown`. A `launch` that was waiting on a ticket's lock when the connection dropped never starts; if the network returns before the lease ends, `registered.stop` names it when its ticket closed meanwhile. Claims whose pass ended run out after `lease_secs` (7200), so an hour costs nothing. |
| Host gone, with a claimed ticket | A ticket runs only on the host in its `placed` event (or its newest `placement.moved`, which a role's mark writes, or `yardd` after a long wait for a lane: parks.md section 3), read from the event log by `admit`, so a lapsed claim, or a crash before `claim.done`, never moves the lane elsewhere. After `[service] host_alert_secs` (default 3600) with no worker, `yard status` shows the host as down and `yardd` logs an alert (a board post once the board exists). If the host will not return, a role runs `yard host forget <host>`. It refuses until the host's lease has ended (`worker_lease_secs` plus 60 s since the last ack), so every job there has stopped even if the host was only cut off. A worker's registration and `forget` exclude each other: a `forget` that starts while a worker registers waits for it, then refuses because the worker is connected; one that runs first finishes before the worker's stop list and forgotten-worktree scan are read. Then every ticket placed on it parks with the new reason `host_lost`, and its later `git` calls (cleanup after a close) run on the box's own clone, where removing a worktree that is not there succeeds. The role closes each ticket and files a fresh one. Work not pushed is lost. If a forgotten host connects again, `registered.stop` names its leftover jobs, and `yardd` sends `remove_worktree` there for each ticket `forget` parked before it sends anything else; a removal that fails ends the registration, so the worker connects again and the removal is tried again. A role moves a ticket between hosts with `yard ticket mark <ticket> host:<name>` (parks.md section 3, "Moving a placed ticket"). The one move `yardd` makes is of a ticket that has waited `service.lane_wait_move_secs` for a lane on a host that is up (parks.md section 3, "Moved after a lane wait"), never because its host is down. |

After a `yardd` restart, with no schema change:

- A host that has placed tickets and no connected worker counts as down from the time `yardd` started: `yard status` shows that time as `down_since`, and the `host_alert_secs` alert counts from it. A host with no placed ticket whose worker has never connected still shows `down_since: null`.
- `yard host forget` is refused until `worker_lease_secs` plus 60 s after `yardd` started, and the refusal says when it will be allowed. The early part of a down time from before the restart is lost; that is accepted.

The worker also writes `<state>/lease` on `registered`, from the time it sent `register`. `yardd` gives each order `start_within_secs` of 60. The alert is a board post to the role `[alerts] host` names (console-api.md (Alerts a role acts on) says when the owner gets it) and a log line, once each time a host goes down; `yard status` marks such a host `alert: true`. It is the one alert for a dead host: the `host:<name>` wait condition raises none. Its role's close of it is refused while the host is down, and `yardd` closes it, and the owner's card made from it, when the worker registers. A ticket `forget` parked is placed nowhere: its passes, close included, run in `yardd` with the box's own clone and job runner. Admission treats it as local too: it does not wait for any worker, the service host's included, so its close completes while that worker is down.

## 6. Lane cap and build slots per host

Both caps already exist per host: `[hosts.<name>] lanes` and `builds` in the config, and the `slots` table that a role sets with `yard caps`, never above the worker's `capacity`. What changes is that the dispatcher reads them for every host instead of only `[service] host`.

- Effective cap for a host = the lower of flywheel's cap (`slots`, else config) and the worker's `capacity`. The host's ceiling lets whoever runs it lower the load without touching `yardd`.
- A connected worker that has not yet sent its first `capacity` has zero lanes and zero builds: nothing starts or builds on the configured limits, which its ceiling may be below. Until yardd has read that `capacity`, a launch on the connection fails as on a down host and the pass waits, so a build slot taken on the caps of a moment before (the host down, or an earlier connection) starts nothing over the new ceiling.
- A ticket placed on a host no longer in `[hosts]` is listed as unplaced whether it holds a claim, is blocked, or is a candidate. A close needs no free lane: it ends a ticket's work, and a ceiling at zero must not keep it from stopping its job.
- `Shared.slots` becomes one `BuildSlots` per host; `Gated` takes the pass's host's.
- Slot order: first, while its repo's main is red, a build of the ticket marked as main's fix (`fixes_main`) takes the next free build slot ahead of every other waiting build, merge checks included (order.md section 4, The fix of a red main goes first for a build slot). Then a merge check (the repo's `merge_check`, run at the merge step) goes ahead of every other build and check waiting on the host, since it is short and its result ends a ticket. A slot that frees while a merge check waits is kept for it; other builds take a slot only when one is free beyond the merge checks waiting (t-626).
- Each tick, the dispatcher runs held tickets on their own host as today, then places each ready ticket on the connected host that serves its repo (`capacity.repos`) and has the most free lanes, ties in config order. The sweep rule and red-main rule stay as they are.
- `admit` counts lanes per host. `yard run <ticket>` through `yardd` accepts `--host` naming any connected host.
- `yard status` lists each host: connected or down since when, lanes in use of cap, builds in use of cap.
- A host whose worker never connected shows `connected: false`, `down_since: null`. A host with no `worker_token` shows `connected: true`, `in_process: true`.
- `yard run --host <h>` is refused up front when `<h>` does not list the ticket's repo, naming both.
- A ready ticket whose repo no connected host lists, or a ticket placed on a host no longer in `[hosts]` (it waits as on a down host, and nothing of it runs or stops in `yardd`), appears in `yard status` as `unplaced: [{ticket, repo, why}]`, recomputed each tick even while launching is paused, with one log line per ticket per run of `yardd`, not per tick.

## 6a. A cap on jobs, beside the cap on lanes

The lane cap counts a ticket from its claim until it is parked or done, "whether it is running or waiting on CI". A lane therefore stands for two things at once: a worktree, which costs disk, and a running model session, which costs memory and a subscription's rate. They are not used together. Measured over five days on the busiest host: six or more tickets held its six lanes two thirds of the time, and about three jobs were running on average. A ticket waiting on CI or between two steps kept a lane from a ticket that had work to run.

A second fault, in the same place. A ticket that is unparked needs a free lane, and held tickets are tried before ready ones. A claim lapses when its lease does, so a ticket parked longer than the lease came back as an ordinary ready ticket and waited behind every ticket claimed since. One waited fifteen hours after its unpark while ten others started.

| Item | Rule |
|---|---|
| The lane cap | Unchanged in what it counts: tickets this host holds that are not parked, running or not. It bounds the tickets at work and the branches moving against one base. It does not bound worktrees: a parked ticket keeps its worktree and takes no lane, so disk is held by the free-space floor (repos.md section 5), not by this cap. Its name and its settings stay |
| The job cap | New, per host: model jobs running at once. It bounds memory. A check is not a job here: it takes a build slot, as today. The cap is per registered host, not per machine. The review worker registers as its own host (`worker:review`) and its jobs count under that host's `capacity.jobs`, never under a lane host's. It has no lanes, so nothing fills in for it: with `capacity.jobs` unset the review worker has no job cap, as today; where one machine runs both, as the box does, whoever runs it divides the machine's memory between the two ceilings, and the two ceilings are the only limit on model jobs there. The memory floor (repos.md section 5) holds a lane host's new placements and builds; it does not hold a model job on a lane already held, and the review worker reports no gauges at all. So the job caps are set to what the memory bears at its worst, not to what the floor would catch. A role's activation is not a ticket's job and is not counted either: it runs under its own limits (roles.md), so a full job cap never keeps a role from starting, and a role's session takes no slot from a lane |
| The console's `summarise` job | Outside the job cap, as an activation is (console-api.md (Summarise)). The owner presses for it and waits, it is short, and its own daily cap and reserve bound what it spends. Rejected: counting it, which would stall the button behind lane jobs at the busy times a summary is wanted |
| Who sets it | As the lane cap: `[hosts.<name>] jobs`, the worker's `capacity.jobs`, and any role with `yard caps --host <h> --jobs <n>`. The effective cap is the lower of the role's and the host's ceiling, each filled in when it is not given: the ceiling is `capacity.jobs`, else `capacity.lanes` (for a host that runs in process, `[hosts.<name>] jobs`, else its `lanes`); the role's cap is the one set with `yard caps`, else `[hosts.<name>] jobs`, else the effective lane cap. So a host where nobody sets `jobs` runs as it does today |
| A job that finds the cap full | The pass ends as a wait `yardd` set itself (`Wait::Held`, as for a full build slot): no wait condition, no park, no error. The ticket keeps its lane |
| Which waiting ticket gets a free job slot | Effective priority as order.md section 3 gives it: `urgent` first, among urgent tickets a red main's fix first, then the time `urgent` was set; then `normal`, then `low`. Then the earliest claim. Milestones and whether a ticket is started do not order job slots: work in flight is finished before work newly claimed. A ticket is waiting for a job slot from the pass that was refused one until it gets a slot, parks, is held, loses its lane or closes: a pass that ends without asking again ends the wait, and no clock does, so a `wait_secs` of 0 keeps the place until the ticket's next pass. A free slot goes to the first waiting ticket in this order, and a ticket that asks while a waiting ticket ranks ahead of it is refused. A ticket that has not yet asked is not waiting: between two tickets that both ask for the first time, the first to ask gets the slot. `yardd` keeps the waiting set in memory, so after a restart it is empty and the first slots go in the order tickets ask, until each has asked once: one job starts out of order for each slot free at a restart |
| A resumed ticket | This row orders lanes, not job slots: a ticket waiting for a job slot already holds a lane. order.md section 3 gives the order lanes go in, and this row adds its last keys. Within those keys, a ticket that has a placement and is not parked is tried before a ticket not yet placed, whether its claim is live or lapsed; placement does not lift a `low` ticket over an unplaced `normal` one of its milestone. A placed `normal` ticket goes before milestone order, as a started one does; a placed `low` ticket goes first within its milestone rank and effective priority. Among placed tickets the one that has waited longest goes first: the time of its last unpark, or of its placement when it was never parked. An urgent ticket not yet placed still goes ahead of a normal one that is resuming, and while main is red its `fixes_main` ticket goes ahead of every other urgent ticket, placed or not (order.md section 3). Among the other urgent tickets a placed one goes ahead of an unplaced one whose `urgent` was set earlier |
| A `fixes_main` ticket | While its repo's main is red, and only then, it may start a job over a job cap a role set, under the host's ceiling, one per repo, as it may start over the lane cap (order.md section 4). At the ceiling it takes the next job slot that frees, ahead of every other waiter |
| After a restart | `yardd` counts the model jobs its hosts report as running or pending (`register.jobs`, or its own job rows for a host in process) before it admits any, as it does for build slots. A pending job holds its slot until it is reported running, ended or stopped: its supervisor may already be starting. A review worker connected that has sent no `capacity` yet has a job cap of zero until it does, so a job it still runs after a restart is counted before any is admitted |
| A repo's ceiling | `[repos.<name>] lanes` and `builds` stay. A repo gets no job ceiling |
| A sweep | Its rule stays on lanes: a sweep holds its whole repo against other lanes, running or not |
| `yard status` | Each host shows `jobs: <n> of <cap>` beside `lanes: <n> of <cap>`, and `waiting: <n>` for the lanes held with no job running (on CI, between steps, or for a job slot); the JSON keys are `job_slots` and `lanes.waiting`. A host with no job cap (a review worker that gives none) shows `jobs: <n>` with no cap, and `job_slots.cap` is `null` |
| The spend brake and the quota share | Neither reads a cap. The spend brake compares a ticket's cost, summed over its jobs; the quota share sums tokens by kind of session. More lanes changes neither; more jobs spends faster and is what a role watches them for |
| How many lanes a base branch bears | A role reads it from the record, not from a rule: how often a ticket parks `merge_conflict` and how long those parks last, which `GET /api/rounds` gives in the `merge_conflict` row of `parks[]`, set against the tickets merged in the same window. parks.md section 5 gives that row. The cap does not wait for the measure. Lanes are raised while that holds and lowered when it climbs |

What a role does with it: raise a host's lanes to what its base branch bears, with the disk's floor as the stop, and set its jobs to what its memory bears beside its build slots. Both are `yard caps`, under the worker's ceilings.

What neither cap does. A subscription's quota and GitHub's hourly request limit belong to an account, and every host draws on the same one. A cap per host cannot keep two hosts together from draining it; that needs a budget across hosts, which this section does not give.

Rejected: renaming `lanes` to a count of tickets in flight and giving `lanes` the new meaning. Every config, `yard caps` call and document would change to say what they say now. Rejected: deriving one cap from the other (in flight as twice the jobs). The two track different things, disk and memory, and hosts differ in both. Rejected: a limit on how long a parked ticket keeps its place. A parked ticket takes no lane; its place costs nothing until it is unparked, and the tickets that resume ahead of new work are never more than the host held. Rejected: letting a waiting-on-CI ticket give up its lane. It would then need one to take its fix round, and a ticket one fix from done would wait behind new work, which is the fault above.

## 6b. Why a ticket waited

The problem. A ticket that could run and does not is held by one limit at a time: a cap, a floor, a build slot, GitHub, the spend brake. `yardd` works out which one every tick and keeps none of it. The reason a ticket is not placed lives in memory (`unplaced`), a run that ended in a wait records only the word `wait`, and a condition's row is deleted when it closes. So nobody can say where a week's waiting went, and a cap is tuned by guess.

The rule: `yardd` records each stretch a ready ticket spent waiting, with the one limit that held it.

| Piece | Rule |
|---|---|
| Which tickets | An open ticket that is not parked, not held (`yard ticket hold`) and has no open blocker, from the tick it is first ready until it closes. A parked, held or blocked ticket is not waiting on a limit; parks.md section 5 reports parks |
| What a stretch is | A row of `ticket_waits`: `ticket`, `reason`, `host` (null when no host is in question), `cause` (null, or a fixed word or words the reason's row below gives; it holds no measurement), `detail` (null, or the text `yardd` gives today for that refusal, as it stood when the row opened; free memory and the like go here), `holds_lane` (whether the ticket counted against its host's lane cap when the row opened, by the lane-cap rule of contracts.md; a placed ticket that was unparked and waits to get a lane back does not), `started_at`, `ended_at` (null while open). A ticket has at most one open row, and a ready ticket with no job always has one: `tick` when nothing refused it. A ticket with a model job running has none. A job of any kind that takes a build slot (a check, a build, a fix) and is reserved but still waits for the slot is the "Inside a pass" row below |
| When it is written | Not per tick. Each tick the dispatcher has, for every such ticket with no job, the first refusal it met; when that reason, host, `cause` or `holds_lane` differs from the ticket's open row it closes the row and opens another, in one transaction. So an `outranked` ticket gets a new row each time a different ticket takes the slot. A job starting, a park, a hold, a blocker or a close ends the open row |
| Between passes | A pass that ends in a wait opens the row with the reason of its `Wait`. Until the time `yardd` set for the retry, the dispatcher leaves that row alone, whatever it would refuse: the ticket is waiting on what the pass met. From the retry time the ticket is judged like any other, so the next pass ends the row, or the dispatcher's refusal (`paused`, say) replaces it |
| Inside a pass | The time any job spends waiting for a build slot is a row too, with reason `build_slot` and the cause in `cause`, opened when `take` first holds it, split when the cause it is held for changes (full, then memory), and closed when it gets the slot or gives up. It is the one row a ticket may have while a pass runs |
| After a restart | `yardd` keeps one row of `yardd_runs` per run: `started_at`, `first_tick_at` (null until the run's first tick), `version` (the running binary's version, written when the run starts; System's `deployed`, console-api.md (System)) and `last_seen_at`, rewritten at each tick and in each transaction that opens or ends a row of `ticket_waits`. A run writes no row of `ticket_waits` before its first tick, since ticks start the passes, so every time in a row of a run lies between that run's `first_tick_at` and its `last_seen_at`. On start `yardd` ends every open row at the last run's `last_seen_at` (a run that never ticked has none open) and writes the new run's row, in one transaction, so a crash during start leaves either both or neither; the first tick opens new rows |
| Time recorded | A run recorded from its `first_tick_at` to its `last_seen_at`; the run that is answering recorded to now, as its open rows count to now; a run that never ticked recorded nothing. Everything else in a window is not recorded: `yardd` was stopped, was starting, or ran for up to one tick before it stopped. It is reported as not recorded, not as down, and no row lies in it |
| How long rows are kept | `[store] wait_days`, default 90 and at most 90, the longest window `GET /api/rounds` takes; older closed rows are deleted once a day. A read over a longer window says so: it carries `held_from`, the latest of the window's start, the first `started_at` in `yardd_runs` (when recording began) and the time the daily delete last cut at, which the store keeps and which only moves forward. It is not read from the rows or from the setting, so an old open row, an empty table or a `wait_days` raised after rows were deleted does not move it back, and System and `yard waits` print "since <date>" when that is not the window's start |

The reasons are a closed list in code. A refusal `yardd` gains later gets a name here before it merges.

| Reason | The limit | Today's source |
|---|---|---|
| `lane_cap` | Every lane on the host was taken for the whole tick. `cause` is `placed` for a ticket resuming and `unplaced` for a new one | admission |
| `outranked` | A lane or job slot was free or came free in this tick and went to a ticket ranked above this one. `cause` is that ticket and the key that ranked it (`t-12 priority`), one per key of order.md section 3 and section 6a: `priority`, `main_fix`, `urgent_time`, `placed`, `started`, `waited_longer`, `claimed_earlier` (a job slot, section 6a), `milestone` or `id` | admission |
| `repo_lanes` | The repo is at its lane ceiling | admission |
| `job_cap` | Every job slot on the host was taken for the whole tick (section 6a). `cause` as for `lane_cap` | admission |
| `build_slot` | No build slot: full, the repo's share, a guard, memory or disk: `cause` is `full`, `repo_full`, `guard_disk`, `guard_memory`, `guard_cpu`, `spacing` (a build 30 seconds after the last start on a host that reads its CPU pressure: repos.md section 5), `unread`, `clearing` (the repo's cache is being cleared), `unkept` (the slot's hold could not be stored), `memory`, `disk` or `main_fix` (a red main's fix that fits waits too, and goes first: order.md (The fix of a red main goes first for a build slot)), one per variant of `HeldBack` and per limit a guard holds for, and the figures are in `detail` | `HeldBack` |
| `memory`, `disk`, `cpu` | The host is past that floor, or its CPU pressure ceiling (repos.md section 5) | placement, admission |
| `host` | No connected host lists the repo, the host is down, or it has sent no reading | placement, admission, `Wait::HostDown` |
| `no_tools` | The host has no tools version yet (section 9) | `Wait::NoTools` |
| `paused` | Launching is paused | admission |
| `sweep` | A sweep ticket holds the repo, or this one is the sweep and lanes are busy | admission |
| `spend` | The spend brake | admission |
| `backoff` | `yardd` is waiting before it retries a failed launch | `not_before` |
| `ci` | Checks are running, or a run is being started again or has not finished failing | `Wait::ChecksPending` when not `ci_queued`; `Rerun`, `FailedRunNotDone` |
| `ci_queued` | A required check is waiting for a runner, as far as `yardd` has sighted it: from its queued sighting, which comes well before the alert's threshold. This design adds no reading of GitHub. A wait is `ci` until the sighting is written, so a queue that clears between two reads is counted as `ci`. It is what `queue_clock` answers today, called and not written again: the wait is `ci_queued` when that function gives the queue a start for it, which leaves out a sighting for an earlier head or step and one from before the event that started this wait. `yardd` records a queued sighting only on `ChecksPending`, and this reason follows it: it is not given for the other two | `Wait::ChecksPending`, with that event |
| `github` | GitHub refused, limited or did not answer a call, or its read of the pull request is stale | `Wait::RateLimited`, `Pr`, `PrNotRead`, `StaleConflict` |
| `main_red` | A merge held while main is red | `Wait::MainRed` |
| `merge` | GitHub refused the merge for another reason | `Wait::MergeRefused` |
| `merge_lock` | Another ticket holds the repo's merge lock (contracts.md, the merge step; t-473). `cause` is that ticket, `detail` the repo | `Wait::Held` |
| `own_limit` | `yardd`'s own limit on a port | `Wait::Held` |
| `no_model` | No model on the step's list can be used | `Wait::NoModel` |
| `pass` | Another pass of the ticket is still running | `Wait::PassRunning` |
| `tick` | Nothing refused it: it waits for the dispatcher's next tick | the dispatcher |

`Wait::Held` is given for five limits today or by section 6a: a port's limit, every build slot taken, a merge held while main is red, a full job cap, and a repo's merge lock held by another ticket. It gains a field naming which, and maps to `own_limit`, `build_slot`, `main_red`, `job_cap` or `merge_lock` by it.

Where it is read:

| Place | What it shows |
|---|---|
| `GET /api/rounds` | `held[]`, over the window: per reason and host, the number of tickets, the total time, the median and 90th percentile stretch, and the most tickets waiting at once. An open row counts to now. Each row also gives `lane_secs`, the part of its total spent by tickets that held a lane while they waited, so a large `ci` or `job_cap` row reads as lanes held with no job. `unseen_secs` is the time not recorded in the window: the window from `held_from` to now, less the time recorded by the rule above, so the totals are not read as all the waiting there was. It sits beside `waits[]` (parks.md section 5), which counts conditions. Field by field: `held[]` rows carry `reason`, `host` (string or null), `tickets` (distinct tickets), `total_secs` and `lane_secs` (ticket-seconds: each stretch's seconds summed over tickets, so two tickets waiting together count twice and the total can pass the window; `lane_secs` is the part of `total_secs` spent by tickets holding a lane), `median_secs` and `p90_secs` (nearest rank, over the stretches), `peak_tickets`; longest `total_secs` first. Each stretch is clipped to the window. Top level: `held_from` (ms) and `unseen_secs` (integer wall-clock seconds from `held_from` to now that no run recorded, not part of any `held[]` total). That ticket adds these rows to console-api.md's `/api/rounds` table with the fixture, since the console check holds the table and the fixture to the server's reply |
| The System tab | A table from `held[]`, "Where waiting went", largest total first, with a last line, "Not recorded", and a link to the parks report beside it, since stopped tickets are not in this table |
| `yard ticket show` and `GET /api/tickets/<id>` | The open row: `waiting: <reason> on <host> since <time>`, and in JSON `waiting: {reason, host, cause, detail, since}` or null |
| `yard waits [--days <n>] [--json]` | `held[]` as a table, for a role with no browser. `--days` defaults to 7, as `GET /api/rounds`, and is at most 90. No repo filter: `held[]` has no repo |

What a role does with it: a cap or a floor is raised when its reason leads the table and lowered when it never appears. The numbers also decide whether quota needs a rule of its own: `no_model` and `spend` are the quota's two marks here.

Rejected:
- A record per tick. Thirty seconds times every waiting ticket is a table nobody reads, and the stretch is what is asked for.
- Events in `events`. A stretch has a start and an end, and summing pairs of events over a week is a query written once per reader.
- Keeping the closed conditions. A condition is shared by many tickets and names no cap: it cannot say a ticket waited for a lane.
- Counting parked, held and blocked time here. Those are decisions, not limits, and parks.md already reports them.

## 6c. Test threads per job

The problem. A host's `builds` cap counts yard's own checks. A builder or fix agent can still run the full `cargo test` from its lane's shell, and nothing counts that. Rust's test harness starts one thread per core, so one full run of yard's suite holds four or five of the Mac's eleven cores for about ten minutes. Two such runs beside a capped check put the Mac at load 37, the load behind most test timeouts filed as flakes.

The rule: every model job a worker launches runs with `RUST_TEST_THREADS` set to its host's `test_threads`, so one `cargo test` in a lane uses about that many cores.

| Piece | Rule |
|---|---|
| Where it is set | `worker.toml` `test_threads` for a worker's host, the review worker's included; `[hosts.<name>] test_threads` in `yard.toml` for a host that runs inside `yardd`. Default 4. There is no fleet-wide key: each host is given its own number. A change takes a restart of the worker, or a restart of `yardd` for a host in process |
| 0 | Unset: yard passes nothing, and the job gets what its environment would have given it |
| Which jobs | Every model job: build, fix, questions, review, behaviour review, verify, and the rest. Not a role's activation, which is not a lane's job, and not yard's own check or base run, which start from a cleared environment and keep full parallelism under the build-slot cap |
| An existing value | Yard sets its value last, over the order's environment and the host's own: it is the host's limit, not a default. An agent that sets the variable on its own command line is out of reach; its brief covers that |
| A Fiber job | Fiber's hub builds every session's environment and takes none from the job, so the variable cannot be set in the session. The Fiber driver adds one line to each prompt it sends, naming the value and telling the agent to run `RUST_TEST_THREADS=<n> cargo test`. This is an instruction, not an environment: the same reach as the row above. Fiber's `start` takes `overrides` (`-c key=value`), but none of Fiber's configuration keys reaches a session's tool environment (checked against `docs/configuration.md` and `docs/invocation.md`, "A session's environment"), so yard cannot set the variable there. Missing Fiber feature: a way for `start` to set variables in the session's tool environment (an override key, or an `env` argument), which t-446 adds once aakshintala/fiber#5827 lands. An operator who needs more exports the variable in the hub host's login shell, which the hub captures (Fiber's `docs/invocation.md`, "A session's environment") |
| Where it is shown | The worker sends its `test_threads` in its `capacity`, and `yard status` prints each host's value beside its ceilings (`test_threads <n>`, or `unknown` for a worker that has not sent it). `yard settings` prints it from the same place once that command exists (settings.md) |

Rejected: 2 threads. A targeted run barely slows at 4, and a full run still finishes in reasonable time (owner, 2026-12-08). Rejected: counting an agent's own `cargo test` against the build slots. Yard does not see a command an agent runs in its shell.

## 6d. A build or fix job tests its own change

Decision P-2795, a light-gate trial (owner, posts 2785 and 2793).

The problem. The local check and a pull request's CI no longer run the test suite; the suite runs on main only, after merge. So a build or fix job is the only place its own change gets tested before it merges.

The rule, for every build and fix job in this repo:

1. Before handing off, the job runs the tests for the code it changed (`cargo test <module path or test name>` from `yard/`), and adds or updates tests for any behaviour it adds or changes.
2. In its handoff the job answers two questions: "What changes did you make?" and "How do you know it works?" The second names each test command it ran and that command's result.
3. A review reads that answer against the diff. Missing tests for changed behaviour, or a claim that no command backs, is a finding.

## 7. Linux pieces

Four units, all system units, so they start at boot with nobody logged in. `yardd` runs as `yard`. The worker is two processes, as identities.md section 3 requires:

| Unit | User | Holds | Does |
|---|---|---|---|
| `yard-worker.service` | `yard-worker` | The worker token | Talks to `yardd`, drives the conductors, and asks the runner to start each job, check and git command. Never opens a worktree file |
| `yard-runner.service` | `yard-lane` | No token | Listens on `/run/yard-runner/runner.sock` (0660, owner `yard-lane`, group `yard-worker`); starts what the worker asks for in a worktree, with that lane's token in the job's environment, and answers with results |

The runner speaks the same messages the worker takes from `yardd` (`launch`, `find`, `cancel`, `git`, `fetch`, `result`; section 2), so the worker forwards them and adds nothing. Four more go between the two alone:

| Message | From | Fields | When and why |
|---|---|---|---|
| `jobs` | worker | `id` | Reply: `[{key, state}]`, every job dir under the state root, as `register.jobs` takes it. The worker sends it before each `register`, since it opens no job dir itself |
| `repos` | worker | `id` | Reply: `["owner/name", ...]`, each clone under the runner's `clones` root, as `capacity.repos` takes it. The clones are `yard-lane`'s and mode 0700, so the worker cannot scan them; it asks before each `capacity` |
| `remove` | worker | `id`, `key` | Remove the job dir under `key`, with a check's base run and rerun, once `log.next` said its ticket is closed and `yardd` holds its log whole (t-620). Under the ticket's lock; refused, removing nothing, while any of them has not ended or the runner still waits on it. The worker asks again on its next read |
| `ended` | runner | `key` and the fields of `finished` | Sent to every connected worker once a job ends; the worker sends it on to `yardd` as `finished`. The runner waits on each job it starts, and at its own start on each job left running |

The worker opens one connection to the runner per connection to `yardd`, and closes it when that one drops. The runner checks section 5's fences under the ticket's lock, with "connection live" meaning that runner connection, so a call held from a dropped `yardd` connection starts nothing. Such a call is not listed in `register.jobs`: it can never start. A `launch` goes on with what is left of its `start_within_secs`. Recovery is unchanged: supervisors are the runner's children and outlive both units.

Every job runs as the runner's user, so the runner takes a connection only from another user: `yard runner --confined` checks the peer's uid (`SO_PEERCRED`) at `accept` and closes a connection from its own, which a lane's job could otherwise use to `cancel` or `remove_worktree` another lane's work. The worker never opens a worktree or a file in a job dir. It keeps the lease (section 5) in a file the runner and each job read and cannot write: the config's `lease`, in `/var/lib/yard-worker` on the box, a directory only `yard-worker` writes. Both processes read one `/etc/yard/worker.toml`; the runner ignores `token_file`, which the worker needs. The token file is owner `yard-worker`, mode 0400: its group, which the runner's unit shares to reach the socket, cannot read it. The runner unit sets `PATH` itself (the lane user's `.cargo/bin` first), which every job and check inherits: the worker config has no `PATH` key. `yard runner --confined`, which the runner unit runs, refuses to start while it can read the token file or write the lease or its directory.

The socket is in `/run/yard-runner`, not `/run/yard`: `yardd.service` already has `RuntimeDirectory=yard`, and systemd removes a unit's runtime directory when that unit stops, so two units sharing it would delete each other's sockets.

Rejected: one worker process as `yard-lane`, which this section proposed first and the first worker builds used. Repository code a job runs then shares a uid with the worker, reads its token from its file or `/proc/<pid>/environ`, registers as the worker, and can record an approving review. No host runs a repo other than yard's own without the split.

`deploy/systemd/yard-lanes.slice`:

```ini
[Unit]
Description=yard lanes: every job on this host

[Slice]
MemoryHigh=70%
MemoryMax=80%
CPUWeight=50
```

`deploy/systemd/yard-worker.service`:

```ini
[Unit]
Description=yard worker
Wants=network-online.target
After=network-online.target yardd.service yard-runner.service
Requires=yard-runner.service

[Service]
Type=simple
User=yard-worker
Group=yard-worker
Environment=YARD_WORKER_CONFIG=/etc/yard/worker.toml
ExecStart=/usr/local/bin/yard worker
Restart=always
RestartSec=5
# Jobs outlive a worker restart; only the worker process is stopped.
KillMode=process
# A cargo or model job killed for memory does not stop the worker.
OOMPolicy=continue

[Install]
WantedBy=multi-user.target
```

- `deploy/systemd/yard-runner.service` is the same unit with `User=yard-lane`, `Group=yard-worker`, `Slice=yard-lanes.slice`, `RuntimeDirectory=yard-runner` and `ExecStart=/usr/local/bin/yard runner --confined`, and no `Requires=`; it keeps `KillMode=process` and `OOMPolicy=continue`.
- Every job is a child of the runner, so it lands in `yard-lanes.slice`: lanes get 80% of memory at most and half the CPU weight of `yardd` and the roles, which stay in `system.slice`. Today checks run inside `yardd`'s unit; slice 1 moves them out.
- `yardd.service` is unchanged. `After=yardd.service` only orders the box's worker; a worker starts fine before `yardd` and retries.
- The percentages are a starting point for flywheel to tune; they are not the owner's call.
- Harness logins. Each harness on the box keeps its login in a file under the user's home, not a keyring, so a unit that sets `HOME` can read it with no login session. Still UNVERIFIED as `yard-lane`: nobody has run a harness as that user, and no Claude login exists on the box today. Slice 5 tests each harness the config names.
- A harness that needs a user session. One harness runs a per-user hub as a systemd user service, which needs the user's service manager, and a system unit with `User=yard-lane` has none. The owner's steps therefore turn on lingering for `yard-lane` (`loginctl enable-linger yard-lane`), and the runner sets `XDG_RUNTIME_DIR=/run/user/<uid>` for its jobs when it is unset and that directory exists. Rejected: a second system unit for the hub. It would put one harness's layout into yard's units. Slice 5's test starts a job of that harness from the runner after a boot with nobody logged in.
- The uid split is the only containment. The harnesses' own sandboxes cannot start on the box (unprivileged user namespaces are restricted), and a new user does not change that. Nothing in this design counts on a harness sandbox.
- A test that must not descend from a model session runs as the conductor's check, never inside a job's own session: a check the runner starts has no harness for a parent. A repo with such tests says so in its briefs (fiber#5398 is the case).
- `gh` and jobs. A job's `YARD_TOKEN` can ask `yard gh-token` only for a `contents` read token on its ticket's repo (identities.md section 5), which is what its git fetch uses. It gets no `GH_TOKEN` and can mint no token that writes. The conductor opens the PR, writes its body and posts the verdict; a job reads its ticket from its brief. Briefs do not tell a job to run `gh`, and a job that does is refused by GitHub, not by yard.

Moving an existing host to `yard-lane`: the runner starts from fresh clones under its own roots. Worktrees and build directories made under another account are not handed over; tickets in flight there finish or are relaunched (below), and the old trees are removed by the role that owns the host once nothing runs in them. Build caches under the old account's home do not carry over, so the first builds are cold; with a build directory per slot (repos.md section 3) that is `builds` cold builds, not one per lane.

A ticket's record holds its worktree's path (`claim.done`), and the runner cannot use a path outside its roots. So, on any host:

| Rule | Detail |
|---|---|
| Before a step that needs the worktree | Once a pass, the conductor's `git` call `locate` has the runner test that the recorded path is under its worktrees root and is a worktree of its clone |
| When it is not | The runner makes a worktree for the ticket's branch under its own root, from the head saved under `refs/yard/wip/<branch>` when it descends from the branch's head on origin, and from the branch's head otherwise (parks.md section 3), and the conductor appends `worktree.rerooted` with the old path, the new path and the commit. Later steps read the newest of `claim.done` and `worktree.rerooted` |
| What that needs | One of the two on origin. A ticket with neither has nothing to start from, and parks `job_failed` with `seen` `no worktree at <path> and no pushed branch` |
| At the move | Before the runner is switched on, every in-flight ticket's worktree head is pushed by the account that owns it, so nothing is on the old trees alone. With a push at every job's end (parks.md section 3) that is already true |

macOS: no unit. The Mac worker is started by hand as the owner's account and takes only tickets marked for it (identities.md section 3). The Mac is a lane host, not the factory, so requirement 2 of spec 4.9 (restart at boot with no login) is met by the box alone. The lease (section 5) is the one guarantee that needs a second user: on the Mac the runner, its jobs and the worker are one user, so a job can write the lease file and outlive a worker that lost `yardd`. This is accepted, as identities.md accepts that a Mac lane holds the owner's account: the lease bounds a failing worker, and a job that means to escape it already can, so only marked tickets with no outside text run there.
- Rejected: a LaunchDaemon with `UserName` set to a lane user: it starts at boot with no login, but the harnesses' Keychain logins may not be readable outside a login session, and it needs a second macOS user.
- Rejected: a LaunchAgent in a lane user's login session, for the same second user.
- The worker sets `AbandonProcessGroup`-like behaviour itself on macOS: jobs are started in their own process group, so they outlive a worker restart.

## 8. A single-host install keeps working

- A host whose `[hosts.<name>]` table has no `worker_token` key runs as today: `yardd` uses the in-process `LiveGit` and `LiveJobRunner` for it, with `clones`, `worktrees` and `[jobs]` from `yard.toml`.
- No `[service] worker_listen`: no listener; nothing new runs.
- Config, socket, CLI, events and the store schema of today stay valid. New keys are optional. One new event, `placed`; a ticket with none runs on `[service] host`, as every ticket does today. The other new names are a park reason (`host_lost`) and a wait (`HostDown`), both additions.
- Moving the box itself to a worker is a config change (slice 1), done when the slice is proven, and reversible by removing `worker_token`.

## 9. A job keeps the tools it started with

A lane's job calls tools between its turns: scripts, and the text of the skills its harness loads. Where those are one live checkout, a merge to the tools' repo changes them under every running job. That has cost work: a gate script changed between a lane's dispatch and its collect, the finished run was not recognised, and a duplicate was started.

The rule: pin the tools a job runs, and never pin what a role or `yardd` uses to control the job.

| | What | How it reaches a job |
|---|---|---|
| Pinned | What a job itself runs or reads from the tools' repo | A directory per version, fixed for the job at its start |
| Never pinned | The harness programs, installed per host (harness.md); the `yard` binary, which must equal `yardd`'s version (section 2); the runner; tokens, leases, stops and holds; the choice of model, which `yardd` makes at each launch; a guard a harness runs as a hook; anything that installs permissions or settings; a store that jobs share, such as file claims | Read live, so a tightening binds a running job at once |

- Nothing that checks or stops a job is read from a job's pinned version. A guard hook in the lane user's harness settings is named under `<tools>/current/`, which always points at the newest version.
- A pinned tool that reads state jobs share keeps that state's format readable by every version still installed, since jobs on two versions read it at once.
- A job reaches its tools at one stable pattern, `<state>/<job>/tools/bin/<name>`. Where the lane user's harness allows tools by path, its settings name that pattern. Those settings are written once at the box install, with the lane user's other settings, which is the owner's step; yard changes no allow rule of any existing user, and no deploy changes one.

Config: `yard.toml` gains `[tools] repo` (`owner/name`, a configured repo), `notify` (roles, default all) and `forbid` (strings, default none); `worker.toml` gains `tools`, a directory the worker's user owns and the lane's user can read and not write.

A version is a commit of the tools' repo, named by its first 12 hex characters (harness.md section 1). Before yard started harnesses itself, a version also carried the `delegate` program of its moment and was named `<12-hex sha>-<8 hex of the program's hash>`; a version installed under such a name is still read, and its commit is the part before the hash, but it is never made again: a job that needs it gone fails as below.

| Step | What happens |
|---|---|
| A version is installed | The worker checks the commit out of its clone of the tools' repo with git, so file modes are kept, into a staging directory under `<tools>`, and renames the directory to `<tools>/<version>/`. A version directory is whole or absent, and is never changed once it is there. Then the worker moves the link `<tools>/current` by writing a new link beside it and renaming that over the old one, so a guard named under `current/` never finds the path missing. It runs nothing from the tree. An install is refused, as `tools_failed`, when a file under the tree's `bin/` holds one of the `forbid` strings: a script that calls its siblings by a path in a home directory leaves the pin at its first such call |
| A job starts | The runner resolves `current` once, makes the link `<state>/<job>/tools` to that version in the job's state directory, puts `<state>/<job>/tools/bin` first on the job's `PATH`, sets `YARD_TOOLS` to the link and `PYTHONDONTWRITEBYTECODE=1`, points the harness's skills directory at `$YARD_TOOLS/skills`, and reports the version; `yardd` records it on the job, and reads it from the worker (`tools_of`) for a job it finds again that has none recorded. The runner pins only when `yardd`'s order says `[tools]` is set (`pin_tools`). Every process of the job inherits these |
| A job goes on | A later turn, a resume and a check of the same job read through the same link. Every launch is checked against the version it will run: a new job's `current`, a resume's source, and the version a job dir that exists already names. When that version is gone, the worker installs that commit again, also at its start and at each GC for a version a pending or running job names; when it cannot, the job fails and the ticket parks `job_failed` with `seen` naming the version. A job is never moved to another version without a role's command |
| A role moves a job | `yard job retool <id> [--to <version>]`, by a role or the owner, moves the job's link to `current` or the version named, and the conductor appends `tools.changed` {`from`, `to`, `by`}. The job's next call of a tool gets it. It is how a running lane takes a fix it is waiting on without being stopped |
| A version is removed | By the worker, when no pending or running job on the host names it (a check's base run counts as a job on its check's version: it runs through the check's link after the check's own shell has ended) and it is not `current`, at each job's end (the job that just ended no longer counts), after each deploy and at the worker's start. The list of jobs and the removals are one step that no launch or `retool` picks a version in. That gate is the rule; the newest three are also kept regardless. A job cannot remove one |

The link is a pin, not a control: a job runs as the runner's user and can move its own link, as it can edit its own checkout. The versions and `current` are the worker's and a job cannot write them.

A brief names a tool by its name on `PATH`, or under `$YARD_TOOLS`, never by a path in a home directory.

As built:
- The check that the lane's user cannot write `tools` runs only when the worker and runner are split (section 7): the worker compares the runner's uid and gid, read from its socket, with the tree's owners and modes. On a one-user host the worker and its jobs are one user, so a job can change its tools; the worker logs that once at its start. The pin still holds against a deploy, which is what this section is for; it does not hold against the job itself.
- With the split, the worker asks the runner for the commit's files (`tools_tree`, a git call in the runner's clone of the tools' repo) and installs from what comes back. On a one-user host the worker reads its own clone. Either way a commit the clone lacks is fetched by the host's own git, with the credential helper and settings every yard git command runs with and a token in that one git process's environment (below), never a bare `git fetch`; the `tools` message carries no credential.
- The split-host check resolves the `tools` root (a root that cannot be resolved stops the worker, naming it), follows a link under it once, and counts every group the runner's user is in, not only its primary one. It also refuses a root whose parent, or any directory above it as written or as resolved, the runner's user can write: whoever can write one can rename the root and put a tools directory of its own in its place. A directory others can write is accepted with the sticky bit, which stops them renaming what is not theirs.
- With no `[tools]`, or no `tools` in `worker.toml`, a job starts unpinned and its record has no version. With `[tools]` set and a host that keeps tools but holds no version yet, a launch there waits, and the wait names `yard tools deploy`.
- A harness's skills directory is pointed at the job's version through the harness's own per-job environment variable or config directory, named per harness under `[skills]` in `worker.toml`, never by a link in a shared home. A harness with neither is listed there with an empty value: its jobs start, their records say their skills are unpinned, and the deploy note names it. Every model job's order names its harness, so the table must list every harness a lane on the host uses; a harness it leaves out of `[skills]` and that a job's order names is recorded as unpinned, as is one listed with no variable. On a host with no `[skills]` at all, each model job's record says its skills are unpinned for every harness.
- The job's link lives in `<state>/<job>/tools`, in the job's state directory. It is a pin, not a control: nothing in yard relies on it to stop a job moving its own link. The version on a job's record is the one the job was started with or last `retool`ed to; it is not proof of what the job ran. `yard job retool` is how a role moves a job and it appends `tools.changed`.
- `retool` writes the move down (`job_tools.moving`: the version asked for, who, why) before the worker moves the link, and clears it in the transaction that appends `tools.changed` and records the new version. A `yardd` killed, or a connection dropped, after the link moved and before that transaction leaves the written move; `yardd` reads the job's link from its worker (`tools_of`) at the next `retool` of the job and at each pass of its deployer, and records `tools.changed` from the recorded version to the one the link names, with the `why` of the written move, then clears it. A worker's refusal, or any failure it answers, is followed at once by that read, so a runner that moved the link and lost its answer is recorded too. The runner moves a link only under the ticket's lock and only while the connection that carried the `retool` is open (read as the peer's hangup, so bytes it sent before it went and left unread do not hold it open), and answers `tools_of` under the same lock: a `retool` still queued on the lock when its connection dropped never moves the link, so a link read unmoved means no move is left to come, and the written move is cleared. `yard job show` says a move is written and not yet recorded. `yardd` takes one `retool` at a time from its read of the record to its commit, so two overlapping ones cannot move the link in one order and record in the other.
- `tools.wanted` and the deploy's note are rows of `tools_wanted` and `tools_deployed`, not ticket events: a deploy a newer one replaces before every host answers gets its note when the newer one takes over, naming the hosts that had not answered; the note's title and `## For running work` text are the merged pull request's, read from GitHub by number or by commit, and when it cannot be read the note says so; a deploy by `yard tools deploy` has no ticket. `tools.changed` is a ticket event. A `retool`'s report to flywheel carries a one-line headline of its own, since `--why` may be longer than a headline.
- The supervisor of a model job holds the harness to its timeout and the host's lease itself, and stops it through its process group; nothing it uses for that is read from the version. A version that is gone therefore never decides when the job stops.
- A tree is refused when a file under `bin/` holds a `forbid` string, and so is one where a `bin/` entry is a link that resolves, through any chain of links in the tree, to a file or dir holding one. The check runs on every deploy, including one of a version that is installed already, so a `forbid` string added since refuses it and `current` stays.
- A version a pending or running job names that is gone, and that the worker cannot install again (at its start, at each GC), fails each job on it: the runner ends the job as failed with a line in its log naming the version, and the ticket parks `job_failed`. A launch that finds the same, for a first start or for a resume, parks `job_failed` naming it too.
- The fetch of a commit the clone lacks runs through the host's own git, as every yard git command does, with a GitHub token in the environment of that one git process. On a one-user host the worker's own token is passed to `yard credential`, which asks `yardd` for GitHub's token. On a split host the worker asks `yardd` for a 1-hour token that reads the tools repo's contents and nothing else (`yard gh-token --read-only`, the set any lane's git call gets for a repo), with its own `yard` token in that process alone, and sends only that GitHub token in its one `tools_tree` call; the runner gives it to the fetch as `YARD_GIT_TOKEN`, which `yard credential` answers git with, asking `yardd` for nothing. The worker's own token and a token with the conductor's scope never reach the runner. The GitHub token is never in the `tools` message, the installed tree, the clone's config or a log, and the runner keeps it for the call only. It is as readable from `/proc/<pid>/environ` to a job of the runner's user for the seconds the fetch runs, and what it reads is one repo's contents, which a lane's own token reads already.
- Every dir the worker makes under `tools` (the root when it makes it, the staging dir, a version's dirs, `.deploys`) is mode 0755, and every file it writes there outside a tree 0644, whatever the umask of the worker's service is: the lane's user reads and enters them and writes none. A dir that is there already, such as a root the owner made, keeps its mode, which the start check holds to the rule.
- A running job whose version is gone and cannot be installed again is stopped by the runner by whether it is running, not by whether `exit` exists: a model job is stopped through its supervisor's `ctl`, which stops the harness's process group. The reason goes where the job's failure is read from: a check's `stdout`, a model job's `stderr` and its timeout marker, whose note the job's result appends. Both are written before the stop, since the stop lets the job's own wait read its end and send it, and the worker keeps that first result.
- A check counts as a job on its version from its launch until the wait on it ends, not only until its shell's `exit`: that wait is what starts its base run, and between the two no entry would hold the version. The check's dir holds a `base-wait` file from its launch until that wait ends, so a runner restarted in between still counts the check on its version and waits on it again. A runner that starts finds a failed check with a tools link, no base run and an `exit` written in the last 10 minutes that has no such file (launched before it existed) and gives it one. A host set to pin that has no `current` (removed after the worker registered holding one) starts no new job: the runner answers `no_tools`, which `yardd` reads as the wait for `yard tools deploy` that a host with no version has.

How a version gets there. No role session is needed, and no role logs in to a lane host.

- On `merge.done` of a ticket in `[tools] repo`, in that transaction, or on `yard tools deploy <sha>` by a role for a merge made outside yard, `yardd` appends `tools.wanted` {`sha`, `n`}, where `n` counts up. A commit that is not on the repo's base branch is refused, and so is one not given as a full hash: a version is named by its commit's first 12 characters, so an abbreviation would name another version than the full hash does.
- `yardd` sends each connected worker `tools` {`sha`, `n`} for the newest `tools.wanted`, then, at its own start and at each `register`, to any worker whose `register` shows it behind. So a crash between the merge and the send loses nothing.
- A worker installs one version at a time and moves `current` only to a higher `n`. It answers `tools_ok` {`version`, `n`}, or `tools_failed` with the reason, which is an alert to the roles in `notify`.
- When every connected worker has answered, or 5 minutes after the send, `yardd` appends `tools.deployed` {`sha`, `n`, `hosts`} and writes one `note` post to the roles in `notify`. It holds: the merged pull request's title; the text under the heading `## For running work` in its body, or the line "no `## For running work` section"; each host that has not answered; and, per host, each job still on an older version as job id, ticket and version, the first 30 and then a count. A job on a host that has not answered is listed unless its version is this commit's. That post replaces the message the deploying role sent by hand.
- Jobs started after a host's `tools_ok` use the new version. Nothing running is touched, so a deploy waits for nothing.

`## For running work` is the tools' repo's own rule, checked there: a pull request that changes what a brief must say, or anything a job reads out of a role's post, says so under that heading. Jobs on two versions read one ticket's posts, so the role that writes them needs to know to write what both accept until the older jobs end. yard quotes the section and requires nothing of it.

A change that alters what the next job sees is a major decision, ratified before it merges (roles.md section 2b), so the affected role has changed its briefs by the time a job starts on the new version.

Rejected: holding a deploy until no lane is between two steps. With twelve lanes there may be no such moment, and a forced cutoff brings the fault back. Rejected: a notice with no pin, which reports the fault and does not prevent it. Rejected: a pin with no `retool`, which leaves stopping a lane, and losing its session, as the only way to give it a fix. Rejected: giving the scripts of today's factory a pinned path. Eighty-six places name their checkout by its full path and the harness's allow rules name tools by path, so a pinned copy would need a widened rule; yard's runner sets the path for a job instead, and those scripts go at the cutover.

## 9a. Deploying yardd and workers

`yardd` and the worker binaries are installed by hand from a commit (deploy/INSTALL.md). With the full suite off the pull request gate (the light-gate trial), main's head can hold code no full run has passed, so that commit is never simply main's head: it is the one `yard deploy pick` prints. Tools deploys (section 9) are of another repo, whose own merge rule and CI decide them, and are not gated here.

`yard deploy pick [<sha>] [--repo <owner/name>]` is read-only. It prints a commit and deploys nothing. `--repo` defaults to the one repo `yardd` serves.

- Green: every push run on the base branch at the commit completed with conclusion `success`, and its checks passed. It is read from the same source as the read of main's head that the red-main hold uses (the push runs on main at the commit, then its check runs), so the hold and a deploy agree on what green means. The commit must have a push run of the full suite's own workflow (`yard`, `.github/workflows/yard.yml`): another workflow's passing run does not count, and a commit whose `yard` run is not yet created is not green. A run queued, in progress, cancelled, skipped or failed, or no run at all, is not green. The command never waits for a run: it names the last green commit instead.
- With no commit named, it prints the newest green commit among main's last 50.
- When that commit is older than the build the running `yardd` reports, it still prints it and adds the line `this is a rollback from <running sha>`: the deployer decides, and a refusal would block a real rollback. The build is the commit `build.rs` stamps into each binary (`YARD_BUILD`, 12 hex characters; a build outside a git checkout has none). A running build not among main's last 50 commits adds no line, nor does one that does not know its commit.
- With a full commit hash named that is not green, it refuses, saying the commit's state and naming the last green commit. A short hash is refused before any read.
- With no green commit among main's last 50, it refuses: `no commit in main's last 50 has a passing full run; nothing to deploy`. This holds for a named commit too: a green commit older than the 50th is refused.
- Exit codes: 0 when it printed a commit (the first line is the hash), 1 when it refused. A GitHub read that fails is an error, not a pick.

Every role and admin may run it (identities.md, section 1).

## Owner's steps

Not decisions, but only the owner can do them: write the lane user's harness settings at the install, with tool paths under `<state>/*/tools/bin/` where a harness allows tools by path (section 9); turn on lingering for `yard-lane` (`loginctl enable-linger yard-lane`); make each worker's token file (`openssl rand -hex 32` into a file readable only by `yard` on the box and by the lane user on its host); allow the Mac to reach the box's `worker_listen` port in the tailnet's access rules; log the lane user in to each harness on each lane host.

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment of 2026-12-07: a cap on jobs, beside the cap on lanes | Section 6a |
| Amendment of 2026-12-07: why a ticket waited | Section 6b |
| Amendment of 2026-12-08: test threads per job | Section 6c |
