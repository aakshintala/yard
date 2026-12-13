# A second repo: what yard needs to carry a large one

Status: proposal, 2026-12-03. Gathers issue #184's findings D15 to D19, #171 and #164 into one design, and adds what they leave out. Items marked UNVERIFIED are claims nobody has checked.

## The problem

Yard has built one repo: its own, a single crate whose check takes a few minutes. It is meant to carry a large Rust workspace that merges about 30 tickets a day, whose check takes tens of minutes, whose tests run under a runner other than libtest, and whose CI runs some jobs on the pull request and others only after merge.

Three things stand in the way:

| Gap | Today |
|---|---|
| Settings a repo must own are global | One check timeout, one check environment, one pool of lanes and build slots; reviews are told to compare against `main`; failed tests are read only from libtest lines (#184) |
| Yard does not know which checks matter | CI counts as green when the checks that exist have passed (#171); main is red on any failing check, including jobs that run only after merge |
| Nobody has done the arithmetic | Whether one host's build slots can carry 30 merges a day, and what each lane's own build directory costs in time and disk |

## 1. Can one host carry the load

Build time a day is tickets × builds per ticket × minutes per build. One build slot gives 1,440 minutes a day.

Measured on the large repo over 7 to 8 days, at about 23 merges a day, by the role that runs its lanes:

| Measure | Value |
|---|---|
| Checks at a job's end, per ticket | Mean 2.8, median 2, 90th percentile 6, most 13 |
| All builds, those inside a job's own session included, per merged PR | About 7 |
| Check time | Two humps, since the repo's check picks its work by changed path: median 2 to 6 minutes, 90th percentile 18 to 35 |
| The build host | 24 cores, 30 GB of memory, about 5 to 7 GB available with 12 lanes running, swap full |

Slots needed at 30 merges a day, `30 × builds × minutes / 1440`:

| Builds per ticket | Mean 5 min | Mean 10 min | Mean 20 min |
|---|---|---|---|
| 3 (the conductor's checks only) | 0.3 | 0.6 | 1.3 |
| 7 (every build) | 0.7 | 1.5 | 2.9 |

What follows:
- On the average day two or three slots carry it. Slot count is not the first limit.
- The tail fills slots: a ticket at the 90th percentile of both is 6 checks of 35 minutes, three and a half hours of one slot. A queue needs room for a few of those at once.
- The host's limit is memory. How many builds may run at once is the host's memory over one build's peak, and nobody has measured the peak (section 6 does). Section 5 admits a build by memory, not by a fixed count alone.
- Disk is the second limit: one build directory of this repo is about 57 GB, and a directory per lane is what holds 950 GB on the host today. Section 3 makes it one per slot.

UNVERIFIED: the mean check time; only the median and the 90th percentile were measured.

## 2. Settings a repo owns

`[repos."<owner>/<name>"]` gains the keys below. Each falls back to the global value, or to the default shown, so a config that sets none behaves as today.

| Key | Default | Use |
|---|---|---|
| `check_timeout_secs` | `[jobs] check_timeout_secs` | The check's timeout for this repo |
| `base_timeout_secs` | `check_timeout_secs` | The base run's own timeout (section 3) |
| `check_env` | `[jobs] check_env` | Environment for this repo's checks; takes the placeholders of section 3 |
| `merge_check` | none | A command run at the merge step, before the merge call, on the pushed head merged with the base branch as fetched then, as a check: under a build slot, with `check_env` and `check_timeout_secs`. A failure is a failed check on the merge with main (contracts.md, the merge step). Yard's repo sets it to `yard/scripts/merge-check.sh`, which fails when two migrations share a version (t-398). When main has commits the PR head never built on (`origin/main` is not an ancestor of the head), the script then runs `cargo clippy --locked --all-targets -- -D warnings` on the merged tree in `yard/`, and in `app/` when the merged tree changes `app/` against main: minutes long, not seconds, and counted under the merge. A clippy failure is run again on main alone; when main fails too, the failure is main's and the check passes, otherwise it fails as above (DECISION-mergerecheck-1, t-626). A pass leaves a receipt keyed by the merged tree, so a retry on the same tree on that host does not run it again (pipeline.md section 5). A merge check takes the next free build slot ahead of builds (worker.md section 6). A repo that sets it merges one ticket at a time, under a merge lock (contracts.md, the merge step; t-473) |
| `migrations` | none | `{ dir = "<path>", version = "YYYYMMDDHHMM" \| "YYYYMMDDHHMMSS" \| "number" }`: the repo's migrations directory and how a version is written. Set, a merge of main renumbers a migration the branch adds that collides with or sorts before main's newest, in the merge commit, recorded as `migration.renumbered` (contracts.md, the merge step; t-542). Unset, nothing is renumbered |
| `failed_test_pattern` | The libtest line, `test <name> ... FAILED` | A regular expression with one capture group, the test's name, matched against each line of a failed check's log, or a list of them for a check that runs more than one test runner: each line is read with the first that matches. A pattern that does not compile or has no group, or an empty list, fails config load. The failed check's rerun, its base run, the flake record and the failed jobs' logs in CI read names with it (`docs/contracts.md`) |
| `running_test_pattern` | libtest's line, `test <name> has been running for over 60 seconds` | A regular expression with one capture group, the test's name, matched against each line of the log of a check killed at `check_timeout_secs`: the tests still running at the kill. A runner that prints no such line names none. A pattern that does not compile, or has no group, fails config load |
| `required_checks` | `[]` | Names of the checks a pushed head must have before CI counts as green (section 4) |
| `main_checks` | `required_checks` | Names of the checks that decide whether main is red (section 4). When both lists are empty, any failed check makes main red, as today |
| `lanes`, `builds` | none | This repo's ceiling on each host, under the host's own cap (section 5) |
| `job_build_dir` | `slot` | Where a job's own builds put their output (section 3) |
| `cache_max_gb` | none | Size at which a slot's build directory is removed (section 3) |
| `build_free_gb` | `0` | Free space the lanes disk must have before a build of this repo starts: one cold build directory's size (section 5) |
| `build_mem_gb` | `0` | Available memory a build of this repo needs before it starts: its measured peak (section 5) |

Briefs gain the placeholder `{{base}}`, filled with the repo's `base_branch`. `briefs/review.md` and `briefs/review-behaviour.md` use it where they name `main`.

### A repo's own briefs

`[repos."<owner>/<name>"] briefs` names a directory, resolved as `[jobs] briefs` is (relative to the config file). For a job of a ticket in that repo, each brief file is read from that directory when it has the file, and from `[jobs] briefs` when it does not, file by file, as `pr_template` wins over `[jobs] templates` (descriptions.md, section 7). A file in the repo's directory that exists but cannot be read fails the job, naming it; only an absent one falls through. Jobs with no ticket repo (activations, stand-up, triage, improve) read `[jobs] briefs` alone. Every file is read when its job's brief is built, so an edit reaches the next job without a restart. Unset, the repo reads `[jobs] briefs` alone.

The shipped `briefs/build.md` and `briefs/fix.md` name no one repo's tools or paths. Yard's own repo keeps its advice (`cargo test <module>`, the one browser test in place of `console/check.sh`) in `deploy/briefs/yard/`, which its deployment names as that repo's `briefs`.

Every word a job is told lives in a brief file, with its variable parts as `{{placeholders}}`. Besides one file per job kind, the runner and the conductor read these sections:

| File | Added to | Placeholders |
|---|---|---|
| `repair.md` | A check repair's brief: the failure and the repair's end form | `{{tests}}`, `{{output}}`, `{{log}}` |
| `resumed.md` | A resumed session's brief, in place of the ticket | `{{news}}` |
| `ending.md` | What a session without the job's environment is told so it can end its job and run a build in a slot (harness.md, section 1); yardd puts it in the order and the supervisor fills it | `{{facts}}`, `{{command}}`, `{{build}}` |
| `existing-work.md` | The brief of a ticket whose work exists on its branch | `{{pr}}`, ` (PR #<n>)` or empty |
| `standup-chair.md`, `standup-read.md` | The stand-up activation's ask, for the chair and for every other role | `{{standup}}`, `{{topic}}` |

Headings and labels that wrap store data (`## Amendments`, `## How to end`, which a resumed brief cuts at, the list of failed tests) stay in code, since parsers key on them.

`yard ticket new` refuses a repo the config does not name, naming the configured repos. The dispatcher logs once, and lists in `yard status`, each open ticket whose repo is not configured.

Rejected: a config file per repo, checked in to that repo. A lane could then change its own check and its own required checks in the diff it is asking to merge.

## 3. Build directories belong to slots, not lanes

A check runs while holding one of the host's build slots, and a slot runs one build at a time. That rule is hard: two build tools in one directory stop on its lock. So a build directory per slot is never used by two builds at once, and it stays warm from one ticket's check to the next.

### The conductor's check runs in the slot's own checkout

A build tool may tie its cache to the path and the file times of the source it built. Cargo does for a workspace's own crates, so a warm directory used from a different worktree may rebuild every one of them. The check therefore does not run in the lane's worktree:

| Item | Rule |
|---|---|
| The slot's checkout | `<worktrees>/.slots/<owner>/<name>/<slot>`, a worktree of the repo's clone that the worker makes once |
| Before a check | The worker checks out the commit to be checked there, detached. Git rewrites only the files that differ from the last checkout, so paths never change and file times change only where content did |
| Its source state | Before the checkout the worker runs `git reset --hard` and `git clean -fdx` there, so tracked files a check changed and files it made do not reach the next commit's check. The build directory is outside the checkout (`{slot_dir}`, under `{cache}`), so the clean does not touch it. A repo whose build writes its cache inside the source tree must move it with `check_env`, or every check is cold. After the checkout the worker reads the head; when it is not the commit asked for, or any step failed, the pass ends as a failed pass and no check runs |
| The check | Runs in that checkout, with `check_env` filled. It checks a commit, which is what the conductor's check already does: the worktree's head, read before the check (contracts.md) |
| The rerun | A failed check's rerun of its failed tests runs in the same slot's checkout, made ready again at the commit the check tested, with `check_env` filled for that slot and what is left of `check_timeout_secs` |
| The base run | After a failed check, the same slot checks out the base branch and runs the check again under `base_timeout_secs`, then is free. No separate base worktree (#184, D17) |

`check_env` values take three placeholders, filled when the build starts:

| Placeholder | Value |
|---|---|
| `{slot}` | The number of the build slot held, from 1 |
| `{cache}` | `<worktrees>/.cache/<owner>/<name>`, a directory the worker makes, on the lanes disk |
| `{slot_dir}` | `{cache}/slot-{slot}`, the slot's own directory, which the worker makes |

A Rust repo sets `check_env = ["CARGO_TARGET_DIR={slot_dir}/target", "CARGO_INCREMENTAL=0"]`. Yard knows nothing about cargo; any build tool with a cache directory uses the same placeholders. `{slot_dir}` is the slot's build directory: the unit of `cache_max_gb`, of the size `yard status` shows (`slot_dir_gb`), and of `build_free_gb`'s "empty or just removed". Anything else a repo puts under `{cache}` is shared by its slots: kept, removed by `yard cache clear`, and outside the per-slot cap.

### Builds inside a job's session take a slot too

A build or fix job runs the narrowest tests for its change, and a merge-repair job runs the full check, inside its own session. On the large repo those are most of the builds and most of the disk. Until S3 these jobs held a slot for their whole session, idle while the model thought. A slot is a build, not a session: build and fix jobs take no build slot, and each `yard slot run` takes one for its command alone, with its own promise of `build_mem_gb` and `build_free_gb`.

| Rule | Detail |
|---|---|
| The command | `yard slot run -- <command>`, on the job's PATH. It waits for a build slot on the job's host, runs the command in the job's worktree with the repo's `check_env` filled for that slot, and frees the slot when the command ends, when the caller dies, or after `check_timeout_secs`. The command runs in its own process group under the runner. Before the slot is freed in the last two cases, the runner kills the group, waits, with no time limit, until no process of it is left, and only then releases the slot, so no build outlives its hold on the directory. The same holds for a conductor check that times out. The command reads the caller's stdin. A slot is given only once its hold is stored: if the write fails, the take waits and tries again, and no command starts on a hold a restart could not find. The hold is stored with its claim deadline, so a restart of yardd keeps the slot, its number and its promises, and a slot no guard claimed within a minute is given back after the restart as before. The guard claims the slot before it makes or removes the slot's directory, so the hold is the guard's through that work. Past its end (the check timeout and ten minutes), or past its claim deadline with no claim, a hold is dropped at a restart unless its guard still runs, in which case it is kept for ten minutes more and, if it was unclaimed, as claimed with no deadline. On a host yardd runs, yardd finds the guard by its pid and by its files; on a worker host the worker's `register` names the keys of the guards it finds running, which its runner lists: each guard writes a file named by its key, holding its pid and then its command's group, under `<worktrees>/.guards`, where only the runner's user can enter, and a runner also finds a guard by the `yard slot-guard <key>` command line, from `/proc` or, on a host with none (a Mac), from `ps`, for one started before the files. A guard that cannot write its file, or find the worktrees root, frees its slot and runs nothing; a file the runner cannot read counts as a running guard. A `register` that names no guards at all, as an older worker's, or one whose runner could not list its guard directory or the processes, means yardd cannot tell, so it drops no hold of that host. The guard records the command's process group with yardd as soon as the command runs, within thirty seconds; when yardd does not take it, the guard kills the group, frees the slot and fails the build, since a group no hold names could outlive a guard that dies. The guard frees the slot with the lane's token even after an owner's stop revoked it, retrying until yardd answers |
| The briefs | Every brief that tells a job to build or test tells it to do so through `yard slot run`. A repo that already wraps its build tool to take a slot points the wrapper at `yard slot run` |
| Its build directory | The repo's `job_build_dir`: `slot` (default) uses the slot's directory through `check_env`, every entry filled; `worktree` leaves the build in the lane's worktree and only takes the slot, setting every `check_env` entry that uses no placeholder and leaving out those that use `{slot}`, `{cache}` or `{slot_dir}`. A check always fills every entry |
| Without it | A job that runs its build tool directly still works, in its worktree, outside the cap. `yard slot run` is the fast path, not a fence. Yard cannot see a build it did not start. What shows an ignored brief is indirect: `job_builds` near zero for a repo whose jobs must build, and lane worktrees that hold build output (`worktree_build_gb`, section 6) under `job_build_dir = "slot"` |

A job's build runs from the lane's worktree, a different path each ticket, so with `slot` it may rebuild the workspace's own crates every time while keeping its dependencies warm. With `worktree` it is warm after the first build and costs a build directory per lane. Which is cheaper depends on the repo, so it is a key, and S0 measures it before the default is trusted.

### Keeping the directories small

| Rule | Detail |
|---|---|
| Size cap | `cache_max_gb` per repo (default none). Before a build, a `{slot_dir}` over the cap is removed and that build is cold. A directory gathers what every branch built in it, so without a cap it only grows |
| Idle worktrees | A ticket's worktree keeps its own `target/` between jobs. yardd deletes it, keeping the worktree and branch, when the ticket closes (a closed ticket whose worktree was kept, as a return keeps it, included), and 24 hours after it parks or is stopped. A close request that parked and was cancelled by an unpark is no close. The 24 hours is fixed, not a setting; an unpark within the day keeps the build. Only a directory named `target` that holds cargo's `CACHEDIR.TAG` is deleted, never while a job runs, and each clear is recorded as `build.cleared` (`bytes`, `why`) (t-435, D-435-1) |
| By hand | `yard cache clear --repo <r> [--host <h>]` removes the repo's whole `{cache}` on that host, and is refused while a build of the repo runs there. On a worker host the worker's runner removes it, while yardd lets no build of the repo take a slot |
| Shown | `yard status` reports free space on each guarded disk (section 5) and each `{slot_dir}`'s size, read from the worker's runner on a worker host |

Rejected: one shared build directory per repo. Two builds at once would wait on its lock, which makes every extra slot worthless. Rejected: a build directory per lane, kept warm, as the only choice. With a dozen lanes it is a dozen copies of the largest thing on the disk.

UNVERIFIED, each measured by S0 on the large repo before S3 is built:
- That a check in the slot's checkout, after a checkout of another branch, recompiles only what differs.
- What a job's build costs from a new worktree path against a warm slot directory: everything, or the workspace's own crates only.
- That a reused directory gives the same result as a clean build. CI on the pushed head is the clean build: a check that passes locally and fails the same test in CI with no flake record counts as `cache_suspect` on the System tab, and the first one is investigated before the count is trusted.

## 4. Which checks count

| Question | Rule |
|---|---|
| When is a pushed head's CI green | Every name in `required_checks` is present and passed, and no check on the head is pending or failed. With an empty list, as today: the checks that exist have all passed, and there is at least one |
| At the merge step | The checks are read and judged again; a pending one waits and a failed one goes to the rerun path (#171) |
| When is main red | A check named in `main_checks` failed on main's head. A check that is still running is not red (#164). A failed check outside the list is not red. With `main_checks` empty, which needs `required_checks` empty too, any failed check on main's head is red, as today |
| A red check outside a `main_checks` that names at least one | One `alert` to flywheel per check name per day, naming the run. Main is not held |
| What a red main holds | Every merge but a `fixes_main` ticket's (order.md section 4), while `red_main_holds_merges` is `true`, the default. With `red_main_holds_merges = false` a red main holds no merge; it is red still, so its alert, the `main_red` wait and its fix's place first in the order stay (order.md, Amendment 2026-12-12). The key changes with `yard config reload` |

A repo that runs only some jobs on the pull request and the rest after merge lists the pull-request jobs in both keys. Its after-merge jobs then alert a role and do not stop the factory; a role that judges one serious pauses launching itself.

`yard doctor` (issue #178) compares `required_checks` with the base branch's ruleset and reports names in one and not the other. It does not change either.

Rejected: reading the required checks from the ruleset alone. A repo may require fewer checks than it wants yard to wait for, and the ruleset says nothing about which checks make main red.

## 5. Sharing a host between repos, and guarding it

| Cap | Where set | Meaning |
|---|---|---|
| Host | `[hosts.<name>] lanes`, `builds`, `jobs`; the worker's `capacity` (`lanes`, `builds`, `jobs`); any role through `yard caps --lanes`, `--builds`, `--jobs` | Everything on the host. `jobs` counts model jobs running at once, beside the lanes; with none set it is the lane cap (worker.md section 6a) |
| Repo on a host | `[repos.<name>] lanes`, `builds` | This repo's most on any one host. A repo with no value may use the whole host |

The dispatcher places a ticket only when both the host's cap and the repo's have room. A small repo sharing a host with a large one sets nothing; the large one's ceiling is what keeps a slot free for the small one.

`yard caps --host <h> --lanes <n> --builds <n> --jobs <n>` changes a host's caps while the service runs (#184, D25); any role or admin raises or lowers them. A cap never takes effect above the host's ceiling: its worker's `capacity`, or for a host that runs in process its `[hosts.<name>] lanes`, `builds` and `jobs` (for jobs, `capacity.jobs`, else `capacity.lanes`; in process, `jobs`, else `lanes`: worker.md section 6a). `yard caps` prints the effective cap beside the one asked for when they differ (identities.md ticket 17).

Guards stop a full host from taking more work. The worker reports the numbers in each heartbeat:

| Guard | Config, in `worker.toml` | Effect past the limit |
|---|---|---|
| Free space on each disk a build writes to | `[[disks]]` entries of `path` and `min_free_gb`. Default: the lanes disk at 20. A host whose build tool keeps its registry, compiler cache or logs on another disk lists that disk too | The host is offered no new ticket and starts no build; running work goes on |
| Free space before a launch | `clear_below_gb` (default 30), beside `min_free_gb`. Below the higher of the two on the lanes disk, yardd clears `target/` of the host's worktrees with no job running each tick before its launches, so a host its disk guard holds still clears, and again before each build takes its slot: closed tickets first, then parked, then live lanes waiting on CI or review; within each, the earliest last job end first. It stops once free space is back above the higher of the two (t-435, D-435-1; D-438-2). A `clear_below_gb` under the lanes disk's `min_free_gb` loads but has no effect, and `yard doctor` says so (a worker's `worker.toml` with `--worker <file>`, run on that host) | The free-space guard then decides as before: below `min_free_gb` the host is held and `host:<name>:disk` alerts; otherwise the job launches. No new alert |
| Available memory | `min_avail_mem_pct` (default 10): the memory the system says a new process can have, not free memory: `MemAvailable` on Linux; on macOS the free, inactive and speculative pages of `vm_stat` times the page size (D-180-1). A host that caches files shows no free memory while builds still fit | The same |
| Memory pressure, Linux only | `max_mem_pressure` (default none): the 60-second `some` average from `/proc/pressure/memory`. It rises before available memory runs out | The same |
| CPU pressure, Linux only | `max_cpu_pressure` (default none): the 10-second `some` average from `/proc/pressure/cpu`, rounded up, carried as `cpu_pressure`. A macOS host has no reading and the guard never fires (Amendment 2026-12-12) | The same, as `host:<name>:cpu`. Separately from the ceiling, a host that has a reading waits until 30 seconds after the last build started on it, set or not (below) |
| Threads per check | `build_threads` (default none), in `worker.toml` and `[hosts.<name>]`: each check's `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` unless `check_env` names them; unset, the division below holds (Amendment 2026-12-12) | Not a guard: no limit |

Each is a wait condition, `host:<name>:disk`, `host:<name>:memory` or `host:<name>:cpu` (parks.md section 1), so one alert goes to switchyard and nothing parks. A condition opens when the first pass waits on it: a ready ticket would have been placed on the host, or a placed ticket's start or build is held. It counts the tickets placed on the host that it holds, as `host:<name>` does, and closes when the host is back within the limit. A host past a limit with nothing waiting opens no record; its state shows on System and in `yard status` from its reading (D-180-1).

A worker sends its first reading as it connects, and yardd forgets the last one each time it registers. Until the first one arrives the host is offered no ticket and starts no build, and no condition opens (D-180-1).

A host that runs in process has no worker: yardd reads its disks and memory itself each tick, with the same defaults (the lanes disk, `worktrees`, at 20 GB; 10% available memory). Such a host takes the same keys from `[hosts.<name>]`: `[[hosts.<name>.disks]]`, `min_avail_mem_pct`, `max_mem_pressure`, `max_cpu_pressure`, `build_threads` and `clear_below_gb` (D-180-1).

A floor read when a ticket is placed does not stop three link steps peaking together. So a build is admitted by what it needs, each time one starts:

| Rule | Detail |
|---|---|
| Memory | Each running build holds a promise of `build_mem_gb`. A new build starts only while available memory, minus what the running builds may still grow by (each one's promise less the memory it uses now, never below zero), is at least its own `build_mem_gb` plus the floor. The read, the test and the new promise happen under one lock in yardd's build slots for the host, against the host's latest reading, so two builds cannot pass on one reading. Until S6 records a build's own memory, a running build's whole promise counts. The promise is dropped when the build ends. A build that does not fit waits for its slot as if none were free |
| Disk | The same, with `build_free_gb` on the lanes disk, promised only to a build whose `{slot_dir}` is empty or was just removed by the cap: a warm directory already holds its space |
| Setting them | Section 6 reports each repo's peak memory per build and its build directory's size; the role that owns the host sets the two keys from those. Until they are set, `builds` alone bounds the host, as today |

A check's thread count is its share of the host, unless the host sets `build_threads` (Amendment 2026-12-12), which each check then gets in its place. With a `builds` cap set, the runner gives each check `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` of the host's logical cores over its `builds` cap in effect as the check starts (the one placement uses), rounded down and at least 1, unless `check_env` names them: 24 cores over 5 builds gives 4. An entry naming the variable, a bare inherit entry included, wins over the computed value. `worker.toml` gains `check_env`, appended after the repo's, so a small host can set them for itself: an entry `NAME=value` sets the variable, and as it comes later it overrides the repo's. `yard doctor` warns when a host's `builds` times a `*_JOBS` value in `check_env` passes the host's cores; a computed value cannot, so it never warns. This covers the conductor's checks only: `yard slot run` inside a job keeps the job's environment.

## 6. What to measure

`GET /api/system` gains, per repo and host, over the last 7 days:

| Field | Meaning |
|---|---|
| `checks_per_ticket` | Local checks per merged ticket: mean and 90th percentile |
| `check_minutes` | Median and 90th percentile time of a check, and of a base run |
| `slot_busy_pct` | Share of the time the host's build slots were held |
| `slot_wait_minutes` | Median and 90th percentile time a check waited for a slot |
| `build_peak_mem_gb` | Median and most memory one build used, from the build's process group |
| `slot_dir_gb` | Each slot directory's size |
| `cache_suspect` | Section 3's count |
| `job_builds` | Builds jobs ran through `yard slot run`, and their slot minutes, so section 1's arithmetic can count them |
| `worktree_build_gb` | Size of build output inside lane worktrees, measured by the worker when a job ends, for repos whose `job_build_dir` is `slot` |

`slot_busy_pct` above 80 with `slot_wait_minutes` rising is the sign the host is the limit, and section 1's table says what one more slot or a shorter check buys.

## Not in this document

Choosing a model by quota. Lanes on the large repo are paced by quota across several providers: a reading per provider when a job is placed, a floor per provider, the next model on the ladder when one has no headroom, and "no reading" treated as unknown, not as empty. Spec 4.4 says the conductor does this; it is not built. It gets its own design.

## Contract changes

| Where | Change |
|---|---|
| contracts.md Config | The `[repos.<name>]` keys of section 2; `worker.toml` `[[disks]]`, `min_avail_mem_pct`, `max_mem_pressure`, `check_env`; the same guard keys in `[hosts.<name>]` for a host that runs in process |
| contracts.md Conductor | CI is green by section 4's rule; the merge step judges the checks again |
| contracts.md Service | Main is red by `main_checks`; the two host guards as wait conditions; `yard caps`; `yard cache clear` |
| contracts.md Events, `check.started` | Adds `slot` |
| worker.md section 2, `heartbeat` | Adds `gauges`: `disks[]` (`path`, `free_gb`, `min_free_gb`, `lanes`, `unreadable`), `memory` (`total_mb`, `avail_mb`), `mem_pressure`, and the floors `min_avail_mem_pct` and `max_mem_pressure` |
| spec.md 4.4 | "Builds and checks take a slot ..." gains: a build's directory belongs to its slot, and the conductor's check runs in the slot's own checkout |

## Tickets

Each is filed by the coordinator. S1 and S2 take the place of #184's D15, D16, D18 and D19; S3 takes D17; S5 takes D25. S0 comes first: S3's defaults wait on its numbers. #171 and #164 stand as filed and S4 depends on them.

### S0. Measure a reused build directory on the large repo

No code. Run by the role that owns the build host, on that host.

Done when:
- [ ] A report on the ticket gives, for the large repo: a cold check's time and build directory size; the time of a second check in the same checkout after checking out a branch that changes one leaf crate, and one that changes a shared crate; the time of the same build from a second worktree path against the first's warm directory, with which crates rebuilt; and one build's peak memory.
- [ ] The report says which `job_build_dir` is cheaper for that repo, and proposes its `build_mem_gb`, `build_free_gb` and `cache_max_gb`.

### S1. Per-repo check settings

Done when:
- [ ] `[repos.<name>]` takes `check_timeout_secs`, `base_timeout_secs`, `check_env` and `failed_test_pattern` with the fallbacks of section 2; a bad pattern fails config load.
- [ ] `{{base}}` is filled in every brief and both review briefs use it.
- [ ] Tests: a repo with `check_timeout_secs = 5400` loads and its check gets that timeout; a review for a repo with `base_branch = "develop"` names `origin/develop`; a pattern for another runner's failure line names the failed test; a list of patterns reads each runner's line, and an empty list fails config load.

### S2. A ticket's repo must be configured

Done when:
- [ ] `yard ticket new --repo` refuses an unconfigured repo; the dispatcher logs each skipped ticket once and `yard status` lists them.
- [ ] Tests: both.

### S3. Build directories and checkouts per slot

Depends on: S0, S1.

Done when:
- [ ] A check is given its slot's number and runs in the slot's checkout at the commit to be checked; `{slot}` and `{cache}` are filled in `check_env`; `check.started` carries `slot`.
- [ ] The base run happens in the same slot's checkout under `base_timeout_secs`.
- [ ] `yard slot run -- <command>` takes a slot on the caller's host with the lane's token, fills `check_env` by `job_build_dir`, and frees the slot at exit, at timeout and when the caller dies, in the last two only after its process group is killed and gone; the build, fix and merge briefs name it.
- [ ] Before each check the slot's checkout is reset and cleaned, then checked out, and its head is verified.
- [ ] A slot directory over `cache_max_gb` is removed before the next build in it; `yard cache clear` exists and is refused while a build of that repo runs on that host; `yard status` shows each guarded disk's free space and each slot directory's size.
- [ ] Tests on the fake runner: two checks at once get different slots and a later check reuses one, in the same checkout path; a failed check's base run uses the same slot; `yard slot run` waits while every slot is held; when its caller is killed, no process of its group is alive at the moment the slot is given to the next build; a check that left an untracked file and a changed tracked file does not show either to the next check, and the build directory survives the clean; a directory over the cap is removed.

### S4. Required checks and main's checks

Depends on: #171, #164.

Done when:
- [ ] `required_checks` and `main_checks` follow section 4; with both empty, any failed check on main is red, as today, with the alert for a red check outside `main_checks`.
- [ ] Tests in `position.rs` and the dispatcher: a head with one passed check and a required one missing waits; main with a failed check outside `main_checks` is not red and raises one alert; one inside it is red; with no repo settings, a failed check on main is red.

### S5. Caps per repo and at run time; host guards

Depends on: parks.md P2 for the wait conditions.

Done when:
- [ ] `[repos.<name>] lanes` and `builds` hold per host; `yard caps` changes a host's caps with no restart.
- [ ] The worker's heartbeat carries each guarded disk's free space, available memory and, on Linux, memory pressure; past a limit the host is offered no ticket and starts no build, as a wait condition.
- [ ] A build starts only while the host has `build_mem_gb` plus the floor available and `build_free_gb` free on the lanes disk; otherwise it waits for its slot. Admission reserves the build's need under one lock until it ends.
- [ ] `worker.toml` `check_env` is appended to the repo's.
- [ ] Tests on fakes: a repo at its ceiling leaves a host slot for another repo; a host whose disk is below its floor gets no placement and one alert, and placement resumes when space returns; a host with free memory 0 and available memory above the floor still takes work; a build needing more memory than is available waits and starts when it is; two builds admitted at the same moment against memory that fits one start one and hold the other.

### S6. Check and slot measures

Depends on: S3.

Done when:
- [ ] The worker records each build's peak memory.
- [ ] `GET /api/system` returns the fields of section 6 per repo and host, and the System tab shows them.
- [ ] Test: a store with known checks and slot holds gives the expected figures.

## Amendment 2026-12-12: builds start on measured headroom

### Why

Section 5's `builds` cap is a count set by hand from what builds cost when it was set. On 12-11 a shared Linux host's yard builds went from 2 to 3, and another repo's session-timing tests timed out once the load passed 20, with 19 GB still available. The memory rules never fired. A count tracks only the work it was tuned for, and each change in what runs (another repo, a release, a repo moving to yard) means tuning it again.

### The rule

| Part | Rule |
|---|---|
| CPU pressure guard | A new guard, Linux only: `max_cpu_pressure` (default none), the ceiling on the 10-second `some` average of `/proc/pressure/cpu`, rounded up. The heartbeat carries `cpu_pressure`. Past the ceiling the host takes no new ticket and starts no build; running work goes on. It is a wait condition, `host:<name>:cpu`, as the memory guards are, and a host that runs in process takes the key from `[hosts.<name>]` |
| One start at a time | After a build starts on a host that reads its CPU pressure (Linux), with `max_cpu_pressure` set or not, the next build on that host waits 30 seconds, so the reading it is admitted on includes the last start. A check starts as its slot is taken; a `yard slot run` when its guard claims the slot, and no other build is given a slot while one waits to be claimed. A restart of yardd keeps the time of the last start of a build still holding a slot. A macOS host has no reading, so no spacing |
| Caps | `lanes` and `builds` stay as safety limits. With `max_cpu_pressure` set, the role that owns the host sets them above what the guards allow, and the guards set the pace. Repo caps are unchanged |
| Threads | Section 5 gives a check the host's cores over its `builds` cap, which starves each check once the cap is a high safety limit. A new host key, `build_threads`, when set, is what each check gets as `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS`, unless `check_env` names them. Unset, section 5's division stands |
| Setting the ceiling | The role that owns the host sets `max_cpu_pressure` below the pressure at which its most load-sensitive check starts failing, from a measured failure or a step test: with builds queued, raise the starts one at a time and read `cpu_pressure` when that check first fails. Section 6 gains `cpu_pressure`, median and 90th percentile per host |
| macOS | There is no pressure file, so a macOS host's `builds` cap still sets its pace |

A configured count then changes only when a host's hardware does, not when the work it runs changes.

### Rejected

Kernel CPU weights between repos (control groups): they decide which work slows down, not whether the host is overloaded, and they stop no build from running the host out of memory. Revisit if one repo's builds need protecting from another's on a shared host. Load average as the Linux signal: it counts tasks waiting on disk and averages over a minute; CPU pressure measures the time runnable work waited for a CPU.

### S7. Builds start on measured headroom

Depends on: S5.

Done when:
- [ ] `max_cpu_pressure` and `build_threads` load from `worker.toml` and `[hosts.<name>]`, default none, and reload.
- [ ] On Linux the heartbeat carries `cpu_pressure` from `/proc/pressure/cpu`; on macOS it carries none and the guard never fires.
- [ ] Past the ceiling the host is offered no ticket and starts no build, as the wait condition `host:<name>:cpu`; back within it, placement and starts resume (tests on a fake reading).
- [ ] A second build on a host waits until 30 seconds after the first started (test on the fake clock).
- [ ] With `build_threads` set, a check gets it as `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` unless `check_env` names them; unset, the section 5 division holds (tests).
- [ ] `GET /api/system` gives `cpu_pressure` median and 90th percentile per host, and `yard status` shows a host held by it.
- [ ] Section 5's guard table and contracts.md Configuration name the two keys.
