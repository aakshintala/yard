## 3. Worktrees, clones, git and GitHub

Each lane host has its own clones and worktrees, at the roots in its `worker.toml` (`clones`, `worktrees`).
The paths in `claim.done` are paths on the lane host.
Nothing on yardd's host reads them.

Before a build starts, the runner fetches each `refs/yard/closed/t-<number>` named in the ticket body into that host's clone, using its lane read credential and clone lock.
A ref absent on the remote is reported in the build's brief and does not stop it; other Git failures remain errors.
A ref deleted between the remote listing and fetch is also reported as gone.
The fetch does not change the worktree or branch.

| Step | Side | Why |
|---|---|---|
| Claim, events, decisions, reviews, findings, slots | yardd | The store has one writer |
| Worktree add, scratch checkout of a commit (a host check, t-917), commit, current head, changed paths, merge main, push, is-ancestor fetch, worktree removal, remote branch delete | worker (`git` call) | They read or write the lane's disk |
| Clearing an idle worktree's build output (`git` call `clear_build`; repos.md section 3) | runner | It owns the worktrees, so it deletes their `target/` directories; yardd decides when (t-435) |
| Every job: diagnose, build, check and its base run, questions, review, behaviour review, fix, verify | worker (`launch`) | A job reads the worktree; reviews and verifies read the diff there |
| Open PR, read PR, review status, merge, rerun CI, resolution note, close issue or PR, main's CI | yardd (`GitHub` port) | The App keys stay on yardd's host (spec 4.6) |

Build, fix (including check and merge repair) and diagnose jobs are told on every harness, including on resume, that their worktree and `$TMPDIR` are theirs to change, restore or delete, including uncommitted edits.
They must keep earlier work the ticket still needs.
They may run local git steps their ticket or brief asks for and fetch the repo's `main`, but never push.
This permission covers nothing outside those directories, including the git directory shared with the clone, credentials and other jobs' directories; it does not authorize `sudo` or downloading and running a program.
Review, verify and question jobs do not get this permission.
This is prompt text, not a change to harness guards or allow lists (t-2298).

When yard opens or locates an existing lane worktree, it checks that Git can read its index and verifies its checksum when present.
If Git reports index corruption or the checksum does not match, yard keeps the old index alongside it under a distinct name and rebuilds the index from HEAD with `git reset` (not `--hard`), without changing working files.
This loses staged-only state.
Yard logs the repair and the saved index path; if preservation or rebuilding fails, it returns an error naming the worktree so the ticket parks.
Other Git errors are not treated as index corruption, and a readable index is left alone.
An unreadable HEAD or object store is not repaired here.

No git command that writes to the remote runs where a lane can write (identities.md section 5).
Every git command in a lane's worktree or its clone runs in the runner with the lane's token only.
A push, a wip or closed snapshot and a remote branch delete run in the worker, from its own bare repository of the repo under `bare` in `worker.toml` (optional; default `bare` in the directory of the lease, which is `<state>/bare` when `lease` is unset).
The worker makes that directory at start, mode 0700, and refuses to start when it has another owner or a wider mode, or when any directory above it is one another user could write (a lane that can write the parent can rename the directory and put its own in its place); a directory others can write is accepted only with the sticky bit, and every directory above must be the worker's or root's.
The lease's directory is one the worker writes, so an existing `worker.toml` that sets `lease` outside a `state` only the runner's user can enter starts unchanged; one that sets neither `lease` nor `bare` there needs `bare` set, and the worker's error says so.
To push, the worker asks the runner for a bundle of the commit (`git` call `bundle`), refuses a bundle that holds anything but `refs/yard/bundle/<ticket>` at the expected commit, fetches it into its bare repository, and pushes by refspec from there with its own token.
No hook, `core.fsmonitor`, credential helper or `insteadOf` a lane plants runs with that token, since none of them is in the bare repository.
The runner refuses the write calls themselves.
For `yard park bundle` (parks.md section 3b) a bundle can pass a line's 16 MiB cap, so yardd asks the runner to keep it (`bundle` with `kept`), whose reply gives its size, not its bytes, and reads it back in parts of at most 4 MiB (`git` call `bundle_part` with an `offset`); the part that reaches its end removes the file (t-880).

The push keeps the fences of section 5.
The worker takes its bare repository's lock first, and only then asks the runner for the bundle, which the runner makes under the ticket's lock with the connection and `closed/` checks; a push that waited behind another ticket's therefore finds, after the wait, its connection gone or its ticket closed, and pushes nothing.
A remote branch delete takes the same lock, so it runs before a push's fetch or after its push, never between.
The branch a push goes to is not read from the worktree's config, which a lane can write: it is the ticket's own `yard/<ticket>`, or the branch yardd imported the ticket on, which the worker records (in `<bare>/.imported/<ticket>`) when it forwards `worktree_on` or `locate` with that branch.
A worktree that tracks any other branch is refused.

The conductor does not change: it still calls `self.git` and `self.jobs`, and still reads only the event log and `GitHub::read_pr`.
The pass lock in `<jobs.state>/passes` stays on yardd's host, since every pass runs there.

Git on the lane host authenticates to GitHub for fetch and push with tokens from `yardd`.
Every git process yard starts has `yard credential` as its only helper for `github.com`.
That helper asks `yardd` for a 1-hour agents-App installation token for the repo (`gh-token`), over the socket or, on a host reached by URL, the network API (identities.md sections 3 and 5, and identities.md (The network API)).
A lane's token gets `contents` read.
The worker's token gets the conductor's set, for the push from its bare repository.
No lane host holds a GitHub credential, and no clone stores one.
This is required before a host runs a repo other than yard's own.
- Superseded: `yardd` sending a token with each `git` call, which the worker handed to git through `GIT_ASKPASS` (`yard askpass`).
  The helper asks for the token when git needs it, so a long call never holds a stale one.
  yard drops `GIT_ASKPASS` from every git process it starts.
  There is no `askpass`.
- Rejected: each host's clone holds its own push credential, as yardd's host's clones do today.
  A lane can read it, and on a host whose jobs run as the worker's user it is the worker's own credential.

## 4. Output and findings

- Findings, verify answers, questions and failed tests travel inside `finished` and `result` as the parsed `JobOutput`.
  The store gets them through the conductor, as today.
- Files: `RemoteJobRunner::result` copies each file listed in `files` with `fetch` into `yardd`'s own `<jobs.state>/<key>/`, then returns a `JobResult` whose `log` is the copy of the file `finished.log` names, `<jobs.state>/<key>/<log>`: a file, as `LiveJobRunner` returns today, never the directory.
  Park reports, `fix.done.report` and the roles therefore see box paths, as today.
  A file over 64 MiB keeps its last 64 MiB, after a line saying so.
  A copy that fails asks the worker with `result` once more: a `finished` queued while `yardd` was down lists the files as the job ended, and one gone since would fail every copy of that list, leaving the job running; when the worker's list only drops files the first listed, the rest are copied and everything else `finished` said (output, tokens, cut) is kept; a file still there with another size was cut short and fails the copy (t-1003).
  `yard job log` (contracts.md) also reads a job file with `fetch`, where that copy is missing or cut: a running job's, or a log longer than the copy keeps.
- Two places read a report by path.
  The verify brief reads the fix report on yardd's host: the copy is there.
  The build brief names the diagnose report's path, which the build job on the lane host would read: change the build brief to inline the report text, as the verify brief already does for the fix report.
- `yardd` never opens a path a worker names.
  `result` refuses a `finished.log` or `files` name outside `FILES`, and `prepare` quotes a failed check's log in a repair brief only when the log resolves, symlinks followed, inside `yardd`'s own `[jobs] state`; any other path is not read (#113).

### Bounded helper output transfer

For an opted-in slot helper, `launch.order.outputs` is `{files, mb, total_mb}`, resolved from validated `[jobs]` config.
The worker creates `<job dir>/out` and sets `YARD_OUTPUT_DIR`; the caller names no path.
The runner collects direct entries only, bytewise, before scratch checkout removal.
It opens the job directory itself as the trusted root, then opens `out` relative to that root and each direct entry relative to the opened `out` directory, without following symlinks; the output directory must be the job's `out`, not a symlink or replacement.
Collection therefore never relies on the worktree or slot checkout as the root.
A missing, replaced, unreadable or non-directory output directory yields an empty manifest; non-UTF-8 names are skipped as `bad name`, vanished or unreadable entries as `unreadable`, non-regular entries as `not a regular file`.
No edge case fails the job.
The runner collects and creates `{kept: [{name, size}], skipped: [{name, reason}]}`; the worker forwards it in `finished` and `result` and serves fetches, but never opens the worktree or job directory.

The runner holds the original output-directory identity only in process memory, never in the job-writable directory; it also retains the launch's resolved limits in memory rather than trusting the job-writable order at collection.
It checks that identity against the path before and after collection.
After a runner restart the identity is unavailable, so an opted-in recovered job gets an empty manifest rather than trusting an identity reconstructed from disk.
Before publishing, the runner removes any non-regular manifest entry, including a planted directory; publication errors do not fail the job (D-1303-2).

Yardd stages kept bytes in `jobs/<key>/outputs/files/<name>` and the manifest in `jobs/<key>/outputs/outputs.json`; the separate `files/` directory lets an output itself be named `outputs.json`.
`output_keep_days` (default 7, positive integer) removes them and the manifest independently of session-log retention, including after restart/reconnect.
At yardd start and then daily, a sweep removes outputs and their manifest for jobs ended more than `output_keep_days` ago.
`fetch` takes exactly one of `file` or `output`: `file` is limited to fixed `FILES`; `output` to the manifest.
Outputs preserve bytes without log truncation.
See harness.md (Bounded helper output files).



## 5. Recovery

The rule that makes this work already exists: a job is recorded under a key before it starts (contracts rule 11), its supervisor outlives whoever started it, and its job dir is the truth.
The worker keeps no state either: on start it reads its job dirs and its `closed/` tombstones.
A lost link fails pending calls but does not undo a git or file mutation already underway; recovery by job key, placement and tombstone is not a transaction around arbitrary tool actions.

Four fences replace what the pass lock gives an in-process runner, since a call can now outlive the pass that sent it, and a `launch` can wait on a ticket's lock behind a slow `git` call.
The worker checks all four under the ticket's lock immediately before it starts a job, never only when the call arrives:

- Per connection: a `launch` or `git` call runs only while the connection that carried it is the worker's live one.
  A drop fails every call in flight with `HostDown` in `yardd`, so the pass that sent it no longer waits on it; a reconnect is a new connection, so nothing accepted before a partition starts after it.
  `register.jobs` lists such calls as `pending` until their threads give up, and `registered.stop` may name them.
- Per order: a `launch` that has not started within its `start_within_secs` replies `failed` and starts nothing, however healthy the connection and the host's lease are.
  An order that waited behind a slow `git` call is therefore dead after a minute, and the pass that sent it starts a new one under its current claim.
  `yardd` waits that long, after stopping a ticket's jobs, before it treats the ticket's host as quiet.
- Per key: `cancel` leaves a `STOPPED` tombstone and runs under the ticket's lock with `launch` (section 2), so a `launch` still in flight when a close stops the ticket's jobs never starts.
- Per host, a lease: on each `heartbeat_ack` the worker writes `<state>/lease`, the time it sent the acknowledged heartbeat plus `lease_secs`.
  The worker refuses a `launch` once that time is past, and each `yard supervise` reads the file before it starts its job and every 10 s after, stopping the job, exit `lost`, once the time is past.
  A worker cut off from `yardd`, or dead while its supervisors live, therefore runs nothing after the lease ends.
  `yardd` counts the same lease from the last ack it sent, which is no earlier than the heartbeat it answers, so `yardd`'s view never ends before the host's.
  `yard host forget` waits 60 s past the lease, longer than the supervisors' 10 s check.
  Config load requires `worker_lease_secs` of at least 120, so a live connection (dropped after 45 s of silence) never outlasts the lease.

A ticket's host is recorded before anything touches its disk: the Claim step appends the new event `placed {host}` under the claim, then calls `git.worktree` on that host.
`LiveGit::worktree` returns a worktree that already exists, so a pass that died between the two finds it again.

Registration cleanup finds forgotten and moved worktrees from indexed placement and host-loss events, without reading every ticket's history.
It skips a ticket while the registering worker lists a pending or running job for it, and tries it again at a later registration or close after the job ends.
A removal error logs the ticket, paths and error, leaves that removal unrecorded for a later retry, and does not disconnect the worker or stop cleanup of other tickets.
Registrations and forgets exclude each other per host: a worker waiting for a worktree removal does not delay another host's registration.
The cleanup still completes, in its existing order, before that worker can receive any other call.

When the worker lists jobs, it checks their supervisors in one process-state look, rather than starting one process per live job.
It still compares each recorded start time, so a reused pid is not mistaken for the supervisor.
A live pid whose start time cannot be read remains running, including when the shared look fails or a lock appears after it began.
An unchanged running log is read from its saved position and costs no log bytes.

When checking whether a supervisor has gone, the runner checks for its `exit` again after seeing it dead: it may have written the result and ended between the first check and the liveness check.
Such a job is collected, not reported lost and run again (t-2787).

| Event | What happens |
|---|---|
| Worker restarts mid-job | Supervisors, a check's included, run in their own sessions and outlive it (`KillMode=process` on Linux, `AbandonProcessGroup` on macOS). The worker reconnects and sends `register` with every job dir. A restarted worker has no threads, so it has no `pending` calls. A job whose supervisor died with no `exit` is stopped and reported `lost`, as `LiveJobRunner` does today. On its first registration after yardd starts, a job reported `lost` is ended in the store immediately, even if no pass is waiting on it (t-1318). Waiting passes wake on the `finished` it sends for each job that ended while it was down. |
| Host reboots mid-job | Its job dirs may be gone with it. On a `register` after the host's first since `yardd` started, `yardd` ends as lost each job its store has unfinished on the host that `register.jobs` does not list: failed, log `lost: the host lost the job: it restarted` (t-857). A job with no handle on a claimed ticket is left, as its pass may be launching it. A lost job counts toward no limit but a host check's (parks.md section 1): it is the host's fault, so the ticket's next pass starts a new job with no park and no fix round (D-857-1). Repeated reboots are the host alert's business. A pass already waiting on the job ends as an uncounted `HostDown` wait, not a failure. If yardd cannot end the lost jobs, the `register` is refused. The first `register` after `yardd` starts goes through `reserve_unfinished` as before. |
| A job whose dir or `exit` file is missing and whose supervisor is not running is lost | A wait on the job, or the read of its result, that fails while its runner's `find` gives no handle (no `lock`: the supervisor's pid is dead or unknown) ends the job in the store as lost, failed with log `lost: its job dir or exit file is missing and no supervisor runs it`, on any host, after any restart or none (D-883-1). It is then stopped under its key, which frees every slot it held: build, test and job. A job `yard job stop` ends as lost, because its host no longer has it or because it was already stopped once, frees them the same way, whether or not a pass waits on it; a stop that fails ends nothing and frees nothing, since the job may still run. Under all of these is a net: at each sweep of the slots (at most every five seconds), yardd frees any build, test or job slot held for a job the store has as ended, on any host, and drops its kept hold. It leaves a job whose ticket has a start or a stop under way for a later sweep, and the hold of a `yard slot run`, which ends by its own rules (`repos.md`, "The command") (t-1969). As for a host's reboot, it counts toward no limit but a host check's: the pass ends as an uncounted `HostDown` wait and the next pass starts the step again with a new job. While the supervisor runs, a missing `exit` means the job has not finished, and the pass waits on it. A failure while `find` still gives a handle is an error as before. `yardd` makes its own copy of the job's dir before it writes the `exit` it was sent, so a job that left no files is read, not failed. |
| A job its worker ended with no files | A job ends with none of its files (`text`, `stdout`, `stderr`) when a cancel from `yardd` took its lock before a supervisor started: the cancel's tombstone writes `exit` as `stopped` and nothing else. The worker never ends a job `stopped` on its own, across a restart or not: only `yardd`'s `cancel` (`JobRunner::stop`) does, and a restart of either side stops no job. `yardd` collects such a job, whatever its `exit` (`stopped`, `lost` or another), as it does a `lost` one: it makes its own job dir, writes the `exit` it was sent, and the job ends with it, so the ticket's pass goes on (t-920). Before t-920 any end but `lost` was an error on every pass and every stop, which left the job `running`: so it was on 12-16, after a deploy restarted two workers, for eight jobs. UNVERIFIED: that those eight were cancels before their supervisors started, and which of `yardd`'s stops (a pass discarding a job left behind, or a stopped ticket's `stop_jobs`) sent them; the code allows no other source of a `stopped` exit with no files, but no log of the incident names the stops. That reading is a candidate, not the finding: the cause of the 12-16 stops was not found, and the diagnosis is t-980's, whose restart harness runs worker-host jobs across a restart and can reproduce it. |
| yardd restarts mid-job | Passes die; jobs do not, checks included, on a host in process too (t-2330). The worker reconnects with backoff (1 s doubling to 30 s). On `register`, `yardd` runs `reserve_unfinished` for that host against `register.jobs` instead of a local runner. Recovery and later registrations identify a job by its execution host, not the host of its ticket's run (t-2234). A running host check is kept when its execution host reconnects and the ticket is still open and placed where its run began. The dispatcher relaunches the host's held tickets; each pass finds its job by key and waits on it. |
| Network down for an hour | Jobs keep running on the lane host until the lease ends (`[service] worker_lease_secs`, default 7200). A pass waiting in `wait_for` gets `None` while the worker is gone and keeps renewing its claim. Any other call to a host with no connection fails with the new `PortError::HostDown { host }`, which the conductor turns into the new `Wait::HostDown`; like `RateLimited`, it does not count toward `pass_failed`. The dispatcher launches nothing for a disconnected host, and a close of a ticket there waits: its `cancel` gets `HostDown`. A `launch` that was waiting on a ticket's lock when the connection dropped never starts; if the network returns before the lease ends, `registered.stop` names it when its ticket closed meanwhile. Claims whose pass ended run out after `lease_secs` (7200), so an hour costs nothing. |
| `yard job stop` on a job its host does not run | A host whose worker has no such job (asked before the stop, whose tombstone keeps it from starting later) has it stopped and ended in the store as lost, and the stop says so (t-857). A stop again of a job an earlier stop recorded, which the store never ended because its dir or `exit` was gone, ends it lost with no second `job.stopped`; one of a job already ended succeeds with a note (t-888). A host with no connection is judged by its lease (D-857-1): past the lease the job ends in the store at once as lost, and the stop says "the host is unreachable and its lease ended at <time>, so the job has stopped"; within it the stop is refused with the host down, naming when the lease ends, after which a stop ends it. A host whose jobs can outlive the lease, one whose worker's last `capacity` did not say `split` (its jobs run as the worker's own user, so a job can write the lease) or that has sent none since `yardd` started, is refused until it registers, which ends a job it lost (D-1254-1). The check fails safe: a worker from before the field counts as one user. |
| Host gone, with a claimed ticket | A ticket runs only on the host in its `placed` event (or its newest `placement.moved`, which a role's mark writes, or `yardd` after a long wait for a lane: parks.md section 3), read from the event log by `admit`, so a lapsed claim, or a crash before `claim.done`, never moves the lane elsewhere. After `[service] host_alert_secs` (default 3600) with no worker, `yard status` shows the host as down and `yardd` logs an alert (a board post once the board exists). If the host will not return, a role runs `yard host forget <host>`. It refuses until the host's lease has ended (`worker_lease_secs` plus 60 s since the last ack), so every job there has stopped even if the host was only cut off. A worker's registration and `forget` exclude each other: a `forget` that starts while a worker registers waits for it, then refuses because the worker is connected; one that runs first finishes before the worker's stop list and forgotten-worktree scan are read. Then every ticket placed on it parks with the new reason `host_lost`, and its later `git` calls (cleanup after a close) run on yardd's host's own clone, where removing a worktree that is not there succeeds. The role closes each ticket and files a fresh one. Work not pushed is lost. If a forgotten host connects again, `registered.stop` names its leftover jobs, and `yardd` sends `remove_worktree` there for each ticket `forget` parked before it sends anything else, except while a listed job is pending or running for that ticket. A failed removal is logged with the ticket and paths, leaves the worker connected, and is tried again later. A role moves a ticket between hosts with `yard ticket mark <ticket> host:<name>` (parks.md section 3, "Moving a placed ticket"). The one move `yardd` makes is of a ticket that has waited `service.lane_wait_move_secs` for a lane on a host that is up (parks.md section 3, "Moved after a lane wait"), never because its host is down. A rented host that yard put to sleep is not a host that is gone (not built): machines.md section 3. |

After a `yardd` restart, with no schema change:

- A host with no connected worker counts as down from the time `yardd` started when a ticket is placed on it or waits on it (a host check's ticket is placed elsewhere), or its worker was refused, which counts as down with no ticket at all: `yard status` shows that time as `down_since`, and the `host_alert_secs` alert counts from it, one per host (D-1471-1).
  A host whose worker has never connected or been refused, with no such ticket, still shows `down_since: null`.
- `yard host forget` is refused until `worker_lease_secs` plus 60 s after `yardd` started, and the refusal says when it will be allowed.
  The early part of a down time from before the restart is lost; that is accepted.

The worker also writes `<state>/lease` on `registered`, from the time it sent `register`.
`yardd` gives each order `start_within_secs` of 60.
The alert is a board post to the role `[alerts] host` names (console-api.md (Alerts a role acts on) says when the owner gets it) and a log line, once each time a host goes down; `yard status` marks such a host `alert: true`.
It is the one alert for a dead host: the `host:<name>` wait condition raises none.
Its role's close of it is refused while the host is down, and `yardd` closes it, and the owner's card made from it, when the worker registers.
A ticket `forget` parked is placed nowhere: its passes, close included, run in `yardd` with yardd's host's own clone and job runner.
Admission treats it as local too: it does not wait for any worker, the service host's included, so its close completes while that worker is down.
