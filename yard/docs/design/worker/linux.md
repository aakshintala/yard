## 7. Linux pieces

Four units, all system units, so they start at boot with nobody logged in.
`yardd` runs as `yard`.
The worker is two processes, as identities.md section 3 requires:

| Unit | User | Holds | Does |
|---|---|---|---|
| `yard-worker.service` | `yard-worker` | The worker token | Talks to `yardd`, drives the conductors, and asks the runner to start each job, check and git command. Never opens a worktree file |
| `yard-runner.service` | `yard-lane` | No token | Listens on `/run/yard-runner/runner.sock` (0660, owner `yard-lane`, group `yard-worker`); starts what the worker asks for in a worktree, with that lane's token in the job's environment, and answers with results |

The runner speaks the same messages the worker takes from `yardd` (`launch`, `find`, `cancel`, `git`, `fetch`, `result`, `clone_repo`, `remove_clone`; section 2), so the worker forwards them and adds nothing.
The following also go to the runner alone:

| Message | From | Fields | When and why |
|---|---|---|---|
| `jobs` | worker | `id` | Reply: `[{key, state}]`, every job dir under the state root, as `register.jobs` takes it. The worker sends it before each `register`, since it opens no job dir itself |
| `repos` | worker | `id` | Reply: `["owner/name", ...]`, each clone under the runner's `clones` root, as `capacity.repos` takes it. The clones are `yard-lane`'s and mode 0700, so the worker cannot scan them; it asks before each `capacity` |
| `remove` | worker | `id`, `key` | Remove the job dir under `key`, with a check's base run and rerun, once `log.next` said its ticket is closed and `yardd` holds its log whole (t-620). Under the ticket's lock; refused, removing nothing, while any of them has not ended or the runner still waits on it. The worker asks again on its next read |
| `build` | `yard doctor` | `id` | Reply: the runner's running build, its 12-character commit or `unknown`. Doctor compares it with the running yardd's build query, not the installed files (identities.md section 3) |
| `cargo` | `yard doctor` | `id`, `repos` (`owner/name`) | Reply: `{uid, user, repos: [{repo, status, output}]}`: `cargo --version` run in each repo's clone with the environment a check gets (the config's `path`, `CHECK_ENV`, the worker's `check_env`), so the repo's `rust-toolchain.toml` picks the toolchain, and the user the runner runs as. `yard doctor`, given this host's worker config, prints one line per configured repo, `<repo>: cargo <version> as <user>`, or a failure with cargo's output, or, when the socket does not answer, a failure naming it (D-1067-1). It asks the runner itself, so on the box it needs no sudo and reads the lane user's cargo. A repo whose clone (`yardd`'s, the base branch as last fetched) tracks no `Cargo.toml` in any directory is not asked about: its line is `ok`, saying cargo doesn't apply. A clone that cannot be read is asked about |
| `tools_tree` | worker | `id`, `repo`, `sha`, optional `github_token` | Read the tools tree from the runner's clone, fetching a missing commit with the supplied short-lived token |
| `fail` | worker | `id`, `key`, `note` | End a job as failed with a note in its log when its tools version cannot be restored |
| `log_refused` | worker | `id`, `key`, `mark` | Set or clear the job's final log-refusal mark |
| `events` | worker | `id`, `key`, `from`, `max` | Read whole session-log lines from `from`, up to about `max` bytes and at least one |
| `ended` | runner | `key` and the fields of `finished` | Sent to every connected worker once a job ends; the worker sends it on to `yardd` as `finished`. The runner waits on each job it starts, and at its own start on each job left running |

The worker opens one connection to the runner per connection to `yardd`, and closes it when that one drops.
The runner checks section 5's fences under the ticket's lock, with "connection live" meaning that runner connection, so a call held from a dropped `yardd` connection starts nothing.
Such a call is not listed in `register.jobs`: it can never start.
A `launch` goes on with what is left of its `start_within_secs`.
Recovery is unchanged: a job's supervisor is the runner's child and outlives both units.

A check outlives its runner as a model job does (t-2330, which replaces that part of D-755-1), so a deploy of yard ends no check.
Its supervisor sees it to its end and writes `exit` and its output; the runner that starts next finds it by key, waits on it and collects its result once.
Its build slot or test slot and its checkout stay held until that wait ends (ci-throughput.md section 5, "After a restart").
A registration keeps the check's test job, rerun and base run while it keeps the check, and stops them with it when the ticket closed, moved host or got a new commit.
A rerun on the head that is under way when the runner restarts carries on too; one not yet started starts after the restart.
The rerun on the base branch starts again if the restart interrupts it: the new runner ends one still running, or whose supervisor died, and starts a new one, with a new token where the check had one.
One that ended by itself keeps its result.
A reboot ends the supervisor as well, so the check ends `lost` and runs again.
So does one whose order or result the new build cannot read: it is never read as a failure of the change.

The check's lane token was in the old runner's memory alone (identities.md, "A lane's token").
The run under way has it in its environment and needs nothing.
Before the check's next run starts (its test job, rerun or base run) the runner says it needs a token, and the gate, which still holds the check's slot, mints a new one under the ticket's live claim and sends it with the `test` call.
It too is kept in memory only.

When a check exits, times out or loses its lease, the supervisor kills the check's group and session, then, on Linux, everything its own cgroup lists: the check starts in a cgroup of its own under the unit's, which `Delegate=yes` on the runner and worker units allows, so a child that called `setsid` and cleared its environment is listed too, and a runner that recovers a dead supervisor's check kills that cgroup as well.
A check can make cgroups inside its own (yard's own tests do, by running supervisors), so its end covers those too: it kills what they list, counts it among what still runs, and once none is left removes them, deepest first, then the check's own.
A cgroup that could not be removed is named in the check's log (t-1761).
Where the unit does not delegate, no cgroup is made and the supervisor, which adopts orphans, kills every descendant of its own instead.
Then, on every host, each process of its user whose environment carries `YARD_CHECK_ID`.
Where the host hides a platform binary's environment (macOS), a young orphan it could not read is named in the check's log, not killed.

A model job on a harness that runs under its supervisor (every harness but Fiber) also ends with everything it started, whether it exits, goes idle, times out, is stopped or loses its lease (t-1757).
After observing the harness process exit, the driver drains its output for at most one watchdog tick, even if a descendant keeps a pipe open and busy, so cleanup can begin (t-2240).
Spawning and publishing a harness attempt and reaping orphans share one lock, so a reaper pass cannot consume a retry attempt’s exit status using the previous attempt’s pid.
Once the harness has ended, and before yard's format step, the supervisor kills every other process of its own session, every process whose environment carries `YARD_CHECK_ID` set to the job's dir, and, on Linux, where it adopts orphans, every descendant, whatever that did to its group, session or environment.
It looks again after the format step.
What it could not end is named in the job's `stderr`.
A restart of the runner touches none of this: only the job's own end, or a stop, kills.
If the supervisor itself was killed, the runner that records the job's end kills the session and what carries the mark; a child that left the session and cleared its environment is then missed, since the tree died with the supervisor.
On macOS, which has no adoption, a detached orphan is found by the mark, and one that began while the job ran and whose environment is hidden is named, not killed.

Fiber's shared hub is never ended by this, even when the job itself started it, in whatever `FIBER_HOME`: of the processes it would end, the supervisor takes for a hub each one that listens on a socket named `run/hub` (from `/proc/net/unix`, or `lsof` where there is no `/proc`), and spares it and all below it.
That is why a model job gets no cgroup of its own, whose kill would take the hub too.
Instead, on Linux the supervisor gives itself, and so everything the job starts, a soft `RLIMIT_LOCKS` of the job's own: the kernel enforces no such limit, and a process keeps it through `setsid`, a cleared environment and the loss of its parent.
It looks for a hub below it every 2 s while the harness runs, and takes the mark off the hub and all below it, so what the hub starts after that does not carry it.
If which processes listen cannot be read, nothing the job left is killed, and the log names it.
When the job itself started a hub, an orphan that began after it may come from another job's session in it.
It is ended when it carries the job's mark, when the supervisor's session or a parent that is the job's shows it to be the job's, or when it works in the job's worktree and nothing below the hub does; otherwise it is left and named.
A command the hub started and lost before the supervisor saw the hub, a window of up to 2 s, still carries the mark and is ended.
Where there is no such limit (macOS), a child the job started after the hub, with a cleared environment and working outside the worktree, is only named.

A Fiber job's commands run below the hub, out of the supervisor's reach, so they are ended by a mark (t-1762).
The driver reports a newly accepted or resumed session id to the supervisor before sending its prompt, so recovery can name it even before the first turn event (t-2946).
When a dead supervisor left no exit, recovery first closes the recorded Fiber session on its hub and waits for confirmation before recording the job lost (t-2241).
If the hub cannot confirm the close, recovery fails and retries rather than publishing lost; a wait that finds the supervisor still alive leaves the job running, not lost.
With no recorded session id it cannot name a session to close (parks.md section 1).
`start` sets `YARD_FIBER_SESSION` in the session's environment to the dir of the job that started the session, and that job records it in its dir as `fiber-session-mark`.
A job that resumes the session copies the record, since `resume` cannot change the environment; two sessions in one worktree have different marks.
Once the driver has closed the session, whether the job exited, timed out or was stopped, and before the format step, the supervisor kills every process of its user that carries that exact mark, one that called `setsid` included.
If the supervisor died without recording an end, the runner that records it does the same, and so does a stop of the session a lost hub left behind.
A stop of a job that already recorded its end does not: a later job may be running the session, with the same mark.
What still runs after 2 s is named in the job's `stderr`.
Nothing is killed by process tree, cgroup or process session, so the hub, its other sessions and their commands are left alone; a hub that carries the mark, because a command of the session started it, is spared with everything below it.

What can still escape a Fiber job's end: a command that cleared its environment, or that the host hides the environment of (macOS); a command below a hub the session itself started; and every command of a session started before this change, which has no mark: its job writes no record and only closes the session, as before.

Every job runs as the runner's user, so the runner takes a connection only from another user: `yard runner --confined` checks the peer's uid (`SO_PEERCRED`) at `accept` and closes a connection from its own, which a lane's job could otherwise use to `cancel` or `remove_worktree` another lane's work.
The worker never opens a worktree or a file in a job dir.
It keeps the lease (section 5) in a file the runner and each job read and cannot write: the config's `lease`, in `/var/lib/yard-worker` on yardd's host, a directory only `yard-worker` writes.
Both processes read one `/etc/yard/worker.toml`; the runner ignores `token_file`, which the worker needs.
The token file is owner `yard-worker`, mode 0400: its group, which the runner's unit shares to reach the socket, cannot read it.
The runner unit sets `PATH` itself (the lane user's `.cargo/bin` first), which every job and check inherits: the worker config has no `PATH` key.
`yard runner --confined`, which the runner unit runs, refuses to start while it can read the token file or write the lease or its directory.

A role's runner (identities.md section 3, A Unix user per role) is the same `yard runner --confined`, started by `deploy/systemd/yard-role-runner@.service` as `yard-role-<name>`, with a `[role]` table in its config:

| Key | Value |
|---|---|
| `user` | The one user it takes a connection from, `yardd`'s, by name or uid |
| `store` | `yardd`'s database |
| `app_keys` | The App private key files |
| `worker_tokens` | This host's worker token files |

Who may connect: the runner reads the peer's uid at `accept` and closes every peer but `user` before it reads a message, its own user included.
It refuses to start without `--confined`, while it can open the store, a key or a token file (or its `token_file`), or when `user` is its own.
It has no worker, so it keeps no lease.
Who may send: it starts each supervisor with `--sender-uid <uid>` beside `--send-socket`, and that supervisor takes a `send` from that user alone, on `ctl` and on the send socket (harness.md section 2).
`yardd`'s user writes a message straight to the session's socket in `<runner>.send`, which is in the unit's runtime directory and not in the role's home; the runner's process carries none.
The check is in the supervisor's arguments, so it holds across a runner restart, and `RuntimeDirectoryPreserve=yes` keeps the sockets of the sessions still running across one.
The unit's `Group=` is the role's own group, whose only other member is `yard`, and it has neither the `yard` nor the `yard-worker` group.
Lane and review runners are as above.

What `yardd` asks of it: `yardd` itself connects to the socket, with no worker between, and sends `launch`, `find`, `result`, `cancel`, `fetch` and `session` (roles.md section 7, "In the role's own account").
It checks that the peer is the role's account before it writes.
A `launch` whose order names no worktree starts in `session`, beside the `state` folder, which the runner makes.
Each job gets `YARD_URL=socket`, over any `url` in the runner's config.

The limit: the processes of one role share a uid and can still interfere with each other by other means.
These checks refuse a forged connection or `send`; they do not isolate a role's sessions from one another.

A slot helper is given no credential that can push or open a PR, and the host's runner and lane users hold none.
A `git push` from it fails for want of a credential, as a lane job's does today (the job token gets 403; yardd pushes with its own, after the check).
This depends on the host's runner user holding no push credential: an unconfined Mac whose runner user holds one gives a helper whatever that user holds, just as for a lane job.
Yard does not check that condition (D-1224-4).

The socket is in `/run/yard-runner`, not `/run/yard`: `yardd.service` already has `RuntimeDirectory=yard`, and systemd removes a unit's runtime directory when that unit stops, so two units sharing it would delete each other's sockets.

The runner units also set `RuntimeDirectoryPreserve=yes`, so a stop does not remove `/run/yard-runner` (or `/run/yard-review-runner`).
`yard-update` stops a unit and starts it again, and a job that was running keeps its supervisor across that: the supervisor listens on its send socket for the run's life, and a socket that systemd deleted is never bound again.
Without the line, a message to such a job is answered `ended` and never reaches it (t-1734).
`restart` alone does not cover it, since it stops the unit the same way.
`tests/runner_units.rs` fails when a runner unit has a `RuntimeDirectory=` without that line.

Rejected: one worker process as `yard-lane`, which this section proposed first and the first worker builds used.
Repository code a job runs then shares a uid with the worker, reads its token from its file or `/proc/<pid>/environ`, registers as the worker, and can record an approving review.
No host runs a repo other than yard's own without the split.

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
# Each check gets a child cgroup of the unit's (t-755).
Delegate=yes
KillMode=process
# A cargo or model job killed for memory does not stop the worker.
OOMPolicy=continue

[Install]
WantedBy=multi-user.target
```

- `deploy/systemd/yard-runner.service` is the same unit with `User=yard-lane`, `Group=yard-worker`, `Slice=yard-lanes.slice`, `RuntimeDirectory=yard-runner` and `ExecStart=/usr/local/bin/yard runner --confined`, and no `Requires=`; it keeps `KillMode=process` and `OOMPolicy=continue`.
  Both units set `Delegate=yes`, so a check can have its own cgroup (t-755).
- Every job is a child of the runner, so it lands in `yard-lanes.slice`: lanes get 80% of memory at most and half the CPU weight of `yardd` and the roles, which stay in `system.slice`.
  Today checks run inside `yardd`'s unit; slice 1 moves them out.
- `yardd.service` is unchanged.
  `After=yardd.service` only orders yardd's host's worker; a worker starts fine before `yardd` and retries.
- The percentages are a starting point for the chief of staff to tune; they are not the owner's call.
- Harness logins.
  Each harness on yardd's host keeps its login in a file under the user's home, not a keyring, so a unit that sets `HOME` can read it with no login session.
  Still UNVERIFIED as `yard-lane`: nobody has run a harness as that user, and no Claude login exists on yardd's host today.
  Slice 5 tests each harness the config names.
- A harness that needs a user session.
  One harness runs a per-user hub as a systemd user service, which needs the user's service manager, and a system unit with `User=yard-lane` has none.
  The owner's steps therefore turn on lingering for `yard-lane` (`loginctl enable-linger yard-lane`), and the runner sets `XDG_RUNTIME_DIR=/run/user/<uid>` for its jobs when it is unset and that directory exists.
  Rejected: a second system unit for the hub.
  It would put one harness's layout into yard's units.
  Slice 5's test starts a job of that harness from the runner after a boot with nobody logged in.
- The uid split is the only containment.
  A harness sandbox using `bubblewrap` can start on the servers (Grok's `strict` one was tried on a Linux server on 2026-12-25), and a new user does not change what contains a lane.
  Nothing in this design counts on a harness sandbox.
- A test that must not descend from a model session runs as the conductor's check, never inside a job's own session: a check the runner starts has no harness for a parent.
  A repo with such tests says so in its briefs (fiber#5398 is the case).
- `gh` and jobs.
  A job's `YARD_TOKEN` can ask `yard gh-token` only for a `contents` read token on its ticket's repo (identities.md section 5), which is what its git fetch uses.
  It gets no `GH_TOKEN` and can mint no token that writes.
  The conductor opens the PR, writes its body and posts the verdict; a job reads its ticket from its brief.
  Briefs do not tell a job to run `gh`, and a job that does is refused by GitHub, not by yard.

Moving an existing host to `yard-lane`: the runner starts from fresh clones under its own roots.
Worktrees and build directories made under another account are not handed over; tickets in flight there finish or are relaunched (below), and the old trees are removed by the role that owns the host once nothing runs in them.
Build caches under the old account's home do not carry over, so the first builds are cold; with a build directory per slot (repos.md section 3) that is `builds` cold builds, not one per lane.

A ticket's record holds its worktree's path (`claim.done`), and the runner cannot use a path outside its roots.
So, on any host:

| Rule | Detail |
|---|---|
| Before a step that needs the worktree | Once a pass, the conductor's `git` call `locate` has the runner test that the recorded path is under its worktrees root and is a worktree of its clone |
| When it is not | The runner makes a worktree for the ticket's branch under its own root, from the head saved under `refs/yard/wip/<branch>` when it descends from the branch's head on origin, and from the branch's head otherwise (parks.md section 3). From a save it checks out the save's parent, clean, and keeps the save aside for the next job that writes the worktree, so a step yardd runs itself never meets the saved files. The conductor appends `worktree.rerooted` with the old path, the new path and the commit. Later steps read the newest of `claim.done` and `worktree.rerooted` |
| What that needs | One of the two on origin. A ticket with neither has nothing to start from, and parks `job_failed` with `seen` `no worktree at <path> and no pushed branch` |
| At the move | Before the runner is switched on, every in-flight ticket's worktree head is pushed by the account that owns it, so nothing is on the old trees alone. With a push at every job's end (parks.md section 3) that is already true |

macOS: launchd daemons (t-1254).
This is a Mac as a lane host; for one that is yardd's host too, see identities.md section 3, "yardd's host (a Mac)".
The Mac is installed as a box is: its own `yard-worker` and `yard-lane` users, the worker and the runner as LaunchDaemons with `UserName` set (`deploy/launchd/`, INSTALL.md section 11), and every job, check and git command as `yard-lane`.
They start at boot with nobody logged in.
The runner builds for macOS: `peer_ids` reads the socket's peer with getpeereid, and a dropped worker is seen by kqueue.
The lease binds as on a box, the worker's `capacity` says `split`, and the Mac sets `only_marked = false` and claims any ticket, with first claim on `host:mac` tickets (order.md).
- Harness logins on the Mac come from files, not the login Keychain (D-1254-1).
  A daemon has no login session, so a Keychain login cannot be read.
  Each harness gets a file or environment credential under `yard-lane`'s home, owner `yard-lane`, mode 0600: the runner's plist sources `~/.config/yard/harness.env` (Claude Code's long-lived `CLAUDE_CODE_OAUTH_TOKEN` from `claude setup-token`), or the harness's own settings name a file (codex's `auth.json` with its file credential store).
  The owner makes them; they are on the keep list.
  Fiber is supported as `yard-lane` (t-1265): its release installer puts the binary in `~/.local/bin` by default, and `fiber login codex --device` stores credentials under `~/.fiber/credentials/codex/`.
  `deploy/launchd/dev.yard.fiber-hub.plist` runs `fiber hub serve --installed` as `yard-lane`, with `FIBER_HOME` set to that user's `~/.fiber`, at boot without a login.
  Yard connects to its `run/hub` socket and starts no hub itself.
  `check-lane.sh` checks that the hub answers as `yard-lane` unless Fiber is refused.
  The Mac's `refuse_harness` is `["muse"]`: Muse has no known file login.
  INSTALL.md section 11 gives the install, login and launchd commands.
- Rejected: auto-login of `yard-lane` to give it a login Keychain.
  It weakens the Mac for every user.
- Rejected: a LaunchAgent in a lane user's login session.
  It needs that login, as auto-login does.
- Rejected: the worker, runner and jobs as the owner's account, started by hand, with `only_marked = true`.
  A job could read the owner's home and Keychain, so the Mac took only marked tickets, and the lease did not bind.
  It was the install before t-1254.
- The worker sets `AbandonProcessGroup`-like behaviour itself on macOS: jobs are started in their own process group, so they outlive a worker restart.

## 8. A single-host install keeps working

- A host whose `[hosts.<name>]` table has no `worker_token` key runs as today: `yardd` uses the in-process `LiveGit` and `LiveJobRunner` for it, with `clones`, `worktrees` and `[jobs]` from `yard.toml`.
- No `[service] worker_listen`: no listener; nothing new runs.
- Config, socket, CLI, events and the store schema of today stay valid.
  New keys are optional.
  One new event, `placed`; a ticket with none runs on `[service] host`, as every ticket does today.
  The other new names are a park reason (`host_lost`) and a wait (`HostDown`), both additions.
- Moving yardd's host itself to a worker is a config change (slice 1), done when the slice is proven, and reversible by removing `worker_token`.
