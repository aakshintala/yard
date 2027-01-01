## 9. A job keeps the tools it started with

A lane's job calls tools between its turns: scripts, and the text of the skills its harness loads.
Where those are one live checkout, a merge to the tools' repo changes them under every running job.

The rule: pin the tools a job runs, and never pin what a role or `yardd` uses to control the job.

| | What | How it reaches a job |
|---|---|---|
| Pinned | What a job itself runs or reads from the tools' repo | A directory per version, fixed for the job at its start |
| Never pinned | The harness programs, installed per host (harness.md); the `yard` binary, which must equal `yardd`'s version (section 2); the runner; tokens, leases, stops and holds; the choice of model, which `yardd` makes at each launch; a guard a harness runs as a hook; anything that installs permissions or settings; a store that jobs share, such as file claims | Read live, so a tightening binds a running job at once |

- Nothing that checks or stops a job is read from a job's pinned version.
  A guard hook in the lane user's harness settings is named under `<tools>/current/`, which always points at the newest version.
- A pinned tool that reads state jobs share keeps that state's format readable by every version still installed, since jobs on two versions read it at once.
- A job reaches its tools at one stable pattern, `<state>/<job>/tools/bin/<name>`.
  Where the lane user's harness allows tools by path, its settings name that pattern.
  Those settings are written once at the install on yardd's host, with the lane user's other settings, which is the owner's step; yard changes no allow rule of any existing user, and no deploy changes one.

Config: `yard.toml` gains `[tools] repo` (`owner/name`, a configured repo), `notify` (roles, default all) and `forbid` (strings, default none); `worker.toml` gains `tools`, a directory the worker's user owns and the lane's user can read and not write.

A version is a commit of the tools' repo, named by its first 12 hex characters (harness.md section 1).
A version installed under the old `<12-hex sha>-<8 hex of the program's hash>` name is still read, and its commit is the part before the hash, but it is never made again: a job that needs it gone fails as below.

| Step | What happens |
|---|---|
| A version is installed | The worker checks the commit out of its clone of the tools' repo with git, so file modes are kept, into a staging directory under `<tools>`, and renames the directory to `<tools>/<version>/`. A version directory is whole or absent, and is never changed once it is there. Then the worker moves the link `<tools>/current` by writing a new link beside it and renaming that over the old one, so a guard named under `current/` never finds the path missing. It runs nothing from the tree. An install is refused, as `tools_failed`, when a file under the tree's `bin/` holds one of the `forbid` strings: a script that calls its siblings by a path in a home directory leaves the pin at its first such call |
| A job starts | The runner resolves `current` once, makes the link `<state>/<job>/tools` to that version in the job's state directory, puts `<state>/<job>/tools/bin` first on the job's `PATH`, sets `YARD_TOOLS` to the link and `PYTHONDONTWRITEBYTECODE=1`, points the harness's skills directory at `$YARD_TOOLS/skills`, and reports the version; `yardd` records it on the job, and reads it from the worker (`tools_of`) for a job it finds again that has none recorded. The runner pins only when `yardd`'s order says `[tools]` is set (`pin_tools`). Every process of the job inherits these |
| A job goes on | A later turn, a resume and a check of the same job read through the same link. Every launch is checked against the version it will run: a new job's `current`, a resume's source, and the version a job dir that exists already names. When that version is gone, the worker installs that commit again, also at its start and at each GC for a version a pending or running job names; when it cannot, the job fails and the ticket parks `job_failed` with `seen` naming the version. A job is never moved to another version without a role's command |
| A role moves a job | `yard job retool <id> [--to <version>]`, by a role or the owner, moves the job's link to `current` or the version named, and the conductor appends `tools.changed` {`from`, `to`, `by`}. The job's next call of a tool gets it. It is how a running lane takes a fix it is waiting on without being stopped |
| A version is removed | By the worker, when no pending or running job on the host names it (a check's base run counts as a job on its check's version: it runs through the check's link after the check's own shell has ended) and it is not `current`, at each job's end (the job that just ended no longer counts), after each deploy and at the worker's start. The list of jobs and the removals are one step that no launch or `retool` picks a version in. That gate is the rule; the newest three are also kept regardless. A job cannot remove one |

A pinned Fiber session starts with `YARD_TOOLS` and its `PATH` entry through `fiber-tools` in the session's first job directory.
That link points to the current job's own `tools` link; each resume redirects it before the session runs, so retooling the current job affects the next tool call without changing the earlier job's pin.
Fiber also receives `PYTHONDONTWRITEBYTECODE`.
A session started before pinned tools were passed to Fiber has no such environment to redirect.

The link is a pin, not a control: a job runs as the runner's user and can move its own link, as it can edit its own checkout.
The versions and `current` are the worker's and a job cannot write them.

A brief names a tool by its name on `PATH`, or under `$YARD_TOOLS`, never by a path in a home directory.

As built:
- The check that the lane's user cannot write `tools` runs only when the worker and runner are split (section 7): the worker compares the runner's uid and gid, read from its socket, with the tree's owners and modes.
  On a one-user host the worker and its jobs are one user, so a job can change its tools; the worker logs that once at its start.
  The pin still holds against a deploy, which is what this section is for; it does not hold against the job itself.
- With the split, the worker asks the runner for the commit's files (`tools_tree`, a git call in the runner's clone of the tools' repo) and installs from what comes back.
  On a one-user host the worker reads its own clone.
  Either way a commit the clone lacks is fetched by the host's own git, with the credential helper and settings every yard git command runs with and a token in that one git process's environment (below), never a bare `git fetch`; the `tools` message carries no credential.
- The split-host check resolves the `tools` root (a root that cannot be resolved stops the worker, naming it), follows a link under it once, and counts every group the runner's user is in, not only its primary one.
  It also refuses a root whose parent, or any directory above it as written or as resolved, the runner's user can write: whoever can write one can rename the root and put a tools directory of its own in its place.
  A directory others can write is accepted with the sticky bit, which stops them renaming what is not theirs.
- With no `[tools]`, or no `tools` in `worker.toml`, a job starts unpinned and its record has no version.
  With `[tools]` set and a host that keeps tools but holds no version yet, a launch there waits, and the wait names `yard tools deploy`.
- A harness's skills directory is pointed at the job's version through the harness's own per-job environment variable or config directory, named per harness under `[skills]` in `worker.toml`, never by a link in a shared home.
  A harness with neither is listed there with an empty value: its jobs start, their records say their skills are unpinned, and the deploy note names it.
  Every model job's order names its harness, so the table must list every harness a lane on the host uses; a harness it leaves out of `[skills]` and that a job's order names is recorded as unpinned, as is one listed with no variable.
  On a host with no `[skills]` at all, each model job's record says its skills are unpinned for every harness.
- The job's link lives in `<state>/<job>/tools`, in the job's state directory.
  It is a pin, not a control: nothing in yard relies on it to stop a job moving its own link.
  The version on a job's record is the one the job was started with or last `retool`ed to; it is not proof of what the job ran.
  `yard job retool` is how a role moves a job and it appends `tools.changed`.
- `retool` writes the move down (`job_tools.moving`: the version asked for, who, why) before the worker moves the link, and clears it in the transaction that appends `tools.changed` and records the new version.
  A `yardd` killed, or a connection dropped, after the link moved and before that transaction leaves the written move; `yardd` reads the job's link from its worker (`tools_of`) at the next `retool` of the job and at each pass of its deployer, and records `tools.changed` from the recorded version to the one the link names, with the `why` of the written move, then clears it.
  A worker's refusal, or any failure it answers, is followed at once by that read, so a runner that moved the link and lost its answer is recorded too.
  The runner moves a link only under the ticket's lock and only while the connection that carried the `retool` is open (read as the peer's hangup, so bytes it sent before it went and left unread do not hold it open), and answers `tools_of` under the same lock: a `retool` still queued on the lock when its connection dropped never moves the link, so a link read unmoved means no move is left to come, and the written move is cleared.
  `yard job show` says a move is written and not yet recorded.
  `yardd` takes one `retool` at a time from its read of the record to its commit, so two overlapping ones cannot move the link in one order and record in the other.
- `tools.wanted` and the deploy's note are rows of `tools_wanted` and `tools_deployed`, not ticket events: a deploy a newer one replaces before every host answers gets its note when the newer one takes over, naming the hosts that had not answered; the note's title and `## For running work` text are the merged pull request's, read from GitHub by number or by commit, and when it cannot be read the note says so; a deploy by `yard tools deploy` has no ticket.
  `tools.changed` is a ticket event.
  A `retool`'s report to the chief of staff carries a one-line headline of its own, since `--why` may be longer than a headline.
- The supervisor of a model job holds the harness to its timeout and the host's lease itself, and stops it through its process group; nothing it uses for that is read from the version.
  A version that is gone therefore never decides when the job stops.
- A tree is refused when a file under `bin/` holds a `forbid` string, and so is one where a `bin/` entry is a link that resolves, through any chain of links in the tree, to a file or dir holding one.
  The check runs on every deploy, including one of a version that is installed already, so a `forbid` string added since refuses it and `current` stays.
- A version a pending or running job names that is gone, and that the worker cannot install again (at its start, at each GC), fails each job on it: the runner ends the job as failed with a line in its log naming the version, and the ticket parks `job_failed`.
  A launch that finds the same, for a first start or for a resume, parks `job_failed` naming it too.
- The fetch of a commit the clone lacks runs through the host's own git, as every yard git command does, with a GitHub token in the environment of that one git process.
  On a one-user host the worker's own token is passed to `yard credential`, which asks `yardd` for GitHub's token.
  On a split host the worker asks `yardd` for a 1-hour token that reads the tools repo's contents and nothing else (`yard gh-token --read-only`, the set any lane's git call gets for a repo), with its own `yard` token in that process alone, and sends only that GitHub token in its one `tools_tree` call; the runner gives it to the fetch as `YARD_GIT_TOKEN`, which `yard credential` answers git with, asking `yardd` for nothing.
  The worker's own token and a token with the conductor's scope never reach the runner.
  The GitHub token is never in the `tools` message, the installed tree, the clone's config or a log, and the runner keeps it for the call only.
  It is as readable from `/proc/<pid>/environ` to a job of the runner's user for the seconds the fetch runs, and what it reads is one repo's contents, which a lane's own token reads already.
- Every dir the worker makes under `tools` (the root when it makes it, the staging dir, a version's dirs, `.deploys`) is mode 0755, and every file it writes there outside a tree 0644, whatever the umask of the worker's service is: the lane's user reads and enters them and writes none.
  A dir that is there already, such as a root the owner made, keeps its mode, which the start check holds to the rule.
- A running job whose version is gone and cannot be installed again is stopped by the runner by whether it is running, not by whether `exit` exists: a model job is stopped through its supervisor's `ctl`, which stops the harness's process group.
  The reason goes where the job's failure is read from: a check's `stdout`, a model job's `stderr` and its timeout marker, whose note the job's result appends.
  Both are written before the stop, since the stop lets the job's own wait read its end and send it, and the worker keeps that first result.
- A check counts as a job on its version from its launch until the wait on it ends, not only until its shell's `exit`: that wait is what starts its base run, and between the two no entry would hold the version.
  The check's dir holds a `base-wait` file from its launch until that wait ends, so a runner restarted in between still counts the check on its version and waits on it again.
  A split check's test job also holds the marker; the check's completed wait removes both markers, including after a restart, before the directories can be removed.
  A runner that starts finds a failed check with a tools link, no base run and an `exit` written in the last 10 minutes that has no such file (launched before it existed) and gives it one.
  A host set to pin that has no `current` (removed after the worker registered holding one) starts no new job: the runner answers `no_tools`, which `yardd` reads as the wait for `yard tools deploy` that a host with no version has.

How a version gets there.
No role session is needed, and no role logs in to a lane host.

- On `merge.done` of a ticket in `[tools] repo`, in that transaction, or on `yard tools deploy <sha>` by a role for a merge made outside yard, `yardd` appends `tools.wanted` {`sha`, `n`}, where `n` counts up.
  A commit that is not on the repo's base branch is refused, and so is one not given as a full hash: a version is named by its commit's first 12 characters, so an abbreviation would name another version than the full hash does.
- `yardd` sends each connected worker `tools` {`sha`, `n`} for the newest `tools.wanted`, then, at its own start and at each `register`, to any worker whose `register` shows it behind.
  So a crash between the merge and the send loses nothing.
- A worker installs one version at a time and moves `current` only to a higher `n`.
  It answers `tools_ok` {`version`, `n`}, or `tools_failed` with the reason, which is an alert to the roles in `notify`.
- When every connected worker has answered, or 5 minutes after the send, `yardd` appends `tools.deployed` {`sha`, `n`, `hosts`} and writes one `note` post to the roles in `notify`.
  It holds: the merged pull request's title; the text under the heading `## For running work` in its body, or the line "no `## For running work` section"; each host that has not answered; and, per host, each job still on an older version as job id, ticket and version, the first 30 and then a count.
  A job on a host that has not answered is listed unless its version is this commit's.
- Jobs started after a host's `tools_ok` use the new version.
  Nothing running is touched, so a deploy waits for nothing.

`## For running work` is the tools' repo's own rule, checked there: a pull request that changes what a brief must say, or anything a job reads out of a role's post, says so under that heading.
Jobs on two versions read one ticket's posts, so the role that writes them needs to know to write what both accept until the older jobs end.
yard quotes the section and requires nothing of it.

A change that alters what the next job sees is a major decision, ratified before it merges (roles.md section 2b), so the affected role has changed its briefs by the time a job starts on the new version.

Rejected: holding a deploy until no lane is between two steps.
With twelve lanes there may be no such moment, and a forced cutoff brings the fault back.
Rejected: a notice with no pin, which reports the fault and does not prevent it.
Rejected: a pin with no `retool`, which leaves stopping a lane, and losing its session, as the only way to give it a fix.
Rejected: giving the scripts of today's factory a pinned path.
A pinned copy would need a widened allow rule; yard's runner sets the path for a job instead.

## 9a. Deploying yardd and workers

A job's `yard slot run` waits through a short unanswered yardd restart or deploy.
If yardd gives no answer to slot takes for 30 continuous minutes, measured across calls in the job's own state, it exits 3 and reports an unreachable yardd as a host fault instead of telling the job to retry a full host.
Any yardd answer resets that interval, including a refusal or a held slot.
The usual per-call wait cap still applies before the bound; a full host whose yardd answers still tells the job to run the same command again without limit.
A job that cannot record its outage also reports a host fault rather than retrying indefinitely.

The chief deploys `yardd` and the worker binaries with one command (below); the hand steps in deploy/INSTALL.md are for when that cannot run.
With the full suite off the pull request gate (the light-gate trial), main's head can hold code no full run has passed, so that commit is never simply main's head: it is the one `yard deploy pick` prints.
Tools deploys (section 9) are of another repo, whose own merge rule and CI decide them, and are not gated here.

`yard deploy pick [<sha>] [--repo <owner/name>]` is read-only.
It prints a commit and deploys nothing.
`--repo` defaults to yard's own repo (below).

- Green: every push run on the base branch at the commit completed with conclusion `success`, and its checks passed.
  It is read from the same source as the read of main's head that the red-main hold uses (the push runs on main at the commit, then its check runs), so the hold and a deploy agree on what green means.
  The commit must have a push run of the full suite's own workflow (`yard`, `.github/workflows/yard.yml`): another workflow's passing run does not count, and a commit whose `yard` run is not yet created is not green.
  A run queued, in progress, cancelled, skipped or failed, or no run at all, is not green.
  The command never waits for a run: it names the last green commit instead.
  An unfinished `check-macos` or `check-macos-due` check run, which the timed `yard-macos` workflow puts on main's commits, holds no commit back; a failed one does (t-2337).
- With no commit named, it prints the newest green commit among main's last 50.
- When that commit is older than the build the running `yardd` reports, it still prints it and adds the line `this is a rollback from <running sha>`: the deployer decides, and a refusal would block a real rollback.
  The build is the commit `build.rs` stamps into each binary (`YARD_BUILD`, 12 hex characters; a build outside a git checkout has none).
  A running build not among main's last 50 commits adds no line, nor does one that does not know its commit.
- With a full commit hash named that is not green, it refuses, saying the commit's state and naming the last green commit.
  A short hash is refused before any read.
- With no green commit among main's last 50, it refuses: `no commit in main's last 50 has a passing full run; nothing to deploy`.
  This holds for a named commit too: a green commit older than the 50th is refused.
- Exit codes: 0 when it printed a commit (the first line is the hash), 1 when it refused.
  A GitHub read that fails is an error, not a pick.

Every role and admin may run it (identities.md, section 1).

### The chief deploys

`start`, `status` and `stop` are built (t-1429), and so is `rollback` (t-1430).
The chief deploys yard itself, with one command and without sudo.
The chief's session has no root (setup.md section 2), and the deploy ends the yardd it is talking to.
So the chief only asks: yardd runs the deploy, and a small root helper on each host changes the files.
On an install that updates from public releases, `start` will wait for the person's yes (release.md section 5; not built).

| Command | What it does |
|---|---|
| `yard deploy start [<sha>] [--without <host>] [--units-by-hand]` | Starts a deploy of the commit `yard deploy pick` prints, or of the one named, under the same rules. The chief's role and admin only. One deploy at a time |
| `yard deploy status` | The deploy's step, its rehearsal (running, then the result, also after the deploy ends), each host's build, and what it waits on. Every role |
| `yard deploy stop` | Ends a deploy before any host has changed, and restores the caps. After that it is refused, except on an unconfirmed yardd that has told the chief it cannot end the deploy by itself (below). The chief's role and admin only |
| `yard deploy rollback [--without <host>] [--units-by-hand]` | Goes back to the build before this one, on every host or none, by the steps below, when no migration has run since. Otherwise it refuses, and names the store's copy and its age: an old build refuses a migrated store, and restoring the copy loses every record made since. Restoring it is then its own ratified decision. Both flags follow `start`'s rules (D-1430-1).<br>`--without`: a bad build must not stay because one lane host is off. The host takes no jobs until it connects and gets the older build.<br>`--units-by-hand`: a rollback under units it does not match can leave a service down, and the flag costs one word once a person has checked. The refusal names the files that differ.<br>The chief's role and admin only |

No build goes on a Mac that no Mac has tested (t-2337, P-15300).
With a Mac among the deploy's hosts (a host not left out whose worker reports `mac`, or yardd's own on macOS), `start` also needs `check-macos` passed on the commit, and otherwise refuses, naming the hosts, `--without`, and `gh workflow run yard-macos.yml --repo <owner/name> --ref main`, which tests main's newest commit.
A failed `check-macos` makes the commit not green for every host.
It passed when some run of it on the commit ended `success` and none failed, read over every check run (`filter=all`), each workflow run counting by its newest attempt that was not skipped: a later timed run that skips the tests changes nothing (deploy/INSTALL.md, section 1).
`pick` does not ask for the success, and `rollback` goes back to a build the hosts already ran.
The update helper holds the rule for every other way a build reaches a Mac, the order to a worker of another build included.

The steps, each recorded in the store before it starts, so a restarted yardd goes on from the one it was in:

1. Fetch.
   CI builds `yard` and `yardd` for Linux and macOS on every push to main and keeps them as artifacts of the run.
   Each host's helper fetches and checks its own, then runs `yard --version` on the new file while the old service still runs, because macOS can hold a new file's first run for minutes.
   A host that is off, or cannot fetch, stops the deploy here, with nothing changed.
   `yard deploy start --without <host>` leaves one out: it takes no jobs until it has the new build, which it installs when it next connects.
   A rented host that sleeps, or is on its way there, is left out without anyone naming it, and the deploy never wakes it (machines.md section 3).
   The deploy's record lists those hosts as `asleep`, apart from the ones a person named, and `start`, `status` and the chief's post say so.
   One put to sleep before the build is kept is added then.
   One that is waking is waited for as any host is, and `start` does not refuse it for being away.
   - `start` refuses at once when a worker in the deploy is not connected, and names `--without`.
     yardd's own host cannot be left out.
     A worker that goes away in the fetch has two minutes to come back.
   - Then comes the new build's `config check` on yardd's `yard.toml`, run from `builds/<commit>/` on yardd's host.
     `start` cannot run it, since the build is not there yet.
     A config it refuses ends the deploy with nothing changed.
   - The step ends with a rehearsal (t-3172): yardd runs `builds/<commit>/yardd rehearse`, which starts the new build on a private copy of the newest hourly backup (`docs/contracts.md`, Migrations).
     Every `start` does so, with a migration pending or not, and no flag skips it.
     The running yardd serves and jobs run meanwhile, so the command has the lowest priority.
     - It passed: the drain begins.
       Any failure ends the deploy as failed with nothing changed, and the chief's post gives the reason.
     - It may go five minutes without progress, unpacking and clean-up included; a process of it coming or going, or using the processor, is progress (`src/service/rehearse/progress.rs`).
       A process too short-lived to be seen by a reading counts too, through the parent that waited for it.
       A rehearsal that cuts itself off says what it was doing and the last reading: each process or thread id with its count.
       Past four times five minutes on the clock it is killed however it moves.
       The command ends itself five seconds sooner, so that its report of what took so long is read.
       At five minutes without progress yardd kills it and every process it started, whatever state they are in.
     - A build from before the command ends it with exit code 2, nothing on stdout and `unexpected argument 'rehearse'` on stderr.
       It is deployed all the same, and status and the finished post say `not rehearsed: this build cannot`.
       Any other answer that is not a report is a failure, such as a build that has the command and refuses its arguments, also with exit code 2.
     - `yard deploy stop` ends the command, which removes its directory.
       So does the end of yardd: on Linux the command is told to end when the yardd that started it dies, since the service manager leaves a stopped yardd's children alone.
       A restarted yardd still in this step rehearses again from the start.
       While another rehearsal runs on the store, or one that was ended still cleans up, the deploy tries again for up to five and a half minutes.
       A command that has not ended 25 seconds after a stop is killed with all it started.
     - What is known is kept in `*.deploy-rehearsal.json` beside the store, under the deploy's id, so it outlives a restart and an undo and needs no migration: running, passed or failed with the reason, the total time, the migration's time, and the backup's name and age.
       `yard deploy status` shows it, and the chief's finished post has it in one line.
       A result that cannot be saved ends the deploy, with nothing changed.
   - A deploy that ends here ends as failed, and the chief's post gives each host's reason.
   - A rollback fetches nothing: each host's helper keeps the build before in `saved-<slot>/`, and refuses to fetch a commit that is no longer among main's last 50.
     The step only runs `config check` from that saved build on yardd's host, and rehearses nothing: that build has run on this store.
2. Drain.
   No new job starts on any host, checks included: the jobs cap and the build slots both go to 0, because a check counts only under build slots (section 6a).
   Role activations go on, or the chief could not run `stop`.
   The drain waits on jobs that have started, review workers' jobs included.
   It does not wait on queued ones, on a role's helper jobs, which go on with its activation, or on checks, which run on through the restart and are collected after it (section 6a; t-2330).
   A job counts from when it takes its job slot, which is before its runner is asked to start it: its handle is recorded only some time after the start.
   After `deploy_drain_minutes` (default 45), what still runs is left to the restart rules of section 5.
   From the drain until the deploy ends, `yard caps` refuses, with `deploying`, to raise the jobs cap or build slots of a drained host.
3. yardd.
   Its helper stops yardd, copies the store, installs the build and its briefs, and starts yardd.
   If the new yardd does not answer within two minutes, the helper puts back the old build and the store's copy, and starts that.
   Time spent copying or migrating the store does not count towards the two minutes: the two together have one limit, `migrate_minutes` in the helper's own config (default 15), and past it the helper restores in the same way.
   - Until every host is on the new build (step 4), the new yardd only answers.
     It starts no job, activation or pass, makes no push, merge or other write to GitHub, and issues, rotates and revokes no token: a restored store would not know a worker's new token, and would refuse that host.
     A worker that is due to rotate does so after the deploy is kept.
     Writes wait until the deploy is kept, so a restore loses none of them (t-2413).
   - Commands in that time (t-2413, replacing D-1353-1, point 1): every write is refused before anything is recorded, including store-only writes and `yard job end`.
     The exhaustive accepted list in `server/deploy_gate.rs` names reads and `yard deploy status`, `stop` and `pick`; adding a command or subcommand requires a compiler-checked choice.
     Reads answer without marking seen or delivered.
     The deploy’s own records and posts to the chief remain allowed internally.
     The refusal names the deploy, says nothing was done and to try again when `yard deploy status` shows it finished: code `deploying`, exit 30.
     Every console write, uploads and sign-in included, gets the same refusal with HTTP 409.
     yardd’s own reads of GitHub may go on.
   - Built: `yard job end` waits on `deploying` and asks again until yardd takes the form (t-2411; contracts.md).
     `yard slot run` also waits on `deploying` at the take and claim, within its normal wait cap; at the cap it names the deploy, exits 75 and tells the job to run the same command again (t-3050).
     The native app keeps explicitly refused writes, shows that Yard is updating, and resends until accepted; closing first leaves the text as a draft (t-2412; app.md, Writes during an update).
     The deleted console page is not recreated, and break-glass pages show the refusal without resending.
   - A job that ends in that time (D-1353-1, point 2) leaves its result with its worker.
     yardd takes the worker's `register` and `finished`, but asks for no `result`, ends no job (not as lost either), sends no `cancel` and no message to a running job, and removes no job dir.
     A host whose `register` came in that time gets no new job until its jobs are settled.
     When the deploy is kept, yardd closes those hosts' links; each worker registers again at once, and its jobs are taken as at any start of yardd.
     Jobs on yardd's own host are left and settled in the same way, and a role activation's end is recorded after the deploy is kept.
     After a restore the old yardd does all this at its own start, since its store still has the jobs running.
     Either way each result is collected once.
   - `yard job end` keeps its form with the caller and waits until yardd takes it, including over a restart or undo.
     The retry is idempotent: an accepted form is recorded once, never discarded by an undo of an unconfirmed deploy.
   - The helper writes its result to a file outside the store.
     A starting yardd reads that file before it goes on with a deploy: the restored store still says the deploy is in this step, and without the file the old yardd would install the bad build again.
     On a restore it ends the deploy as rolled back, restores the caps, and tells the chief.
     Refused writes remain with their senders.
4. Workers.
   As each old worker is refused (section 2), its helper installs the build and restarts the worker and the runner.
   - The refusal carries the order: an id, `install` or `previous` (what yardd's own host did), the full commit, and for a `previous` the read-only token its fallback needs.
     It is sent only to a lane host whose token is proven, and only while yardd's own build is there by a deploy that runs, or by the newest that changed any host's build.
     After one that was rolled back, any lane host gets it; after one that was kept, only a host that was left out, by `--without` or asleep, does, as a `previous`, whose fallback fetches and installs the build.
     With no such deploy a worker of another build is refused as before, and nothing is installed.
   - A rented host that wakes on another build gets the same order, however many deploys it slept through, and after a rollback too.
     It takes no ticket until it registers on yardd's build; its tickets wait as `host_waking` with cause `updating`.
     One left out of a deploy that still runs gets its order when that deploy ends.
     When its helper ends the order without the build, its tickets wait as `host`, and its machine sleeps by its idle rule and is not woken for them.
   - The worker's next `register` carries its helper's last answer, so yardd knows how the order ended.
     The same order given again does nothing twice.
     One that ended with the worker still on another build is not given again.
     One the helper never answered is given at each connection.
     In both cases the chief is told once, over restarts of yardd too: `deploy_hosts_told` records it with the post.
   - A host is back when its worker is connected on the new build and its helper has ended the install as `installed`.
     This includes a fallback install reported again when the worker reconnects: its answer belongs to the original order, even though the helper's install request has its own id.
     The connection alone is not enough: the helper then still watches the worker and the runner for 60 seconds, and puts the old build back if either does not stay up.
     A review worker's service that was already down when the install began is not asked to stay up.
     So yardd asks each connected lane host's helper, through the worker, how the install ended, and asks again after a dropped link or its own restart.
   - The deploy is kept only when every host in it is back.
     Until then yardd stays unconfirmed, so no job has run on the new build anywhere.
   - If a host is not back within five minutes of yardd's start of this step, yardd undoes the deploy everywhere: its own helper puts back the old build and the store's copy, and each worker, refused by the old yardd, has its helper put back the build before.
     No host stays on another build than yardd's and takes jobs, since yardd refuses a worker of any other build.
   - Optional state verification lifecycle (t-2972): the workers step can start a verifier on its own thread while hosts return.
     It cannot choose `Keep` until both verification and every host have passed.
     A failed check, a verifier that stops without a result, or a check still unfinished at the existing five-minute `BACK_WITHIN` deadline chooses `Undo`.
     The deadline is shared with hosts and is not extended by verification or a restart.
     The engine never joins a slow verifier; cancellation tells it to stop, and a verifier must check cancellation before any repair or further write.
     A rebuild checks it inside its write transaction, once it holds the lock and again before it commits, and rolls back when cancelled.
     A check done at or after the deadline fails, whenever the engine reads its result.
   - A restarted yardd with verification enabled starts the check again while no ending has been chosen, even if the last process recorded a pass.
     Once undo is chosen, it continues that decision.
     A keep the helper has not yet acted on is checked again when the check is still owed, and becomes an undo if that check fails or is late.
     Verification waiting and results are recorded atomically in `*.deploy-verification.json` beside the store, scoped to the deploy id, so no schema migration is needed and an undo does not erase the diagnostic record.
     Status includes the verification result and lists a pending verification among its waits.
     The log names the result, checked count and rebuilt tickets; the finished post includes the checked count and rebuilt tickets.
     A report that cannot be saved prevents keeping the build.
   - What is verified is the kept ticket state (t-2973; contracts.md, Migrations).
     A deploy whose start filled or rebuilt that state for every ticket is not kept until every open ticket's kept state equals a full fold of its events.
     The mark for this, `ticket_state_version.unchecked`, is in the store, so a restart in this step checks again, and it is cleared once the build is confirmed kept, so a restart before the helper has acted on `Keep` checks again too.
     Tickets that differ are rebuilt once and checked again; one that still differs fails the check, and the log names it.
     A check that errors fails too.
     The check runs on its own thread with its own store connection, and looks for cancellation before each ticket and each rebuild, and within a rebuild's write transaction.
     Any other deploy starts no check and writes no verification record.
     The helper is unchanged.
   - The deploy that adds the kept state migrates the store, so `yard deploy rollback` refuses after it, as after any migration.
5. Caps return to what they were, and yardd posts the result to the chief: the commit, the time the factory was paused, and any host left out, with those that slept listed apart.
   After an undo, the post is the one for `restored` (below); which hosts were not back, and why, is in yardd's log only, because the store that knew is the one put back.

Yard's own repo (P-11806) is the one whose main `start` picks from, whose clone the units are compared in, and whose read-only token the helpers download with.
`[service] own_repo = "<owner>/<name>"` in `yard.toml` names it.
The key is optional and must name a `[repos]` table, else the load refuses the config.
Unset with one repo served, it is that repo.
Unset with several, `start` refuses and names the key, and `pick` asks for it or `--repo`.
Config load refuses `no_ci` on the repo the key names, since `pick` needs a finished CI run, and does not when the key is unset (code-hosts.md section 4).

- `yard config reload` takes the key with no restart.
  A running deploy keeps the value it started with to its end, over a restart of yardd too: `deploys.own_repo` records it with the deploy.
  An order sent after it ended, to a host left out or after an undo, takes the config's, and the recorded one when the config names none.
  A rollback that starts with none known records none, and then uses the config's.
- `rollback` works without the key, since it fetches nothing.
  With yard's repo known, it compares the units as `start` does.
  With several repos and no key it reads no repo, so it cannot compare them, and refuses until `--units-by-hand`.
- A build from before the key refuses a config that holds it.
  So deploy a build that knows the key first, add the key, then reload; and take the key out before going back to an older build.
  When the saved build's `config check` refuses the config, the deploy fails with that check's words and nothing is changed.

`rollback` takes the build before from `state.json` on yardd's host, so `pick`'s rule on green commits is not asked again.

- A migration ran since when the store's schema is not the one kept in the deploy's record as that deploy started.
  The newest kept deploy must be of the running build.
  With none, for example after a hand upgrade, yardd cannot tell, so it refuses and names the hand steps.
- The copy it names is the first one yardd made between that deploy's start and its end that still has the schema the deploy started with: a retried start copies a store a migration has already changed, and only the newest copies are kept.
  With none from then, it names the newest copy made since that still has that schema.
  yardd opens a copy to see that: its name has only the last migration in name order, so it does not show one that ran out of order.
  A copy that does not read is passed over.
  When neither is in `[service] backup_dir`, the refusal says so.
- In step 3 yardd's helper is asked for `previous`, not `install`.
  A rollback that is undone leaves every host on the newer build.
- After a rollback that was kept, the build before is the one it left, so a second `rollback` goes forward again.
- A left-out host whose own helper keeps another build as the one before must fetch the older one.
  If that commit is no longer among main's last 50, the host stays out, and the chief's post says so.
  The helper's rule is not loosened for a rollback, since it is what keeps yardd from choosing an old build for a host.
  The host comes back with the next deploy that is kept: left out of it too, it is asked for that deploy's commit, which is newer.

`stop` is taken in steps 1 and 2.
From step 3 the hosts' builds change, and the deploy ends by itself, kept or undone on every host.
`stop` is taken again only once yardd has told the chief that it cannot end the deploy by itself (below).

The review worker (D-1354-1, D-1427-1).
`worker:review` is one of a deploy's hosts when it has a live token and review trust is on.
With trust off `yardd` refuses its registration, so it could never come back; a revoked token or old records count for nothing.
It has no helper and gets no order: its services are services of the host it runs on, whose helper stops and starts them with that host's others, so it comes back with that host's build.
It is drained with the rest and waited for, the deploy is kept only once it is connected on the new build, and it is undone everywhere otherwise.
When it counts and is not connected, `start` refuses and names it, as for a lane host that is down, and `status` shows it and its build.
- `--without worker:review` is accepted, under the rules of a lane host left out: the deploy neither waits for it nor is undone for it, even if its services were running when the install began and fail on the new build; it stays refused until it runs `yardd`'s build.
  A failing left-out review service is named as down on its host in the deploy's result post.
  After a yardd restart before that post, it waits up to two minutes for the included workers to reconnect with their helpers' results; a host whose report is unavailable is named as such.
  Reinstall the helper on every host before using the flag: an older helper refuses the new request field.
  A review service that was already down when a host's install began does not undo that install, with or without the flag: `yardd` knows whether the deploy needs it.
- `--without <lane host>` leaves out that host only.
  `yardd` does not know which machine the review worker runs on, so where it runs on the machine left out, both are named.
  If only the lane host is named, the review worker does not come back on the new build and the deploy is undone everywhere, which is safe.
- A review worker that is connected runs its jobs for a lane host left out, so the drain waits for them.

The first build with this.
A build without `yard deploy start` cannot start a deploy, and its workers know neither the `update` call nor the order in a refusal.
So the first build that has the command goes on every host by hand, yardd's and each lane host's (deploy/INSTALL.md, Upgrade), and deploys start from there.
From then on every connected worker knows the call, because yardd serves no worker of another build than its own (section 2).
A build put in by hand is not in `state.json`, so a helper's first `fetch` asks GitHub for the full commit that the installed `yard` is stamped with and records it: an undo then names the build it put back.
On yardd's host a `fetch` that cannot learn or record that commit is refused, so the deploy changes nothing and can be started again.
A host that missed that first build is refused, "upgrade the worker", ignores the order in the refusal, and stays out until it is upgraded by hand.

The builds are made by three jobs of the `yard` workflow, `release-linux`, `release-linux-arm64` and `release-macos`, on push runs on main only.
Each uploads one artifact, `yard-release-linux` (x86-64 Linux), `yard-release-linux-arm64` (64-bit ARM Linux) or `yard-release-macos` (arm64 macOS), holding `yard`, `yardd` and the briefs, stamped with the run's commit and kept for 30 days.
The Linux builds need no newer glibc than the oldest supported host's.
The ARM Linux suite also runs on main; its `an_html_file_runs_in_the_viewer_and_reaches_nothing` browser checks skip missing Chrome binaries because Chrome for Testing does not publish Linux ARM builds.
A failed release job makes the run not green, so its commit cannot be deployed.

The helper, `yard-update`:

- It is a program of root's, with its own small config, also root's, that names the one repo it installs from.
  It is installed once per host, by the script below, and never replaces itself.
- `deploy/install-update-helper.sh` installs it, on both platforms, as one command run with sudo that takes the kind of host (yardd's or a lane host) and the repo (D-1358-1).
  A third kind, `rented`, is for a new rented lane host that has no services yet ([machines.md](../machines.md), "First-time setup").
  It installs only the helper: the program, its folders with owner and mode, its config, and its units or plist.
  The host's users stay with `install-users.sh` and INSTALL.md.
  It can be run again: it never replaces an existing config.
  To an existing one it adds only each of the two review services, `yard-review-runner.service` and `yard-review-worker.service`, whose unit is installed on the host and which `services` lacks (D-1427-1); it keeps every other key and the order of the services there, writes the file by a rename, prints what it added and removes nothing.
  It then says it kept the rest and prints what differs.
  It checks every owner and mode the helper checks, follows no link, and ends by saying whether the helper would accept this host (`yard-update --check`).
- Its config, `/etc/yard-update.json`, names the host platform: `linux` for x86-64 Linux, `linux-arm64` for ARM Linux, or `macos` for ARM macOS.
  A mismatch is refused; existing `linux` configs need no change.
  It says what it changes on this host: the folder for the binaries, the folder for the briefs, and the names of the services to start, in order; they are stopped in the reverse order.
  yardd's host also has the store's path and the socket's, both or neither, and having them is what makes it yardd's host.
  Every path is absolute.
  An unknown or missing key refuses the config with a message that names it, and so does a store or a socket on macOS, because the helper today serves a Mac only as a lane host.
  For a Mac that is yardd's host it is decided and not built that macOS takes both (On a Mac that is yardd's host, below).
  `migrate_minutes` is there and not in `yard.toml` because the helper trusts nothing the yard account can write.
  INSTALL.md shows the config of each kind of host.
- It does not run all the time.
  A request file starts it: a systemd path unit on Linux, launchd's `WatchPaths` on macOS.
  launchd can miss a file written while the helper is exiting, so the one that asks writes the request again while nobody has taken it.
  The file is written by `yard` on yardd's host and by `yard-worker` on a lane host.
  `yard-lane` cannot write it.
- A request names a commit, or asks for the build before this one, and carries a read-only token for the download.
  It names no path, command or address.
- The helper trusts nothing else from the request.
  It asks GitHub itself whether the commit is among main's last 50 and green as above, and whether the artifact came from the `yard` workflow's push run on main at that commit.
  On a `macos` host the commit also needs `check-macos` passed, as above; no host waits for an unfinished one otherwise, and a failed one refuses every host.
  It compares the download's digest with the one GitHub gives.
  Any mismatch changes nothing and is logged.
- It installs binaries and briefs only.
  When a unit, a plist, the helper or its config differs between any host's running build and the commit being deployed, `yard deploy start` says so and refuses, unless `--units-by-hand` says the hand step is done.
  Install the helper on every host before the deploy starts.
  On the Mac, the chief installs a newer helper with `sudo -n /usr/local/sbin/yard-admin helper <full commit>`; a changed plist or any other admin step there is still the owner's.
  yardd compares the two commits in its own clone, over `yard/deploy/systemd`, `yard/deploy/launchd`, `yard/deploy/yard-update.py` and `yard/deploy/install-update-helper.sh`, which writes the config.
  Its own running build stands for every host's, since it serves no worker of another.
  When it does not know its build's commit, it refuses in the same way.

The helper's contract with `yardd` and the worker, all under `/var/lib/yard-update`, which is root's:

| Path | Written by | Holds |
|---|---|---|
| `request/request.json` | `yard` on yardd's host, `yard-worker` on a lane host, who owns `request/` (mode 0700) | One request, put there by rename |
| `builds/<commit>/` | the helper, `builds/` and each build mode 0755, so that yardd's user can run the new `config check` | A fetched and checked build |
| `state.json` | the helper, mode 0644, since the gate below reads it as the services' own users on a Mac, and yardd reads the build before from it for a rollback | The installed build, the one before it, and the step of an install in progress |
| `lock` | the helper, mode 0600 | Nothing: held while a helper runs, so there is one at a time |
| `result.json` | the helper, by rename, mode 0644 | The last result |

- A request is `{"id", "action", "commit", "token"}` for a CI fetch; a release fetch has `{"id", "action", "commit"}` and refuses a token.
  Other actions do not take a token.
  Root's helper config selects `source` as `ci` or `release`; an absent source means `ci`.
  A release fetch uses the configured public repo, finds exactly one published release whose tag resolves to the requested full commit, and verifies its platform archive against `SHA256SUMS` and its staged program's commit.
  Drafts, missing or ambiguous releases or assets, failed network reads, rate limits, unsafe redirects and excessive sizes refuse the fetch before the running build changes.
  The release source sends no token and does not use environment proxies; asset redirects are HTTPS to GitHub's download hosts only.
  This helper capability does not yet make `yard deploy` select or request public releases.
  `install` and `previous` optionally carry `"review_left_out": true` only when `--without worker:review` was named; false and other values are refused.
  The operation keeps it, and a `previous` fallback carries it to the `install`.
  With it, a failing review service does not undo that host's install and its name is reported as down in the existing `reason` field; without it the usual service checks apply.
  `id` is the deploy's id and a counter.
  An unknown or missing field refuses the request.
  The helper opens the file without following links, requires a plain file of the expected owner of at most 64 KB, and deletes it once read, since it holds a token.
  An `id` that `result.json` already names is not run again.
- A CI `fetch` takes `commit` and `token`, and a release `fetch` takes only `commit`; each makes its source's checks and leaves the build in `builds/<commit>/`.
  `install` takes `commit` and the optional `review_left_out`, and refuses one that this helper did not fetch in the last 24 hours.
  `previous` takes `commit` and the optional `review_left_out`, the build yardd wants back: it does nothing when that build is already running, and refuses when `state.json` names another as the one before.
  When the build is already running the result is `installed`, with nothing left to keep or undo.
  A field an action does not take is refused.
- A `previous` refused on a lane host because `state.json` names another build as the one before has a fallback (D-1428-1): the worker has the helper `fetch` the commit yardd named and then `install` it, under the usual checks, with the ids `<id>-fetch` and `<id>-install`.
  If either is refused, or the `previous` was refused for any other reason, the host stays out and takes no jobs, and the chief's post names it with the helper's reason.
  yardd's own host has no fallback: an install there would keep a store the old build may refuse, so a refused `previous` is handled as any refused request there (below).
- A result is `{"id", "action", "commit", "outcome", "reason", "running", "from", "to"}`.
  `outcome` is `working`, `fetched`, `answering`, `installed`, `restored` or `refused`.
  `restored` is written only once the old build's services have started: until then, or when one will not start, it is `working`, with the reason.
  A run at boot, which starts nothing, writes it when the files are back.
  `running` is the build now installed, and `from` and `to` are the times between which the new yardd ran unconfirmed.
- On yardd's host, a new yardd has answered when it reports, on its local socket, the commit just installed.
  The helper sends the line `{"build":true}` and yardd answers `{"build":"<first 12 digits>"}`, with no token and without reading the store.
  A link anywhere in the socket's path is refused, before anything stops.
  A build from before that query cannot answer it, so it cannot be put on yardd's host by the helper: it is restored after two minutes.
- Before it runs a pending migration, yardd creates the file `migrating` beside the store, and removes it when the migrations finish, before it opens its socket.
  With none pending it writes nothing.
  The two minutes do not run while the file is there and the yardd service is up: one that stopped or failed can leave it behind.
  Time in which a migration could have run unseen, from yardd's start to the helper's first look and from its last look to the answer, counts towards `migrate_minutes`.
  So that this time is short, the services listed after yardd start only once it has answered.
  The helper only looks whether the file exists, never reads or follows it, and removes a leftover before it starts a yardd.
- On a lane host, the worker and the runner must stay up for 60 seconds on the new build; if they do not, the helper puts the old build back.
  yardd judges by the worker's connection either way.
- On yardd's host an install, or a `previous`, is not final when yardd answers: its outcome is then `answering`, and the helper keeps the old build and the store's copy ready.
  yardd ends it with one of two more actions, which take no other field: `keep`, once every host is on the new build, or `undo`.
  With neither in 15 minutes, the helper undoes it by itself.
  `previous` works this way too because a rollback is on every host or none, so it must be undoable: it takes its own store copy, and its `undo` puts back the build it replaced and that copy.
  On a lane host both end as `installed` after the 60 seconds.
  The helper stays running while it waits, and refuses any other request in that time.
- A yardd whose store says the deploy is in the yardd or the workers step, and whose `result.json` does not say `installed` or `restored` for that request, is unconfirmed: it only answers, and goes on reading the file.
  An old yardd that was put back starts on `working` and finds `restored` a moment later.
  What it does on each result:
  - `installed`, for the deploy's last request: the build is kept.
  - `restored`, for any request of the deploy, since after a refused `keep` the helper's own undo answers the install: the deploy ends as rolled back, the caps go back, work goes on, and the chief gets one post with the window from `from` to `to`.
    A `from` of null means the new yardd never started, so nothing was lost.
  - `refused`, for the deploy's own `install` or `previous` (D-1353-1, point 3): when the result names that request's id and `running` is this yardd's own build, nothing changed.
    The deploy ends as failed, the caps go back, work goes on, and the chief gets one post with the helper's reason.
    When `running` is another build, or the id is not that request's, yardd stays unconfirmed and tells the chief once.
    For another id it waits until the file has said so for a minute, because a yardd that has just asked still finds the answer to an earlier request.
  - `refused`, for a `keep` or an `undo`: the deploy does not end.
    The helper undoes the install itself after its 15 minutes, and `restored` ends the deploy.
  - Neither `installed` nor `restored` within 20 minutes of yardd's start, whether the file is missing, unreadable, half written, lacks one of the result's fields (null is a value, absent is not) or says something else: yardd installs nothing, tells the chief and stays unconfirmed.
    The yardd that asked for the install did not just start, so it counts from when it first found the deploy unconfirmed.
  - The chief is told once per deploy that it needs them, over restarts too.
    From then on `yard deploy stop` ends the deploy and lets yardd work; it goes on reading the file until then.
    With no chief in the config, the owner is told.
- The helper also runs at boot, before yardd, the worker and the runner.
  An install that `state.json` shows unfinished is undone: the old build goes back, with the store's copy if a new yardd had started on the store.
  So a power cut leaves one whole build.
  This run, `yard-update --boot`, repairs files only and starts and stops nothing, since the services start after it.
  A helper that was stopped without a reboot does the same at its next run, except that a `keep` still in its 15 minutes, or an `undo`, that waits for a build yardd had answered on is done as asked.
  On a Mac, where launchd orders no jobs, the run at boot is an ordinary one, which stops and starts the services itself.
- The services stay down only while an install is unfinished, not whenever the helper failed (D-1358-1):
  - `state.json` shows no install in progress: they start, even if the helper's run failed, for example on a refused config.
    The installed build is whole, so a config mistake must not stop the factory.
    The run logs the error and the next request is refused with it.
  - An install is in progress and its undo does not finish, or `state.json` exists and cannot be read: yardd, the worker and the runner stay down, and a helper whose undo fails for good stops those that did start, because a half-installed build, or an old yardd on a store the new one migrated, can damage data.
    The log says what failed and the one command that retries it, `sudo /usr/local/sbin/yard-update`.
  - No `state.json`: nothing was ever installed, so they start.
- The mechanism is a gate each service checks at every start: `yard-update --gate`, in a systemd drop-in's `ExecStartPre=` and in the shell line of the Mac's plists.
  It reads `state.json` only and takes no lock.
  While the helper itself starts services, in an install or an undo, it first names its own process in the install's record, by the boot's id, its pid and its start time, and the gate lets them start only while that process lives.
  So once a helper was killed, or the host rebooted, the gate is closed again until the undo is done, and a yardd that ends in between does not come back on a half-done install.
  Rejected: asking whether the lock is held, since on a Mac the gate runs as the services' own users, who cannot open it.
  On Linux the services are also ordered after the boot unit, with `After=` only.
  Rejected: `Requires=` on the boot unit, since a helper that finishes an undo and starts yardd would start that unit again while it holds the lock.
- `yardd` decides whether a rollback is allowed (`yard deploy rollback`, above).
  The helper copies the store and does not look inside it.
  It does not put the copy back while a `--direct` command has the store open: after a minute's wait, three times over, it stops with the services down and must be run again.
  An old build put on a migrated store by mistake refuses to start, and the helper then restores the build it replaced.

For the CI source a chief that is wrong or misled can install only code that is already on main and passed CI; for the release source, only a build in a published release of the root-configured repo.
Code outside the selected source keeps the chief's emergency route in its charter, which this does not provide.

`yard.toml` changes are not part of a deploy.
A config the new build refuses is found in step 1, by running the new build's `config check`, and stops the deploy.

Rejected: letting the chief use sudo on the hosts, since a role that reads tickets and web pages would then hold root everywhere.
Rejected: a daemon binary in a folder the deploying account owns (t-1347), which lets anything running as that account choose what the daemons run, and does not help on the boxes.
Rejected: sending the build through the worker's connection, which carries nothing a host executes (section 2).
Rejected: building on each host, where the build runs as the user that jobs run as.

### On a Mac that is yardd's host

Decided (P-12828), not built.
Everything in this section holds there, with these differences; the reasons and the services are in identities.md section 3, "yardd's host (a Mac)", Updates and undo.

- The helper's config takes `store` and `socket` on macOS, both or neither, and the request file is then `yard`'s.
  Paths are spelled `/private/var/...`, since `/var` is a link there and no link is followed.
- `services` starts with `dev.yard.yardd`, then each role's runner, `dev.yard.runner`, `dev.yard.worker` and the review pair.
- To ask `yardd` for its build, the helper checks each folder of the socket's path, enters the last one and connects by the bare name, since macOS has neither `O_PATH` nor `/proc`.
  It then checks that the other end runs as `yard`.
- At boot `yardd` waits at the gate like every other service, until the helper's ordinary run has undone an unfinished install, the store included, and starts them.
  So the gate alone, with no order at boot, keeps a build off a store another build left half migrated.
- One helper serves the Mac as yardd's host and as its own lane host, as on a Linux host with a worker of its own.

## Owner's steps

Not decisions, but only the owner can do them: write the lane user's harness settings at the install, with tool paths under `<state>/*/tools/bin/` where a harness allows tools by path (section 9); turn on lingering for `yard-lane` (`loginctl enable-linger yard-lane`); make each worker's token file (`openssl rand -hex 32` into a file readable only by `yard` on yardd's host and by the lane user on its host); allow the Mac to reach yardd's host's `worker_listen` port in the tailnet's access rules; log the lane user in to each harness on each lane host.
On the Mac: create `yard-worker` and `yard-lane` with sudo (`deploy/macos/install-users.sh`), and write each harness's file credential for `yard-lane` (INSTALL.md section 11).

## Old amendment numbers

The current rules for job caps, wait reasons and test threads are in [capacity](capacity.md).
