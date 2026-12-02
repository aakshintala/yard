# Design: the yard worker

Status: proposal, 2026-12-02. Makes spec 4.9 real. Items marked OPEN are the owner's to decide.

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

One long-lived TCP connection per worker, opened by the worker to `yardd`'s address on the tailnet. Frames are JSON lines, the same framing as the CLI socket. Calls from `yardd` carry an `id`; the worker answers each on its own thread, so a slow `git fetch` does not block a `find`.

| Option | Verdict |
|---|---|
| TCP over the tailnet, JSON lines | Chosen. `std::net`, threads, no new dependency, no async runtime (rule 10). Both sides see a drop at once. |
| TCP with TLS on top | Rejected for now. The tailnet already encrypts and authenticates hosts (WireGuard); TLS adds `rustls`, certificates and their renewal for no new protection. Add it if the listener ever leaves the tailnet. |
| HTTP long-poll | Rejected. Needs an HTTP server and client without an async runtime, a second channel for results, and one request per git call. Its one gain, crossing proxies, does not apply on a tailnet. |
| SSH-forwarded Unix socket | Rejected. The lane host would hold an SSH key for the box, which spec 4.9 forbids, and the tunnel is one more process to keep alive. |

`yardd` listens only on the address in `[service] worker_listen`, which is the box's tailnet address. Each worker proves its host with a token: `register` carries it, `yardd` compares it in constant time with the file named by `[hosts.<name>] worker_token`, and a wrong token gets `refused` and a closed connection.

## 2. Messages

One JSON object per line, with a `type`. Calls from `yardd` have an `id`; the worker answers each with `reply {id, ok}` or `reply {id, error: {kind, message}}`, where `kind` is `failed`, `head_moved`, `rate_limited` or `not_mergeable`, matching `PortError`.

| Message | From | Fields | When and why |
|---|---|---|---|
| `register` | worker | `host`, `token`, `version`, `jobs`: `[{key, state}]`, `state` one of `running`, `ended`, `lost` | First line on every connection. `jobs` lists every job dir under the worker's state root, so `yardd` can rebuild slots and wake waiting passes after either side restarts |
| `registered` | yardd | none | The worker is accepted |
| `refused` | yardd | `reason` | Bad token, unknown host, a host already connected, or a `version` other than `yardd`'s. `yardd` logs it and closes |
| `capacity` | worker | `lanes`, `builds`, `repos` (`owner/name` with a clone present) | After `registered`, and again after the worker rereads its config (`SIGHUP`). The host's own ceiling; see section 6 |
| `launch` | yardd | `id`, `key`, `order` (below) | `RemoteJobRunner::start`. The worker writes the job dir and starts `yard supervise`, as `LiveJobRunner::start` does today |
| `started` | worker | `id`, `key`, `handle` | The reply to `launch`: the job dir is locked and running |
| `finished` | worker | `key`, `state` (`succeeded`, `failed`), `exit` (the supervisor's `exit` file: `0`, `exit <n>`, `signal`, `timeout`, `cleanup`, or `lost`), `tokens`, `output` (the parsed `JobOutput`), `files` (`[{name, bytes}]` in the job dir: `text`, `stdout`, `stderr`, `base/stdout`) | Sent once when the worker sees a job end. Not acknowledged: after a reconnect `register.jobs` says what ended, and `yardd` asks with `result` |
| `find` | yardd | `id`, `key` | `JobRunner::find`. Reply: `handle` or `null` |
| `result` | yardd | `id`, `key` | `JobRunner::result`. Reply: the same fields as `finished` |
| `fetch` | yardd | `id`, `key`, `file`, `offset`, `max` | Copy a job file to `yardd`. Reply: `data` (base64), `eof` |
| `cancel` | yardd | `id`, `key` | `JobRunner::stop`. Replies once the job no longer runs; a job already ended or never started is left as it is |
| `git` | yardd | `id`, `op`, `repo`, `ticket`, `worktree`, `args` | One `Git` port call: `op` is the method name (`worktree`, `changed`, `commit`, `current_head`, `push`, `merge_main`, `changed_paths`, `is_ancestor`, `remove_worktree`, `delete_branch`). Reply: the method's return value |
| `heartbeat` | worker | `running` (jobs running) | Every 15 s |
| `heartbeat_ack` | yardd | none | Reply to each heartbeat. A worker that sees none for 45 s drops the connection and reconnects; `yardd` drops a worker it has not heard from in 45 s |

The `order` in `launch` is everything policy decides, resolved by `yardd`, so the worker needs no models, briefs or repo table:

- all kinds: `kind`, `ticket`, `repo`, `worktree`, `findings` (ids sent);
- model jobs: `prompt` (the filled brief text), `model`, `effort`;
- checks: `check`, `check_tests`, `base_branch`, `check_timeout_secs`, `check_env` (names).

This splits `LiveJobRunner::start` in two: `prepare(spec) -> Order` (model pick, cross-family refusal, brief fill; stays in `yardd`) and `launch(key, order)` (job dir, supervisor; runs in the worker). `wait_for`, `result` and output parsing run in the worker as today.

Every message gets a version: `register.version` must equal `yardd`'s `CARGO_PKG_VERSION`. A skewed worker is refused, which is stricter than spec 4.1's alert and simpler: one parse rule at a time.

## 3. Worktrees, clones, git and GitHub

Each lane host has its own clones and worktrees, at the roots in its `worker.toml` (`clones`, `worktrees`). The paths in `claim.done` are paths on the lane host. Nothing on the box reads them.

| Step | Side | Why |
|---|---|---|
| Claim, events, decisions, reviews, findings, slots | yardd | The store has one writer |
| Worktree add, commit, current head, changed paths, merge main, push, is-ancestor fetch, worktree removal, remote branch delete | worker (`git` call) | They read or write the lane's disk |
| Every job: diagnose, build, check and its base run, questions, review, behaviour review, fix, verify | worker (`launch`) | A job reads the worktree; reviews and verifies read the diff there |
| Open PR, read PR, review status, merge, rerun CI, resolution note, close issue or PR, main's CI | yardd (`GitHub` port) | The App keys stay on the box (spec 4.6) |

The conductor does not change: it still calls `self.git` and `self.jobs`, and still reads only the event log and `GitHub::read_pr`. The pass lock in `<jobs.state>/passes` stays on the box, since every pass runs there.

Git on the lane host authenticates to GitHub for fetch and push. OPEN, owner (credentials):
- (a) The lane host's clones hold their own push credential, as the box's do today. Nothing to build.
- (b) `yardd` mints a 1-hour agents-App installation token for the repo and sends it with each `git` call that reaches the network; the worker passes it to git through `GIT_ASKPASS` (`yard askpass`, which prints `$YARD_GIT_TOKEN`). No lane host holds a GitHub credential.
- Recommendation: (b), as spec 4.6 already says "`yardd` issues 1-hour tokens". Build (a) first; (b) is slice 7.

## 4. Output and findings

- Findings, verify answers, questions and failed tests travel inside `finished` and `result` as the parsed `JobOutput`. The store gets them through the conductor, as today.
- Files: `RemoteJobRunner::result` copies each file listed in `files` with `fetch` into `yardd`'s own `<jobs.state>/<key>/`, then returns a `JobResult` whose `log` is that local path. Park reports, `fix.done.report` and the roles therefore see box paths, as today. A file over 64 MiB keeps its last 64 MiB, after a line saying so.
- Two places read a report by path. The verify brief reads the fix report on the box: the copy is there. The build brief names the diagnose report's path, which the build job on the lane host would read: change the build brief to inline the report text, as the verify brief already does for the fix report.

## 5. Recovery

The rule that makes this work already exists: a job is recorded under a key before it starts (contracts rule 11), its supervisor outlives whoever started it, and its job dir is the truth. The worker keeps no state either: on start it reads its job dirs.

| Event | What happens |
|---|---|
| Worker restarts mid-job | Supervisors run in their own sessions and outlive it (`KillMode=process` on Linux, `AbandonProcessGroup` on macOS). The worker reconnects and sends `register` with every job dir. A job whose supervisor died with no `exit` is stopped and reported `lost`, as `LiveJobRunner` does today. Waiting passes wake on the `finished` it sends for each job that ended while it was down. |
| yardd restarts mid-job | Passes die; jobs do not. The worker reconnects with backoff (1 s doubling to 30 s). On `register`, `yardd` runs `reserve_unfinished` for that host against `register.jobs` instead of a local runner. The dispatcher relaunches the host's held tickets; each pass finds its job by key and waits on it. |
| Network down for an hour | Jobs keep running on the lane host. A pass waiting in `wait_for` gets `None` while the worker is gone and keeps renewing its claim. Any other call to a host with no connection fails with the new `PortError::HostDown { host }`, which the conductor turns into the new `Wait::HostDown`; like `RateLimited`, it does not count toward `pass_failed`. The dispatcher launches nothing for a disconnected host. Claims whose pass ended run out after `lease_secs` (7200), so an hour costs nothing. |
| Host gone, with a claimed ticket | A ticket runs only on the host named by its last `claim.done` holder (`run@<host>`), read from the event log by `admit`, so a lapsed claim never moves the lane elsewhere. After `[service] host_alert_secs` (default 3600) with no worker, `yard status` shows the host as down and `yardd` logs an alert (a board post once the board exists). If the host will not return, a role runs `yard host forget <host>`: every ticket pinned to it parks with the new reason `host_lost`, and its later `git` calls (cleanup after a close) run on the box's own clone, where removing a worktree that is not there succeeds. The role closes each ticket and files a fresh one. Work not pushed is lost. Moving a lane between hosts is not built: it is rare, and spec 4.4 says a park reason moves into the conductor only once it recurs. |

## 6. Lane cap and build slots per host

Both caps already exist per host: `[hosts.<name>] lanes` and `builds` in the config, and the `slots` table that flywheel sets. What changes is that the dispatcher reads them for every host instead of only `[service] host`.

- Effective cap for a host = the lower of flywheel's cap (`slots`, else config) and the worker's `capacity`. The host's ceiling lets whoever runs it lower the load without touching `yardd`.
- `Shared.slots` becomes one `BuildSlots` per host; `Gated` takes the pass's host's.
- Each tick, the dispatcher runs held tickets on their own host as today, then places each ready ticket on the connected host that serves its repo (`capacity.repos`) and has the most free lanes, ties in config order. The sweep rule and red-main rule stay as they are.
- `admit` counts lanes per host. `yard run <ticket>` through `yardd` accepts `--host` naming any connected host.
- `yard status` lists each host: connected or down since when, lanes in use of cap, builds in use of cap.

## 7. Linux pieces

Three units, all system units, so they start at boot with nobody logged in. `yardd` runs as `yard`; the worker as `yard-lane` (spec 4.6: lanes run as their own user), in group `yard`.

`deploy/yard-lanes.slice`:

```ini
[Unit]
Description=yard lanes: every job on this host

[Slice]
MemoryHigh=70%
MemoryMax=80%
CPUWeight=50
```

`deploy/yard-worker.service`:

```ini
[Unit]
Description=yard worker
Wants=network-online.target
After=network-online.target yardd.service

[Service]
Type=simple
User=yard-lane
Group=yard
Slice=yard-lanes.slice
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

- Every job is a child of the worker, so it lands in `yard-lanes.slice`: lanes get 80% of memory at most and half the CPU weight of `yardd` and the roles, which stay in `system.slice`. Today checks run inside `yardd`'s unit; slice 1 moves them out.
- `yardd.service` is unchanged. `After=yardd.service` only orders the box's worker; a worker starts fine before `yardd` and retries.
- The percentages are a starting point for flywheel to tune; they are not the owner's call.
- Still UNVERIFIED (spec 4.9): that harness logins for `yard-lane` work from a unit with no login, and whether Fiber refuses a prompt from a process systemd started (fiber#4483). Slice 5 tests both.

macOS: OPEN, owner (installing something that keeps running):
- (a) A LaunchDaemon with `UserName` set to the lane user: starts at boot with no login, but the harnesses' Keychain logins may not be readable outside a login session.
- (b) A LaunchAgent in the lane user's login session: Keychain works; lanes run only while that user is logged in.
- (c) No unit: the owner starts `yard worker` by hand.
- Recommendation: (b). The Mac is a lane host, not the factory, so requirement 2 of spec 4.9 (restart at boot with no login) is met by the box alone. Either unit sets `AbandonProcessGroup` so jobs outlive a worker restart.

## 8. A single-host install keeps working

- A host whose `[hosts.<name>]` table has no `worker_token` key runs as today: `yardd` uses the in-process `LiveGit` and `LiveJobRunner` for it, with `clones`, `worktrees` and `[jobs]` from `yard.toml`.
- No `[service] worker_listen`: no listener; nothing new runs.
- Config, socket, CLI, events and the store schema of today stay valid. New keys are optional. No event changes; the new names are a park reason (`host_lost`) and a wait (`HostDown`), both additions.
- Moving the box itself to a worker is a config change (slice 1), done when the slice is proven, and reversible by removing `worker_token`.

## Tickets

Build order. Each builds on the one before unless it says otherwise.

### W1. A job runs through a worker on the same host

Depends on: nothing.

Done when:
- `yard worker` exists, reads `YARD_WORKER_CONFIG` or `--config <file>`, and takes keys `yardd` (address), `host`, `token_file`, `yard` (binary), `delegate`, `state`, `check_tmp`, `clones`, `worktrees`, all required, unknown keys an error, relative paths read against the file. `yard.example.toml` gains a commented `worker.example.toml` beside it.
- `yard.toml` gains optional `[service] worker_listen` and optional `[hosts.<name>] worker_token` (a token file path).
- `LiveJobRunner::start` is split into `prepare(&JobSpec) -> Order` and `launch(key, &Order)`; `start` calls both. Existing tests pass unchanged.
- Messages `register`, `registered`, `refused`, `launch`, `started`, `find`, `result`, `cancel`, `finished`, `heartbeat`, `heartbeat_ack` exist as serde types in `src/worker/protocol.rs`, with a round-trip test each.
- `RemoteJobRunner` in `src/ports/job_runner/remote.rs` implements `JobRunner` over a connection; `JobResult` and `JobOutput` derive `Serialize` and `Deserialize`.
- `yardd` uses `RemoteJobRunner` for a host with `worker_token` and the in-process runner otherwise. Git stays in-process for this slice, so `worker.toml`'s `clones` and `worktrees` must equal `yard.toml`'s; config load fails otherwise.
- A test starts `yardd`'s listener and a worker on `127.0.0.1`, with a fake `delegate` script, and runs one ticket through build and check to `check.done`. A second test sends a wrong token and gets `refused`.
- Spec 4.1's buffering line and 4.4's "children of `yardd`" line are edited to name the worker.

### W2. Files reach yardd

Depends on: W1.

Done when:
- `fetch` exists. `RemoteJobRunner::result` copies each `finished.files` entry into `yardd`'s `<jobs.state>/<key>/` and returns that path as `log`, keeping the last 64 MiB of a larger file.
- The build brief inlines the diagnose report's text instead of its path, read on the box from the copy.
- A test: a verify after a fix reads the fix report copied from the worker; a park after a failed check names a box path that holds the check's output.

### W3. Git runs in the worker

Depends on: W1.

Done when:
- The `git` message and `RemoteGit` (in `src/ports/git/remote.rs`) cover all ten `Git` methods; `PortError` kinds survive the trip.
- `yardd` uses `RemoteGit` for a worker host. The W1 rule that `clones` and `worktrees` match is removed.
- The W1 end-to-end test runs a ticket from claim through `push.done`, with the worker's roots in a temp dir that `yardd`'s config does not name.

### W4. Caps and placement per host

Depends on: W1.

Done when:
- `capacity` is sent after `registered` and after `SIGHUP`; `worker.toml` gains optional `lanes`, `builds` (default: no ceiling) and the worker lists `repos` from `<clones>/owner/name`.
- `Shared` holds one `BuildSlots` per host; `caps()` takes a host and returns the lower of `slots`/config and `capacity`.
- The dispatcher runs held tickets on their own host and places ready tickets as section 6 says. `admit` pins a ticket to the host of its last `claim.done` holder and counts lanes on that host.
- `yard run <ticket> --host <host>` through `yardd` runs on any connected host.
- `yard status` prints and returns, per host: `connected` or `down_since`, `lanes {in_use, cap}`, `builds {in_use, cap}`.
- Tests with two fake hosts: a ready ticket goes to the host with free lanes; a ticket pinned to a full host waits; a repo no host serves launches nowhere.

### W5. Recovery

Depends on: W3, W4.

Done when:
- The worker reconnects with backoff 1 s doubling to 30 s; both sides drop a connection silent for 45 s.
- `register.jobs` replaces the local runner in `reserve_unfinished` for worker hosts.
- `PortError::HostDown` and `Wait::HostDown` exist; `wait_for` returns `None` while the worker is gone; `HostDown` does not count toward `pass_failed`.
- `[service] host_alert_secs` (default 3600) drives the `down_since` alert.
- `yard host forget <host>` parks every ticket pinned there with `host_lost` and routes their later `git` calls to the box's clone; `ParkReason::HostLost` and contracts.md list it.
- Tests: kill the worker mid-build, restart it, and the pass records the build once; restart `yardd` mid-build and the same; drop the connection for longer than a slice of `wait_for` and the claim is still held; `forget` parks and a close then completes.

### W6. Linux units

Depends on: W1 (runs best after W5).

Done when:
- `deploy/yard-lanes.slice` and `deploy/yard-worker.service` exist as in section 7; `deploy/INSTALL.md` adds the `yard-lane` user, `/etc/yard/worker.toml`, the token file (owner step) and `systemctl enable --now yard-worker`.
- On the box, after a reboot with nobody logged in, `yard status` shows the box's worker connected and a ticket runs to `check.done` with its jobs in `yard-lanes.slice` (`systemctl status yard-lanes.slice` lists them).
- The two UNVERIFIED items in spec 4.9 about boot and fiber#4483 are tested and the spec line updated with the result.

### W7. The Mac as a second lane host

Depends on: W5, W6, and the owner's answers to the two OPEN items.

Done when:
- `[service] worker_listen` is the box's tailnet address; the Mac's worker registers with its own token.
- If the owner picks (b) in section 3: `GitHub::git_token(repo)` mints a 1-hour agents-App token, `git` calls that reach the network carry it, and `yard askpass` hands it to git; the Mac clone holds no credential.
- If the owner picks a launchd unit in section 7: `deploy/yard-worker.plist` with `AbandonProcessGroup` set, and its install steps in `deploy/INSTALL.md`.
- One ticket runs from claim to merge on the Mac while `yardd` runs on the box.

## Owner's steps

Not decisions, but only the owner can do them: make each worker's token file (`openssl rand -hex 32` into a file readable only by `yard` on the box and by the lane user on its host); allow the Mac to reach the box's `worker_listen` port in the tailnet's access rules; log the lane user in to each harness on each lane host.
