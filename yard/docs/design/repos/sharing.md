## 4. Which checks count

| Question | Rule |
|---|---|
| When is a pushed head's CI green | Every name in `required_checks` is present and passed, and no check on the head is pending or failed. With an empty list: the checks that exist have all passed, and there is at least one; `no_ci` lets there be none (code-hosts.md section 4). For a repo with `ci_verdict`, `yard/ci` decides instead: green on `success`, red on `failure`, pending while it has no verdict (ci-throughput.md section 1, What yard reads as green) |
| At the merge step | The checks are read and judged again; a pending one waits and a failed one goes to the rerun path (#171). With `ci_verdict`, the verdict is decided again against main's failing tests then |
| When is main red | A check named in `main_checks` failed on main's head, once every push workflow run on that commit has finished (order.md section 4, Which run decides main). A check that is still running is not red (#164), and nor is anything read while a push run on the head is queued, waiting or running. A failed check outside the list is not red. With `main_checks` empty, which needs `required_checks` empty too, any failed check on main's head is red |
| A red check outside a `main_checks` that names at least one | One `alert` to the repo's role (`[alerts] check_outside_main`, console-api.md) per check name per day, naming the commit and run. It reads the newest finished push run for each workflow on the base branch among the most recent 10 pages, skipping cancelled runs and newer runs still waiting or running; a cancelled run gives no result. Failures with no known Actions run are read on the head once no push run there is unfinished, even with no Actions runs; their alert names the commit, not a run. Main's colour and merge holds remain based on the head |
| What a red main holds | Every merge but a `fixes_main` ticket's (order.md section 4), while `red_main_holds_merges` is `true`, the default. With `red_main_holds_merges = false` a red main holds no merge; it is red still, so its alert, the `main_red` wait and its fix's place first in the order stay (order.md section 4 (Whether a red main holds merges)). The key changes with `yard config reload` |
| How long a red main's fix waits for a runner | `fix_cancel_after_secs`, default 60: once one of a `fixes_main` ticket's required checks has been queued that long on its head while main is red, yard cancels other tickets' runs to free runners (ci-throughput.md section 6; order.md section 4) |
| Which runs it may cancel | `fix_cancel_max_fraction`, default 0.5: none that has run past that fraction of its workflow's median duration (the median of the workflow's last successful runs), none whose workflow has no median, none of another `fixes_main` ticket and none that is not a ticket's. Both keys change with `yard config reload` |

A repo that runs only some jobs on the pull request and the rest after merge lists the pull-request jobs in both keys.
Its after-merge jobs then alert a role and do not stop the factory; a role that judges one serious pauses launching itself.

`yard doctor` (issue #178) compares `required_checks` with the base branch's ruleset and reports names in one and not the other.
It does not change either.

## 5. Sharing a host between repos, and guarding it

| Cap | Where set | Meaning |
|---|---|---|
| Host | `[hosts.<name>] lanes`, `builds`, `jobs`; the worker's `capacity` (`lanes`, `builds`, `jobs`); any role through `yard caps --lanes`, `--builds`, `--jobs` | Everything on the host. `jobs` counts model jobs running at once, beside the lanes; with none set it is the lane cap (worker.md section 6a) |
| Waiting on checks without a lane | `[hosts.<name>] ci_released`; default half the host's lane cap in effect, rounded down, 0 for none | The host's tickets that wait on GitHub's checks and count for no lane, no repo's `lanes` and no hold. One that goes on to work counts again at once, over all three if need be (worker.md section 6a) |
| Repo on a host | `[repos.<name>] lanes`, `builds` | This repo's most on any one host. A repo with no value may use the whole host |
| Lanes held for a repo | `[hosts.<name>] reserve`; any role through `yard caps --reserve` | This repo's least on the host, while it has a ticket waiting (below) |

The dispatcher places a ticket only when both the host's cap and the repo's have room.
A small repo sharing a host with a large one sets nothing; the large one's ceiling is what keeps a slot free for the small one.

### Lanes held for a repo

A ceiling keeps one repo from taking a whole host; it does not keep a lane for the other.
`[hosts.<name>] reserve = { "<owner/repo>" = <n> }` holds n of the host's lanes for that repo (t-1149, D-reserve).
The holds on a host sum to at most its `lanes`, and each names a configured repo; a config that breaks either is refused at load.

A hold is a floor that lends.
Each tick the dispatcher notes the repos with a ticket waiting for a lane that could start: not stopped, held or blocked, its repo not paused, and not a new ticket held by its repo's open pull requests (order.md section 3).
A ticket held by a host or placed on one waits for that host, unless its repo's `host_for_label` bars it there; a marked one waits for the marked host if it could be placed there; any other waits for each host it could start on: one that is connected and serves its repo, of a kind its `host_for_label` allows, that no host mark bars it from, that can run a step of every entry of its pipeline, and where its repo is under its own `lanes` ceiling.
A hold counts on a host only for a ticket that waits for it, and a hold above the repo's ceiling holds no more than the ceiling.
So a host's held lane goes to another repo when the holding repo's waiting tickets cannot start on that host.
A hold counts only while its repo has such a ticket.
Then it holds what of its n the repo's tickets on the host do not already take, and admission refuses another repo's ticket when the lanes in use plus the lanes held for the others reach the host's cap, with the wait reason `lane_cap` and the detail "held for other repos' waiting tickets".
A ticket waiting on GitHub's checks without a lane takes none of its repo's hold; it counts again when it goes on to work, past another repo's hold if need be, and nothing is stopped for that.
Placement counts the held lanes as taken.
While the repo has no such ticket its held lanes go to any repo's ticket.

Nothing is stopped for a hold: a lane lent out stays with the ticket that took it until that ticket gives it up, and the holding repo takes the next lane that frees on the host ahead of every other repo.
ci-throughput.md's eviction rules are unchanged.
A close and the fix for a red main that may pass the cap (order.md section 4) pass a hold too.
The waiting repos are read once a tick, so a ticket that arrives between ticks is held for from the next.

`yard caps --host <h> --reserve <owner/repo>=<n>` changes one hold while the service runs, in place of the config's for that repo; 0 holds none.
It is refused when the holds would sum past the host's lanes, as is a `--lanes` lowered below the holds.
A changed hold is kept in the store's `lane_reserves`.
`yard status` shows each host's holds with the lanes held and the lanes the repo's tickets use there (`reserve[]` of `repo`, `held`, `used`, and the text line `reserve: <repo> uses <used> of <held> held`).

`yard caps --host <h> --lanes <n> --builds <n> --jobs <n>` changes a host's caps while the service runs (#184, D25); any role or admin raises or lowers them.
A cap never takes effect above the host's ceiling: its worker's `capacity`, or for a host that runs in process its `[hosts.<name>] lanes`, `builds` and `jobs` (for jobs, `capacity.jobs`, else `capacity.lanes`; in process, `jobs`, else `lanes`: worker.md section 6a).
`yard caps` prints the effective cap beside the one asked for when they differ.

Guards stop a full host from taking more work.
The worker reports the numbers in each heartbeat.
To keep room for a repo's check before it starts, set the host's `min_free_gb` and `clear_below_gb` and the repo's `build_free_gb` for its needs.
If the check nevertheless refuses to start, its own refusal stops the ticket rather than waiting for room (pipeline.md, A check that could not run): the refusal supplies no room figure yard can wait on.

| Guard | Config, in `worker.toml` | Effect past the limit |
|---|---|---|
| Free space on each disk a build writes to | `[[disks]]` entries of `path` and `min_free_gb`. Default: the lanes disk at 20. A host whose build tool keeps its registry, compiler cache or logs on another disk lists that disk too | The host is offered no new ticket and starts no build; running work goes on |
| Free space before a launch | `clear_below_gb` (default 30), beside `min_free_gb`; set in `[hosts.<name>]` in `yard.toml`, it is the threshold of a host with a worker too, in place of the worker's reading (yardd applies it to each heartbeat, so a reload takes it at the next one; a host without the key keeps the worker's). Below the higher of the two on the lanes disk, yardd clears `target/` of the host's worktrees with no job running each tick before its launches, so a host its disk guard holds still clears, and again before each build takes its slot: closed tickets first, then parked, then live lanes waiting on CI or review; within each, the earliest last job end first. It stops once free space is back above the higher of the two. A `clear_below_gb` under the lanes disk's `min_free_gb` loads but has no effect, and `yard doctor` says so (for a host in process, against its `[[hosts.<name>.disks]]` lanes floor or the default 20 GB; for a worker's host, yardd checks the value in effect, `yard.toml`'s if set else the worker's reading, against the lanes floor the worker reported in its last reading, and says `not checked` when yardd holds no reading or its status is unavailable, substituting no other floor; a worker's `worker.toml` with `--worker <file>`, run on that host, checks the file's value). `yard worker` also warns at startup, in the same words, when its `worker.toml` sets `clear_below_gb` under `min_free_gb` | The free-space guard then decides as before: below `min_free_gb` the host is held and `host:<name>:disk` alerts; otherwise the job launches. No new alert |
| Available memory | `min_avail_mem_pct` (default 10): the memory the system says a new process can have, not free memory: `MemAvailable` on Linux; on macOS the free, inactive and speculative pages of `vm_stat` times the page size. A host that caches files shows no free memory while builds still fit | The same |
| Memory pressure, Linux only | `max_mem_pressure` (default none): the 60-second `some` average from `/proc/pressure/memory`. It rises before available memory runs out | The same |
| CPU pressure, Linux only | `max_cpu_pressure` (default none): the 10-second `some` average from `/proc/pressure/cpu`, rounded up. A macOS host has no pressure file, so its heartbeat carries no reading and the guard never fires (below) | The same. Separately from the ceiling, a host that has a reading waits until 30 seconds after the last build started on it, ceiling set or not (below) |
| Threads per check | `build_threads` (default none), in `worker.toml` and `[hosts.<name>]`: each check's `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` unless `check_env` names them; unset, the division below holds | Not a guard: no limit |

Each is a wait condition, `host:<name>:disk`, `host:<name>:memory` or `host:<name>:cpu` (parks.md section 1), so one alert goes to the role `[alerts] host` names and nothing parks.
A condition opens when the first pass waits on it: a ready ticket would have been placed on the host, or a placed ticket's start or build is held.
It counts the tickets placed on the host that it holds, as `host:<name>` does, and closes when the host is back within the limit.
A host past a limit with nothing waiting opens no record; its state shows on System and in `yard status` from its reading.

The disk condition also opens while a build waits because actual free space on the lanes disk is below its repo's nonzero `build_free_gb` plus the disk's `min_free_gb`.
It names the repo, actual free space and required total; promises to other running builds are not subtracted for this alert, so a wait caused only by promises opens none.
This repo-specific shortage does not stop other tickets being placed on the host.
Other slot holds do not reset a continuing shortage; on restart the open condition keeps its age until the ticket's next pass establishes its wait.
The condition closes when no build is held for such a shortage and the host is within its floor; a host below its own floor keeps the existing guard message.

A worker sends its first reading as it connects, and yardd forgets the last one each time it registers.
Until the first one arrives the host is offered no ticket and starts no build, and no condition opens.

A host that runs in process has no worker: yardd reads its disks and memory itself each tick, with the same defaults (the lanes disk, `worktrees`, at 20 GB; 10% available memory).
Such a host takes the same keys from `[hosts.<name>]`: `[[hosts.<name>.disks]]`, `min_avail_mem_pct`, `max_mem_pressure`, `max_cpu_pressure`, `build_threads` and `clear_below_gb`.
A host with a worker takes `clear_below_gb` from `[hosts.<name>]` too, when it is set there (it needs no admin rights to change, unlike `worker.toml`, which the worker's user owns); the other keys stay in `worker.toml`.
Unset, the worker's value applies, default 30.

A floor read when a ticket is placed does not stop three link steps peaking together.
So a build is admitted by what it needs, each time one starts:

| Rule | Detail |
|---|---|
| Memory | Each running build holds a promise of `build_mem_gb`. A new build starts only while available memory, minus what the running builds may still grow by (each one's promise less the memory it uses now, never below zero), is at least its own `build_mem_gb` plus the floor. The read, the test and the new promise happen under one lock in yardd's build slots for the host, against the host's latest reading, so two builds cannot pass on one reading. Until a build's own memory is recorded (section 6), a running build's whole promise counts. The promise is dropped when the build ends. A build that does not fit waits for its slot as if none were free |
| Disk | The same, with `build_free_gb` on the lanes disk, promised only to a build whose `{slot_dir}` is empty or was just removed by the cap: a warm directory already holds its space |
| Setting them | Section 6 reports each repo's peak memory per build and its build directory's size; the role that owns the host sets the two keys from those. Until they are set, `builds` alone bounds the host |

A check's thread count is its share of the host.
Unless the host sets `build_threads` (below), with a `builds` cap set the runner gives each check `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` of the host's logical cores over its `builds` cap in effect as the check starts (the one placement uses), rounded down and at least 1, unless `check_env` names them: 24 cores over 5 builds gives 4.
An entry naming the variable, a bare inherit entry included, wins over the computed value.
`worker.toml` gains `check_env`, appended after the repo's, so a small host can set them for itself: an entry `NAME=value` sets the variable, and as it comes later it overrides the repo's.
`yard doctor` warns when a host's `builds` times a `*_JOBS` value in `check_env` passes the host's cores; a computed value cannot, so it never warns.
This covers the conductor's checks only: `yard slot run` inside a job keeps the job's environment.

### Builds start on measured headroom

A `builds` count set by hand tracks only the work it was tuned for, and each change in what runs (another repo, a release, a repo moving to yard) means tuning it again.
So on Linux the host's measured CPU pressure sets the pace, and the counts are safety limits.
CPU pressure, not load average, is the signal: load average counts tasks waiting on disk and averages over a minute, while CPU pressure measures the time runnable work waited for a CPU.

| Part | Rule |
|---|---|
| CPU pressure guard | A guard, Linux only: `max_cpu_pressure` (default none), the ceiling on the 10-second `some` average of `/proc/pressure/cpu`, rounded up. The heartbeat carries `cpu_pressure`. Past the ceiling the host takes no new ticket and starts no build; running work goes on. It is a wait condition, `host:<name>:cpu`, as the memory guards are, and a host that runs in process takes the key from `[hosts.<name>]` |
| One start at a time | After a build starts on a host that reads its CPU pressure (Linux), with `max_cpu_pressure` set or not, the next build on that host waits 30 seconds, so the reading it is admitted on includes the last start. A check starts as its slot is taken; a `yard slot run` when its guard claims the slot, and no other build is given a slot while one waits to be claimed. A restart of yardd keeps the time of the host's last start, kept apart from the holds, so a build that has finished and freed its slot within the 30 seconds still spaces the next start |
| Caps | `lanes` and `builds` stay as safety limits. With `max_cpu_pressure` set, the role that owns the host sets them above what the guards allow, and the guards set the pace. Repo caps work as above |
| Threads | The thread rule above gives a check the host's cores over its `builds` cap, which starves each check once the cap is a high safety limit. A host key, `build_threads`, when set, is what each check gets as `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS`, unless `check_env` names them. Unset, that division stands |
| Setting the ceiling | The role that owns the host sets `max_cpu_pressure` below the pressure at which its most load-sensitive check starts failing, from a measured failure or a step test: with builds queued, raise the starts one at a time and read `cpu_pressure` when that check first fails. Section 6 reports `cpu_pressure`, median and 90th percentile per host |
| macOS | There is no pressure file, so a macOS host's `builds` cap sets its pace |

A configured count then changes only when a host's hardware does, not when the work it runs changes.

`max_cpu_pressure` and `build_threads` load from `worker.toml` and, for a host that runs in process, `[hosts.<name>]`; both default to none and change with a reload.
`yard status` shows a host held by the CPU pressure guard.

## 6. What to measure

`GET /api/system` gains, per repo and host, over the last 7 days:

| Field | Meaning |
|---|---|
| `checks_per_ticket` | Local checks per merged ticket: mean and 90th percentile |
| `check_minutes` | Median and 90th percentile time of a check, and of a base run |
| `slot_busy_pct` | Slot time held over slot time available, percent. Available is the host's builds cap in effect times how long it was in effect, summed over the 7 days. Each change of the host's effective builds cap (`yard caps`, a reload, the worker's capacity) is kept as an event: the host, the new cap and the time. Before the first event in the window the cap is the one read at the window's start, or the cap now when no event is kept yet. In each stretch between two events held time counts only up to that stretch's cap, so a build held after a cut cannot push the share past 100. Two slots busy for six days and then a cap of one for a day give 100% for the cap-one day and the time-weighted share for the week |
| `slot_wait_minutes` | Median and 90th percentile time a check waited for a slot |
| `build_peak_mem_gb` | Median and most memory one build used, from the build's process group. It is the summed resident memory (RSS) of every process in the group, sampled every second, peak of the sum, the same on Linux and macOS; it overcounts shared pages, which errs high, safe for a cap. A conductor check and a `yard slot run` command are each a build; a failed check's rerun and its base run, which share the check's slot, are one each. A build that ends before its first sample records no figure and is left out of the median, not counted as zero |
| `slot_dir_gb` | Each slot directory's size |
| `cache_suspect` | Section 3's count: a local pass of the whole check on a commit whose CI then failed a test with no flake record, Mac-only failures excepted. When the conductor reads CI failed on a pushed head a local check passed, it records `cache.suspect` (`commit`, `job`, `host`, `tests`) once per commit, naming the failed tests no `flake.seen` names; with none left nothing is recorded. The tests are the ones the failing attempt's job logs name (`failed_test_pattern`), so a red check whose log names no test (a lint, a build) is not counted. A failed check on a macOS runner, or any failure on a ticket marked `host:<name>`, is a platform difference and is left out, so a Mac-only failure is excepted. The count goes to the host whose local check passed the commit, and leaves out an event whose every test has had a flake record since (t-728) |
| `job_builds` | Builds jobs ran through `yard slot run`, and their slot minutes, so section 1's arithmetic can count them. A slot run counts once its guard claimed the slot, whatever its timeout; one given back unclaimed ran nothing |
| `cpu_pressure` | Median and 90th percentile of the CPU pressure reading, per host (section 5) |
| `worktree_build_gb` | Median and largest size of build output inside lane worktrees, measured by the worker when a job ends, for repos whose `job_build_dir` is `slot` or `slot_copy` (builds that belong in a slot; `worktree` puts them in the worktree on purpose). Build output is whatever git ignores in the worktree (`target`, `build`, `dist`: what the repo's ignore file names, so any build tool counts), plus each directory named `target` holding cargo's `CACHEDIR.TAG` even when not ignored, each counted once, symlinks not followed and `.git` not entered; rounded up to the MB and kept on the job's row. A review job, which reads its own checkout, is not measured |

`GET /api/system` gives these per repo and host as `repo_hosts[]`, and `cpu_pressure` per host on `hosts[]` (console-api.md).
A repo and host with no build but a `cache_suspect` or a `worktree_build_gb` gets its own entry.
A build's record is kept 30 days, and longer while its ticket may still merge into the window (its checks count for the ticket), up to 90 days; a build still holding its slot is never dropped, whatever its age.
A cap event past 90 days is dropped, except the last, which is the cap in effect where the window begins.

`slot_busy_pct` above 80 with `slot_wait_minutes` rising is the sign the host is the limit, and section 1's table says what one more slot or a shorter check buys.

### CI failure history comparisons (t-2735)

The shared-failure brake compares only tickets in the same repo, within six hours.
If a required git history read fails, the relationship is unknown: no fix is sent and no shared-failure park is made.
Yard retries on the next pass and parks with the read error after three consecutive failures on that head; a successful comparison or unpark clears the count.
The 500-commit branch-walk limit still uses the existing ancestry fallback, but a read error is not that limit.
During recovery of a rewritten pushed head, unread trees do not prove equality, so they cannot carry checks or reviews.

## Not in this document

Choosing a model by quota.
Lanes on the large repo are paced by quota across several providers: a reading per provider when a job is placed, a floor per provider, the next model on the ladder when one has no headroom, and "no reading" treated as unknown, not as empty.
Spec 4.4 says the conductor does this; it is not built.
It gets its own design.

## Where this shows elsewhere

| Where | Change |
|---|---|
| contracts.md Conductor and Config (t-2117) | Local drawing-only failures can go to repair before another merge or full check |
| contracts.md Conductor; parks.md section 1 (t-1345, t-2217) | Structured slot timeout records, build-slot waits, lane release and saved-session recovery |
| worker.md section 2, `launch` (t-862) | A check's order carries `split` for a repo that sets `check_build` and `check_test` |
| contracts.md Config | The `[repos.<name>]` keys of section 2; `worker.toml` `[[disks]]`, `min_avail_mem_pct`, `max_mem_pressure`, `max_cpu_pressure`, `build_threads`, `check_env`; the same guard keys in `[hosts.<name>]` for a host that runs in process |
| pipeline.md "wait_ci"; contracts.md Conductor (t-1770) | A failed check whose log `fix_first_pattern` matches gets no merge of main and no rerun |
| contracts.md Conductor (t-838) | A merge of main takes main's copy of conflicted generated files and regenerates them; `Git::take_main` |
| contracts.md Config, Conductor (t-948) | `overlap_wait_minutes`; a conflict with an overlapping open ticket ahead waits for it before the repair |
| contracts.md Conductor (t-910) | The regenerate commit's body lists the files that differ from main's copy; `Git::differ_from` |
| contracts.md Config, Conductor (t-863) | `fix_cancel_after_secs`, `fix_cancel_max_fraction`; the fix's pass cancels other tickets' runs and theirs requeue them |
| contracts.md Config; parks.md section 2 (t-1064) | `[repos.<name>] role`, required; a park goes to it when no fixed route or `parks` list takes the reason |
| contracts.md Config, Conductor and Events (t-955) | `split_lines`; the questions step's split and `ticket.split`; the `too_big` park at PR open and `ticket.whole`; `Git::branch_lines` |
| contracts.md Conductor (t-1151) | `split_lines` counts a line moved between files once; `Git::moved_lines` |
| contracts.md Conductor | CI is green by section 4's rule; the merge step judges the checks again; with `ci_verdict`, by `yard/ci` |
| contracts.md Configuration | `[repos.<name>] ci_verdict`, `ci_test_jobs` |
| contracts.md Config (t-940); ci-throughput.md section 3 | `[repos.<name>] mac_checks`; a `mac_checks`-only failure sends `fix_ci` to a connected Mac host |
| contracts.md Conductor (t-656) | With `rerun_failed_checks = false`, a failed check asks for no rerun once main is in the branch |
| `src/conductor/` and `src/conductor/event.rs` (t-847) | After the rerun, yardd's own CI fix round and `ci_fix.sent`; the shared-failure park |
| contracts.md Config and Service (t-1149) | `[hosts.<name>] reserve`; `yard caps --reserve`; `yard status` `reserve[]` per host |
| contracts.md Config and Service; worker.md section 6a (t-1808) | `[hosts.<name>] ci_released`; a ticket on GitHub's checks without a lane; `yard status` `lanes.released` per host |
| contracts.md Service | Main is red by `main_checks`; the host guards as wait conditions, `host:<name>:cpu` included; `yard caps`; `yard cache clear` |
| `src/conductor/event.rs`, `check.started` | Adds `slot` |
| contracts.md Config and Service (t-917) | `[[repos.<name>.host_checks]]`; the `merge` wait cause `host_check`; `yard status` `host_check[]` |
| `src/ports/git/mod.rs`, `Git::scratch_checkout` (t-3253) | Reuse a registered scratch checkout; replace an unregistered path without following a symlink |
| contracts.md Config and Service (t-1228) | `merge_check` refuses an added or changed quarantine entry naming a closed ticket or its own; `yard status` `stale_quarantine[]` |
| contracts.md Config (t-1065) | The close removes a host check's worktrees on its host, `after_merge.check_worktree_removed`; the sweep at registration and at start |
| contracts.md Config (t-1121) | The in-process sweep starts at the first tick, at most 20 removals a tick |
| worker.md section 6, slot order (t-917) | A host check takes a slot ahead of builds, as a merge check does |
| worker.md section 2, `heartbeat` | Adds `gauges`: `disks[]` (`path`, `free_gb`, `min_free_gb`, `lanes`, `unreadable`), `memory` (`total_mb`, `avail_mb`), `mem_pressure`, `cpu_pressure`, and the floors `min_avail_mem_pct` and `max_mem_pressure` |
| worker.md section 2, `heartbeat` (t-772) | Adds `guards`, as in `register` |
| spec.md 4.4 | "Builds and checks take a slot ..." gains: a build's directory belongs to its slot, and the conductor's check runs in the slot's own checkout |
| repo-policy.md, repo-add.md (t-1994) | `no_ci`, `added_checks`, `review`, `merge_approval`, `on`: who changes them and what they do |

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-12: builds start on measured headroom | Section 5: the CPU pressure guard row, the wait conditions, the in-process keys, the thread paragraph and "Builds start on measured headroom"; section 6, `cpu_pressure`; "Where this shows elsewhere" |
