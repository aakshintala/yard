## The problem

`yardd` runs every conductor pass on `[service] host`.
A pass calls four ports.
Two of them touch the lane's disk: `Git` (worktree, commit, push, merge main) and `JobRunner` (each job runs `yard supervise` in the worktree).
Today both are in-process adapters, so a lane can only run on yardd's host.
`yard run --host` with `--direct` can run a pass elsewhere, but that needs the database file, which breaks the single-writer rule.

## The shape

The conductor stays in `yardd`.
Only the two disk ports move.

- `yardd` keeps the store, the dispatcher, every conductor pass, the `GitHub` port and the `Clock`.
  The conductor still reads the event log and the PR on every pass and keeps nothing.
- A worker, `yard worker`, runs on each lane host.
  It connects out to `yardd` and serves the `Git` and `JobRunner` calls for lanes on its host, using the live adapters that exist today (`LiveGit`, `LiveJobRunner`, `yard supervise`).
- In `yardd`, two new adapters, `RemoteGit` and `RemoteJobRunner`, implement the existing traits by sending each call over the worker's connection.
  `Gated` (build slots, spend brake) and `HoldMerges` wrap them unchanged.

Rejected: running the conductor on the lane host.
It would need a remote store client, claim-checked writes over the network and buffered events, which is the hardest part of spec 4.1 for no gain.
This design drops the spec 4.1 line "A conductor on the Mac buffers its events locally": no lane host writes events.
Edit that line in slice 1.

Rejected: keeping worktrees on yardd's host and syncing the lane host through GitHub.
Every build would need a push and a fetch, and unpushed work would live in two places.

## Git durability and bare-store repair

Yard's Git writes set `core.fsync=committed` and `core.fsyncMethod=batch` on the command, independently of host and repository settings.
After a fetch in the worker's credential-holding bare store, even one Git says succeeded, the worker checks for empty loose objects, refs and HEAD under that store's lock.
It moves empty files aside with their original paths recorded, restores an empty HEAD to the configured main branch, and retries the fetch once with a fresh pack so negotiation cannot omit damaged ancestors.
Repair directories do not overwrite earlier repairs, even after a worker restart.
It never moves non-empty files.
A failed retry reports the affected paths and parks as before.
Lane worktree clones are never repaired this way: they may hold the only copy of work.

## Role machines — decided, not built (t-2809)

[Role machines](../role-machines.md) extends the worker with a separate role-call namespace and CLI relay over its existing authenticated outbound link.
It does not send roles through the lane runner, apply ticket-stop rules to role keys, or let the worker choose a role account.
On the destination machine the existing role-account runner owns start, stop, find, result, resume, messages and logs; the worker routes only to provisioned, peer-checked sockets.
Local account runners keep their direct yardd connection.
The section 7 statement that yardd connects with no worker between describes that built local path.

The extension carries immutable host/account/generation routes, separate reconnect inventory and route-bound activation grants; uid-bound tokens remain local-only.
Role CLI writes fail closed during disconnect, and queued messages wait for their chosen machine.
No automatic migration or duplicate launch is allowed.
An activation consumes role limits but no lane slot; builds consume the execution machine's shared build slots.
The linked design owns the preflight, account isolation, offline/move behavior, visible states and ordered build tickets.
No transport message in section 2 supports this extension yet.

## 1. Transport

One long-lived TCP connection per worker, opened by the worker to `yardd`'s address on the tailnet.
Frames are JSON lines, the same framing as the CLI socket.
Calls from `yardd` carry an `id`; the worker answers each on its own thread, so a slow `git fetch` does not block a `find`.
Calls about one ticket (`launch`, `cancel`, `git`) take that ticket's lock in the worker first, so two of them never interleave, whatever order their threads run in and whichever connection carried them.
A `launch` or `git` call belongs to the connection that carried it: once that connection drops, the call does nothing when its turn at the lock comes, and its pass has already had `HostDown` (section 5).

| Option | Verdict |
|---|---|
| TCP over the tailnet, JSON lines | Chosen. `std::net`, threads, no new dependency, no async runtime (rule 10). Both sides see a drop at once. |
| TCP with TLS on top | Rejected for now. The tailnet already encrypts and authenticates hosts (WireGuard); TLS adds `rustls`, certificates and their renewal for no new protection. Add it if the listener ever leaves the tailnet. |
| HTTP long-poll | Rejected. Needs an HTTP server and client without an async runtime, a second channel for results, and one request per git call. Its one gain, crossing proxies, does not apply on a tailnet. |
| SSH-forwarded Unix socket | Rejected. The lane host would hold an SSH key for yardd's host, which spec 4.9 forbids, and the tunnel is one more process to keep alive. |

`yardd` listens only on the address in `[service] worker_listen`, which is yardd's host's tailnet address.
Each worker proves its host with a token: `register` carries it, `yardd` resolves it in the tokens table as `worker:<host>` (identities.md (A worker's token on its link)), and a wrong token gets `refused` and a closed connection.
Only while the store holds no row for `worker:<host>`, live or not, does `yardd` compare it in constant time with the file named by `[hosts.<name>] worker_token`, which need not exist; a link held on the file closes at the first heartbeat after a row appears.
A link held on an issued token is served only while that token is live: `yardd` takes no line and writes no order once it is revoked or expired, and a revoke closes the link at once.
The worker rotates its token with under 7 days left, through `<token_file>.next`, and registers with the new one.

Until its token is proven the peer is anyone who can reach the address, so `yardd` limits what it accepts from it (#116):

- The first line must arrive within 5 s of connecting, unless it reaches 64 KiB and its register head proves the token; then its remainder gets a fresh 5 s after the check.
  A timeout closes the connection unanswered.
  `yardd` reads at most 64 KiB of it before the token is proven.
  A `register` lists the job dirs the worker holds (every pending, running or lost one, and ended ones newest key first until the entries reach 8 MiB, so the line always fits the 16 MiB limit) and puts `jobs` last, so a longer line still carries its token in those 64 KiB: once they prove it, `yardd` reads the rest, at most 16 MiB in all (t-538).
  A first line that is too long without a proven head is answered `refused` and the reason, with the line's size and the limit, goes to `yardd`'s log; the worker logs that the reason is there.
  A first line that is not JSON is answered `refused` with the reason (`malformed register: <the parse error>`), which the worker logs: the socket is open, and nothing in such a line can be a token.
  At most 16 connections that have not registered are open at once; one over the cap is closed unanswered.
  A first line that does not come in time, a peer that closes before sending one, and a connection over the cap get no answer, only `yardd`'s log line: dropped connections and their counts are logged under the bounded-window rule in contracts.md (Dropped connections).
- A refusal before the token is proven (not `register`, unknown host, no or unusable token file, wrong token) says only `refused`; the detail goes to `yardd`'s log.
  A refusal after it (version, roots, a host already connected) names the reason, for a register over 64 KiB as for a short one.
- A token file whose trimmed content is shorter than 32 bytes accepts no token, and `yardd` refuses to start with one.
- After `registered`, each line is at most 16 MiB (a `fetch` reply, or a `bundle_part` one, carries 4 MiB as base64), and a worker silent for 45 s is dropped.

## 2. Messages

One JSON object per line, with a `type`.
Calls from `yardd` have an `id`; the worker answers each with `reply {id, ok}` or `error {id, error: {kind, message}}`, where `kind` is `failed`, `head_moved`, `rate_limited` (with `wait_secs`), `not_mergeable`, `claim_lost`, `branch_missing`, `merge_blocked`, `workflow_refused`, `unknown` or `no_tools`, matching `PortError`.

| Message | From | Fields | When and why |
|---|---|---|---|
| `register` | worker | `host`, `token` (resolved as `worker:<host>`, or `worker:review`, in the tokens table; the file `worker_token` names only while no `worker:<host>` row exists), `version`, `build` (the worker's short commit, `unknown` if absent), `scope` (`{review: true}` for the review worker, `{review: false}` for a lane worker), `update` (the last result of the host's update helper, or `unanswered` when it gave none to yardd's order; absent with no result, and from the review worker; section 9a), `clones`, `worktrees`, `jobs`: `[{key, state}]`, `state` one of `pending`, `running`, `ended`, `lost` | First line on every connection. `jobs` lists every job dir under the worker's state root, so `yardd` can rebuild slots and wake waiting passes after either side restarts |
| `registered` | yardd | `lease_secs`, `stop`: `[key]`, `token_expires_at` (Unix ms; only for a link on an issued token) | The worker is accepted. `stop` lists each `running` or `pending` job in `register.jobs` whose ticket is closed, being closed, or not placed on this host; the worker stops them, and leaves a `STOPPED` tombstone for each `pending` one, before it reads another line. A key ending `-base` is a check's base run: the worker stops it by stopping its check, which owns it, even when the check itself has ended. A stop that fails ends the connection, so the worker serves no call until a later `register` has the stop done; the same job is named again then. `lease_secs` is `[service] worker_lease_secs`; see section 5 |
| `refused` | yardd | `reason`, `update` (the order for the host's update helper, as in `update` below; only for a lane host's worker refused for its `version`, section 9a) | Bad token, unknown host, a host already connected, or a `version` other than `yardd`'s. `yardd` logs it and closes. Before the token is proven the reason is only `refused` (section 1) |
| `capacity` | worker | `lanes`, `builds`, `repos` (`owner/name` with a clone present), `only_marked` (the host takes only tickets marked for it; identities.md section 3), `split` (the runner's peer is another user than the worker, so a job cannot write the lease; absent is false, D-1254-1), `os` (the host's kind from the worker's build target: `mac` for macOS, else the target's name, such as `linux`; a worker that sends none is of no kind) | After `registered`, again after the worker rereads its config (`SIGHUP`), and after a `clone_repo` or `remove_clone` that succeeded. The host's own ceiling; see section 6 |
| `clone_repo` | yardd | `id`, `repo` (`owner/name`) | Clone `repo` under the runner's `clones` root, at `<clones>/<owner>/<name>` (repo-add.md section 8; t-3131). `yardd` sends no token: the worker gets one that only reads `repo` (`yard gh-token --read-only`, as for `tools_tree`, section 9), adds it as `github_token` and forwards the call to its runner, whose git has it in its environment alone, for that call. The clone is made under a temporary name beside its place (`<name>~making`, never listed by `repos`) and renamed when whole; one that failed is removed, and one a killed process left is removed by the next call. A clone already there with that origin is done; anything else there is refused and left alone. On success the worker sends `capacity` again, then `reply` with `ok` null. A host that is not connected, as one refused for its version is (section 1), is sent nothing: `yardd`'s caller gets an answer naming the host and any refusal reason. Nothing sends this on its own |
| `remove_clone` | yardd | `id`, `repo` | Remove that clone; none there is done. Refused while the repo has a worktree on the host, and for a directory that is no clone. Then `capacity` and `reply`, or the plain answer, as for `clone_repo`. Nothing sends this on its own |
| `launch` | yardd | `id`, `key`, `order` (below; an opted-in slot helper adds `outputs: {files, mb, total_mb}`) | `RemoteJobRunner::start`. The worker creates `<job dir>/out` and sets `YARD_OUTPUT_DIR` for an opted-in helper. Under the ticket's lock, at the moment of start, the worker checks the fences of section 5 (connection live, order within `start_within_secs`, lease not past, no `closed/<ticket>`, no `STOPPED` for the key) and replies `failed` if one has moved. Otherwise it writes the job dir and starts `yard supervise`, as `LiveJobRunner::start` does today |
| `started` | worker | `id`, `key`, `handle`; from a `review` registration also `nonce` and `head` | The reply to `launch`: the job dir is locked and running. For the review worker it is the receipt (identities.md (Review trust comes from the worker's receipt)), as are its `find` answer with a handle and its `result` answer, which carry `nonce` and `head` too. An order to the review worker carries `nonce` |
| `finished` | worker | `key`, `state` (`succeeded`, `failed`), `exit` (the supervisor's `exit` file: `0`, `exit <n>`, `signal`, `timeout`, `cleanup`, `stopped` or `lost`), `tokens`, `output` (the parsed `JobOutput`), `log` (the name of the file `LiveJobRunner::result` returns: `stdout` for a check, or `rerun/stdout`, the log of the check's rerun, when its failed tests are the rerun's (contracts.md, t-1386), `text` for a model job, `stderr` for a failed launch), `files` (`[{name, bytes}]` in the job dir: `text`, `stdout`, `stderr`, `base/stdout`, and `rerun/stdout` when it is `log`), `manifest` (optional `{kept: [{name, size}], skipped: [{name, reason}]}`) | Sent once when the worker sees a job end. It wakes the dispatcher, so the ticket's next step starts without waiting out the tick (pipeline.md section 7). Not acknowledged: after a reconnect `register.jobs` says what ended, and `yardd` asks with `result` |
| `find` | yardd | `id`, `key` | `JobRunner::find`. Reply: `handle` or `null`; from a `review` registration, `{handle, nonce, head}` or `null` |
| `result` | yardd | `id`, `key` | `JobRunner::result`. Reply: same fields as `finished`, including `manifest` |
| `tokens` | yardd | `id`, `key` | `JobRunner::reported_tokens`. Reply: the total the job has reported so far (a running job's `tokensSoFar`, an ended job's input plus output), or `null` when it has reported none. An activation's daily cap counts it (roles.md section 3) |
| `hub_answers` | yardd | `id`, `key`, `within_ms` | `JobRunner::hub_answers`, asked before a job that lost Fiber's hub is retried (parks.md section 1). Reply: `true` when the hub that job's order connects to takes a connection and says `hub_hello` within `within_ms`, else `false` |
| `stop_session` | yardd | `id`, `key`, `session`, `within_ms` | `JobRunner::stop_session`, asked once the hub answers and before a job that lost it is retried (parks.md section 1). Reply: `stopped`, true when the session is known to run no more, and `input_tokens`, `output_tokens`, `cache_read_tokens` and `cache_write_tokens` as far as its log gave them. |
| `send` | yardd | `id`, `key`, `text` | `JobRunner::send` (harness.md section 2). The worker writes `send <text as a JSON string>` itself, not through the runner, to the job's socket in the send directory, which is `runner` with its extension `send` (`/run/yard-runner/runner.send`, mode 0750, the runner's user and the worker's group): the supervisor listens there as well as on `ctl`, because `state` is a directory only the runner's user enters when the worker is another user. Messages for one job are written in the order they arrived, and each is answered `sent`, `held` or `ended`. A job with no socket there (ended, or not on a `builtin` harness) is `ended`. A host with `[hosts.<name>] send_mid_run` false is answered `ended` by `yardd`, which sends nothing. Not counted as a call in flight: a restart does not wait on one |
| `fetch` | yardd | `id`, `key`, exactly one of `file` or `output`, `offset`, `max` | Copy a job file to `yardd`. Reply: `data` (base64), `eof`. `file` addresses a fixed `FILES` entry; `output` addresses only a manifest-listed output; neither may accompany the other. Output names such as `text`, `stdout`, `stderr`, `exit` or `lock` are in a separate namespace |
| `cancel` | yardd | `id`, `key`, `kind` | `JobRunner::stop`. Under the ticket's lock: stops a running job; for a key with no job dir, creates the dir and takes its lock with `STOPPED`, a tombstone, so a `launch` for that key handled later starts nothing and reports the job `stopped`. A check also tombstones its base key. Replies once the job no longer runs and the tombstone is on disk |
| `session` | yardd, to a role's own runner only | `id`, `key`, `ended` | What `yardd` needs to know of a role's job whose folder it cannot open. Reply: `can_resume`, `harness`, `finished_at`, `compactions` and `supervisor_gone` |
| `test` | yardd | `id`, `key`, `op` (`awaits`, `slot_of`, `start`, `needs_token` or `give_token`), and `args`: for `start` `slot` and `threads`, for `give_token` `token` | The test-slot hand-off of a split check (ci-throughput.md section 5; D-874-1): `JobRunner::awaits_test`, `test_slot_of` and `start_test`; and a new lane token for a check whose runner restarted (section 6a; t-2330): `needs_token` and `give_token`. Reply: a boolean, the test slot number or `null`, `null`, a boolean, and `null`. A worker that predates the last two refuses them, and the check then ends `token_lost`. `start`, under the ticket's lock, starts the check's `check_test` job (key `<key>-test`) in that slot; the worker then watches the check again, so its `ended` comes with the tests' end, and yardd clears the build's cached `finished` for the key. A worker that restarts finds the unfinished test job and watches it as it does a check |
| `git` | yardd | `id`, `op`, `repo`, `ticket`, `worktree`, `args`, `reopens` | One `Git` port call: `op` is the name of a method of the `Git` port, such as `worktree`, `commit`, `push` or `remove_worktree`. The port's trait is the list; this document does not repeat it. `reopens` is the number of `ticket.reopened` events at send, omitted when zero. Reply: the method's return value. `remove_worktree` writes `<state>/closed/<ticket>` before it removes anything; after that, every `git` call for the ticket but scratch checkout and the cleanup calls (`remove_worktree`, `remove_scratch_checkout`, `clear_build`, `unused_save`, `delete_branch`, `save_closed`, `closed_workflows`, `delete_closed`, `bundle` for closed or commit output, and `bundle_part`) fails, so a late `push` or `worktree` from a dead pass cannot bring the branch or worktree back. A worktree-making call clears a removal tombstone; a close tombstone records the count at `delete_branch` and is cleared only by a worktree-making call carrying a strictly greater count, after a later reopen. Thus the claim of a ticket reopened after its merge can make a new branch and worktree on the same worker; a stale call from before that reopening cannot clear the close. Legacy or unrecognized close contents count as zero |
| `heartbeat` | worker | `seq`, `running` (jobs running), `gauges`: the host's guarded disks (`disks[]`: `path`, `free_gb`, `min_free_gb`, `lanes`, `unreadable`, the lanes disk first; a disk that could not be read is kept, `unreadable`, and counts as past its floor), its memory (`memory`: `total_mb`, `avail_mb`), `mem_pressure` (Linux), `cpu_pressure` (Linux; repos.md, Amendment 2026-12-12), and its floors `min_avail_mem_pct`, `max_mem_pressure` and `max_cpu_pressure` (repos.md section 5); `guards`: the keys of the slot guards the runner finds running, as in `register`, absent when it could not tell; yardd drops the dead holds they show, and asks the runner by `cache` call `guards` about a claimed hold the listing's time cannot settle (repos.md, The command) | The first as the connection opens, then every 15 s. A heartbeat sent after the worker's finished for a job never counts that job in running. |
| `heartbeat_ack` | yardd | `seq`, `token_expires_at` (as in `registered`) | Reply to each heartbeat, renewing the host's lease (section 5). A worker that reads no line from `yardd` for 45 s drops the connection and reconnects (a `yardd` that sends calls and no acks is not dropped, and the lease then runs out instead); `yardd` drops a worker it has not heard from in 45 s |
| `log.append` | worker | `job` (the key), `from`, `events` (lines of the job's `events.jsonl`, secrets already removed) | The session log (harness.md section 3). Sent while a model job runs and once more at its end, one batch per job at a time, about 1 MiB at most. The runner keeps a byte position and unfinished line between looks, so an unchanged running log costs no log bytes read; a shorter or replaced file is read from its start. After a worker restart, it finds the line yardd asks for again. `yardd` stores a batch only when `from` is the number it expects next, and normally only for a job recorded on the worker's host (the review worker: a review, behaviour or verify side job). A recognized helper job is accepted before either restriction; an activation without a recorded host is accepted from the service host. An empty batch asks for the number alone, as the worker does for each job on a new connection |
| `job_git` | yardd | `id`, `job`, `base_branch`, `op`, `args`, `token` | Edit-job Git, keyed by a positive job id, never a ticket (`harness.md`, Edit mode; t-1236). `worktree {repo, base}` and `remove {repo}` run on the credential-free runner. `gate {repo, command, timeout_secs}` runs the gate in the job worktree on that runner with the edit gate environment and output limits, using `worker.toml`'s `path` for `PATH`. `push {repo, base, message}` asks that runner to commit and bundle only `refs/heads/job/<id>`; under the bare repository lock the worker checks connection liveness, the bundle's single ref and commit, and creates only that job branch, refusing any existing remote branch. Nothing changed returns a `JobPush` with no head or branch. No worker credential reaches the runner; a supplied token is refused. Unknown variants fail without falling back to ticket Git. |
| `log.next` | yardd | `job`, `next`, `closed`, `refused` (both absent when false) | Reply to `log.append`: the number the job's next event must have. `closed` says the job's ticket is closed, merged or not; a parked ticket is open. A job on another host is answered `refused`; the worker has its runner persist that refusal in the job directory, never sends it again even after restart, and never removes its directory because of the refusal. A store error is unanswered and retried. A check's host is `jobs.slot_host`, then `jobs.host`, then the run host. The worker sends an empty `log.append` for an ended check too, and again about once a minute for an ended job whose log is whole, so it learns when the ticket closes; then it has the job's directories removed (`remove`, below; harness.md section 3, t-620) |
| `update` | yardd | `id`, `order`: `{id, action, commit, token, review_left_out?}`, `action` one of `fetch`, `install` or `previous` | Have the host's update helper do this (section 9a). Reply: the helper's last result. An `install` or a `previous` restarts the worker, so the call ends with the connection, and asked again with the same order it gives the result. The review worker refuses it |
| `restart` | yardd | none | The console's restart-workers button. The worker reads no further line, lets every call in flight finish writing its record and answer, closes the connection, and re-execs its own binary with its own argv; the message carries nothing it executes. Not answered: the new process registers. Jobs outlive the restart (section 5) |

The `order` in `launch` is everything policy decides, resolved by `yardd`, so the worker needs no models, briefs or repo table:

- all kinds: `kind`, `ticket`, `repo`, `worktree`, `findings` (ids sent), `start_within_secs` (how long the order stays valid, counted by the worker from the moment the line arrived; `yardd` sends 60);
- model jobs: `prompt` (the filled brief text), `model`, `effort`, `job_timeout_ms` (from `[jobs] job_timeout_secs`; absent in older orders, which then run with no limit).
  A job's waits for build slots are not its time (D-2137-1): the limit grows by the time its `yard slot run`s spent before their commands started, the guard's claim included and overlapping waits counted once, by at most the limit again, so no job runs past twice it.
  `slot run` records each wait under `slot-waits/` in the job's directory, and the supervisor and the runner both read them.
  A job stopped by this timeout says how long it waited, and, at twice the limit, that the extra time reached its limit.
  An activation's limit counts all its time;
- opted-in slot helper: `outputs: {files, mb, total_mb}` (resolved output limits); no `outputs` when not opted in;
- checks: `check`, `check_tests`, `base_branch`, `check_timeout_secs`, `check_env` (names), and `split` (`build`, `test`: the repo's `check_build` and `check_test`, unfilled) for a repo that splits its check (repos.md section 3), absent otherwise.
- review, behaviour review and verify jobs sent to the review worker: `review` (`repo`, `commit`: the head `yardd` reviews, `base_branch`), and no lane token and no worktree.

The review worker (identities.md section 3) speaks the same protocol.
It registers with `scope.review` and the `worker:review` token, as host `worker:review`, which `yardd` accepts only once `yard review trust-on` has run.
It takes only `launch` orders carrying `review`, and a lane-host worker takes none.
On each, the worker first has its runner hold the order and answers `started` with the order's `nonce` and `head`, which `yardd` checks against the job row and records as the job's receipt (identities.md (Review trust comes from the worker's receipt)); then it asks `yardd` for a `gh-token` for `review.repo` with its own token, naming the job (`--job <key>`), and `yardd` grants `contents` read only for the repo of a job with a receipt that has not ended, so the receipt is what the request is checked against.
With the token, the worker sends the order again and the runner fetches and starts the job; if it cannot, it stops the job.
It asks on `yardd`'s socket (`socket` in its config) only: `yardd` refuses its token over the network, so `url` stays unset.
The worker hands the token to its runner inside the order, which the runner keeps out of `order.json` and puts in git's environment only (`http.<remote>/.extraheader`) while it fetches `commit` into `<worktrees>/<owner>/<name>/<ticket>`, each directory 0700, and checks it out detached.
The job then runs there with no yard token.
Its `finished` carries only the job's output: `yardd` writes the `review.done` or `verify.done` with the ticket and head of the job it sent, as actor `worker:review`.
`yardd` checks the token again at every message the connection sends: once the token is revoked or expired, it refuses the next message, drops that message and closes the connection, so a revoked worker's result counts for nothing.
The runner's own `git` commands read no global or system git config, so a job that writes the runner user's `~/.gitconfig` changes no later checkout.
The review worker has no lane cap, build slots, gauges or `git` calls.
While it is down or has never connected, review and verify jobs wait as on a down host and the down alert fires; a failed job takes the normal retry, then a `job_failed` park.

This splits `LiveJobRunner::start` in two: `prepare(spec) -> Order` (model pick, cross-family refusal, brief fill; stays in `yardd`) and `launch(key, order)` (job dir, supervisor; runs in the worker).
`wait_for`, `result` and output parsing run in the worker as today.

Each registered link keeps its store handles only until the connection closes.
Capacity updates and file-token heartbeat checks reuse the link's store; an issued-token link still checks its token on every line and order, using a store held for that check.
This avoids repeated opens without delaying messages or changing when a token takes effect.

Every message gets a version: `register.version` must equal `yardd`'s `YARD_VERSION`: `<CARGO_PKG_VERSION>+<12 hex>`, the commit it was built from (`build.rs`; a hash of the source, harness crate included, when built outside a git checkout).
A skewed worker is refused, which is stricter than spec 4.1's alert and simpler: one parse rule at a time.
The version check is the only gate: workers and `yardd` deploy at the same commit, so a worker from any other commit is refused whatever its messages are.
There is no protocol number (t-960): the one there was, and the test that guarded it by fingerprinting every type a message carries, refused nothing the version did not, and the types it walked changed with tickets that never touched a message, so their merges conflicted on its history.
A `register` that still carries a `protocol` field (a worker from before t-960) has it ignored; that worker is refused by its version.
After the token is proven, a worker at another version is refused with "worker build <b> (<version>) is not yardd's <b2> (<VERSION>): upgrade the worker", where `<b>` is `register.build` (`unknown` when absent), `<version>` its `register.version`, and `<b2>` and `<VERSION>` are `yardd`'s; the host shows as not connected with that reason: the host-down card carries it as its last evidence line ("Refused: ...")
and ends its meaning with it (a refusal that comes after the card opened, or a card that outlived a restart, adds one line saying so to the card's thread), and System's Workers card shows it under the host as "worker refused" in the warning colour.
`yard status` and System's `hosts[].worker` show each worker's `build` and the refusal, the review worker's too when it was refused and so is not connected.
`yardd` logs why it closed each worker connection: the refusal, a line it could not parse (naming its message type), silence past the heartbeat timeout, a revoked or expired token, or the worker closing it.
