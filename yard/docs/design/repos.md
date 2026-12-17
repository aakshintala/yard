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

`[repos."<owner>/<name>"]` gains the keys below. Each falls back to the global value, or to the default shown, so a config that sets none keeps the global behaviour.

| Key | Default | Use |
|---|---|---|
| `check_timeout_secs` | `[jobs] check_timeout_secs` | The check's timeout for this repo |
| `base_timeout_secs` | `check_timeout_secs` | The base run's own timeout (section 3) |
| `check_env` | `[jobs] check_env` | Environment for this repo's checks; takes the placeholders of section 3 |
| `merge_check` | none | A command run at the merge step, before the merge call, on the pushed head merged with the base branch as fetched then, as a check: under a build slot, with `check_env` and `check_timeout_secs`. A failure is a failed check on the merge with main (contracts.md, the merge step). Yard's repo sets it to `yard/scripts/repo-checks.sh`, the checks of its files as a whole (t-582), which runs `yard/scripts/merge-check.sh` first: that fails when two migrations share a version (t-398). When main has commits the PR head never built on (`origin/main` is not an ancestor of the head), the script then runs `cargo clippy --locked --all-targets -- -D warnings` on the merged tree in `yard/`, and in `app/` when the merged tree changes `app/` against main: minutes long, not seconds, and counted under the merge. A clippy failure is run again on main alone; when main fails too, the failure is main's and the check passes, otherwise it fails as above (t-626). A pass leaves a receipt keyed by the merged tree, so a retry on the same tree on that host does not run it again (pipeline.md section 5). A merge check takes the next free build slot ahead of builds (worker.md section 6). A repo that sets it merges one ticket at a time, under a merge lock (contracts.md, the merge step; t-473) |
| `merge_method` | `squash` | How the merge step merges the PR: `squash`, one commit on main, or `merge`, a merge commit, so the branch's own commits reach main too. Either way yard sends the title and message of descriptions.md section 4a. Any other value fails config load; `rebase` and `queue` say "not supported; see t-653" (D-653-1). A method the repo's GitHub settings disallow is not checked at load: GitHub's 405 is refused like any other merge, and parks `merge_refused` at the fifth. `merge_check`, the merge lock and the behind repair run the same under both |
| `migrations` | none | `{ dir = "<path>", version = "YYYYMMDDHHMM" \| "YYYYMMDDHHMMSS" \| "number" }`: the repo's migrations directory and how a version is written. Set, a merge of main renumbers a migration the branch adds that collides with or sorts before main's newest, in the merge commit, recorded as `migration.renumbered` (contracts.md, the merge step; t-542). Unset, nothing is renumbered |
| `generated` | none | `[{ paths = "<glob>", regenerate = "<command>" }]`: files a command writes from the code, such as screen drawings, and that command, run from the worktree's root. When a merge of main conflicts, each conflicted file a glob matches takes main's copy first (`Git::take_main`; one main deleted is removed). When those were the only conflicts, no repair job runs: yard commits the merge, runs the commands, in the entries' order joined by `&&`, as one check job on the branch's host (under a build slot, with `check_env` and `check_timeout_secs`), and commits what they write as `regenerate <globs> after merging main` (globs joined by `, `), its body listing each file the commands changed that differs from main's copy: a drawing the branch's code changed, which review looks at in the PR's diff (compared with the main commit merged, never the branch's copy from before the merge, drawn on an older base; t-910, D-910-1); then the head is judged as a repaired merge. When other files conflict too, the repair job's brief adds `merge-generated.md`, naming the files taken from main and the command it runs once the rest is resolved, before it commits. A command that fails is a failed repair: the ticket parks `merge_conflict`. A file matches the first entry whose glob matches it. An empty command, a glob that does not parse or an unknown key fails config load; a glob that matches no file in the tree of `origin/<base_branch>` as fetched into the repo's clone (not its checkout, which yardd never advances; t-939) is a warning at load and reload, not a refusal. Unset, a merge of main is repaired as before (t-838, D-838-1). Yard's repo sets it for `app/screens/*.txt`, which `UPDATE_SCREENS=1 cargo test` writes |
| `split_lines` | `800` | The size, in changed lines, above which a ticket is split (pipeline.md, "Splitting a big ticket"): a questions job that estimates more ends with 2 or 3 slices, and a built branch over twice it parks `too_big` at PR open. Lines are added plus deleted against the merge base, less `generated` paths, `Cargo.lock`, `package-lock.json`, `yarn.lock`, `pnpm-lock.yaml` and `*.snap`. Zero fails config load (t-955) |
| `overlap_wait_minutes` | 240 | How long a ticket whose merge of main conflicts waits for an overlapping open ticket ahead to merge, close or park before it is repaired anyway (conductor-holes.md section 4, "Overlap waits for the ticket ahead"; t-948). The wait's end is recorded as `merge.overlap_done`, so a timeout shows with `timeout` and the default can be set from the record |
| `failed_test_pattern` | The libtest line, `test <name> ... FAILED` | A regular expression with one capture group, the test's name, matched against each line of a failed check's log, or a list of them for a check that runs more than one test runner: each line is read with the first that matches. A pattern that does not compile or has no group, or an empty list, fails config load. The failed check's rerun, its base run, the flake record and the failed jobs' logs in CI read names with it (`docs/contracts.md`). With `test_report` set, the job runner reads the report instead, and only the failed jobs' logs in CI are read with this |
| `passed_test_pattern` | The libtest line, `test <name> ... ok` | As `failed_test_pattern`, for a passing test: a regular expression with one capture group, the test's name, or a list of them, matched against each line of a failed check's rerun log. A failed test is flaky only when its rerun names it as passing, by this pattern, by the `test_report` (which is read instead, for a name with a space too), or, with no `test_report`, for a console name (one with a space), by the whole suite exiting 0 with no failure of it: a count of passes, or an exit 0 alone, never stands in for a name, so a test no run names stays failed (`docs/contracts.md`). A repo whose runner prints no libtest line sets it with `failed_test_pattern`: nextest's is `PASS \[.*\] \S+ (.+)`. A pattern that does not compile or has no group, or an empty list, fails config load |
| `test_report` | none | The path, from the worktree root, of the JUnit XML file the check writes (cargo-nextest's, for one). Set, the job runner reads each check run's failed tests (the check, its rerun and its base run) from it, and a first-run test is flaky only when the rerun's report has it passing: a line in a test's output that looks like a result changes nothing. The runner removes the file before each run and keeps a copy in the run's job dir after it. A report missing, empty or that does not parse is not read from the log in its place: that run names no test, so no test is flaky, and a failed run is a real failure; the check still passes or fails by its exit status, and its result records `test report missing` or `test report unreadable: <reason>`. A path that is empty, absolute or climbs out with `..` fails config load. A second report format would add a key beside it (t-638) |
| `running_test_pattern` | libtest's line, `test <name> has been running for over 60 seconds` | A regular expression with one capture group, the test's name, matched against each line of the log of a check killed at `check_timeout_secs`: the tests still running at the kill. A runner that prints no such line names none. A pattern that does not compile, or has no group, fails config load |
| `flake` | `"pass_on_rerun"` | What a test that fails and then passes on its rerun, in the local check or in CI, counts as. `"pass_on_rerun"` passes it. `"fail"` fails it as a real failure would: in the local check the tests that passed their rerun go to the check repair as failed tests, and in CI the ticket parks with `ci_failed`. Either way the pass on rerun is recorded as a `flake.seen` sighting, since it is still evidence the test is flaky (D-657-1). The key changes with `yard config reload` |
| `file_flake_tickets` | `true` | Whether a test's second sighting files a `Flaky test: <test>` ticket (and a sighting opens a quietly closed one again). With `false`, sightings are still recorded and listed by `yard flake list`, and no ticket is filed. Independent of `flake` (D-657-1). The key changes with `yard config reload` |
| `required_checks` | `[]` | Names of the checks a pushed head must have before CI counts as green (section 4) |
| `main_checks` | `required_checks` | Names of the checks that decide whether main is red (section 4). When both lists are empty, any failed check makes main red |
| `ci_verdict` | unset | yardd decides the PR's CI and posts it as `yard/ci` (ci-throughput.md section 1): `"known_failing"` forgives a failed test main fails now, `"strict"` forgives none. Unset, the checks decide as before. Changes with `yard config reload` |
| `ci_test_jobs` | empty | For `ci_verdict`: each test job's name and the artifact it uploads, `{ job = "test (linux)", artifact = "yard-junit-linux" }` (ci-throughput.md section 1, Prerequisites). Required with `ci_verdict`, as is a `second_review` section: the load fails without them |
| `rerun_failed_checks` | `true` | Whether a failed check of a pushed head is rerun once before yardd sends its own CI fix round. `true`: the rerun step merges main when it moved, then asks GitHub to rerun the failed Actions jobs, once per pushed commit. `false`: the rerun step still merges main when it moved, then asks for no rerun. Either way, a check that fails again (or one GitHub refused to rerun, `rerun refused` in `seen` and the round's event) whose failure is not main's gets one CI fix round with no park, recorded as `ci_fix.sent` with the failing tests (t-847). Not main's: the failing checks do not all fail on main's newest red commit (order.md), and no failing test also failed, in the last 6 hours, on the CI of another ticket's head that shares none of this branch's commits. A test that did parks `ci_failed` with `seen` `shared failure: <tests> also on <tickets>`, and no fix job runs. The fix job's brief holds the failed checks, the failing tests read from the logs (or `no test names could be read; read the log`), the last 200 lines of each failed Actions job's log, each check with no log as `failed, no log available`, and "Merge main first if it moved. Find the cause and fix the change or the test. If the failure is not this change's, say so and change nothing." Its head goes through review and CI as any fix round. It parks `ci_failed` when no failed check is an Actions job (no log), when the fix job gives `not_this_change` (`seen` `fix job: not this change's: <its reason, first 300 chars>`), or when CI fails again after the round. `round_limit` and the spend brake count the round as any other; when one stops it, `ci_fix.sent` is not recorded and its `seen` adds `(was about to send a CI fix round for <checks>)` (D-847-1). The dispatcher's admission brake reads no CI, so it takes the checks from the ticket's `wait_ci.rerun` event (`checks`, the failed checks the rerun was asked for) and adds the same note to a ticket at wait_ci whose rerun is done, whose CI is unread and which has no round sent; the one function that words the note serves both brakes. A head that parks `ci_failed` without a round records its failing tests as `ci_failed.seen`, so a later ticket failing the same tests on unrelated commits parks as shared. A check counts as having a log only when GitHub returns a non-empty log for its job; an Actions job whose log is gone still gets the round, named `failed, no log available`. A branch's own commits are every commit in its history that main lacks, through every parent. Changed with `yard config reload` |
| `mac_checks`, `mac_host` | none | Checks that run only on macOS, and the Mac host that can meet them. When every failed check of a pushed head is in `mac_checks` and a check outside them passed, `yardd` marks the ticket `host:<mac_host>` before its fix job, with `why` "fails only in <checks>", and the job's brief names those checks and says the Linux checks pass. The mark stays until the ticket merges or a role clears it. Unset, nothing changes. A Linux lane cannot reproduce a macOS-only failure, so a fix job there changes nothing (t-777 failed one macOS-only screen test on six pushes; DECISION-814-1) |
| `host_for_label` | none | `{ "<label>" = "mac" \| "linux" }`: a ticket carrying the label is placed only on a host of that kind, as its worker reports it, and waits for one; a ticket carrying none of the labels takes a lane on a named kind only when no other host has one free. Labels naming two kinds hold the ticket; a `host:` mark overrides the rule (worker.md section 6; t-835). Another kind fails config load |
| `close_issue` | `always` | Which closes of a ticket close its issue: `always`, `completed` on a merge and `not_planned` on a close without one; `merged`, only on a merge, leaving it open otherwise; `never`, leaving it open on every close. The resolution note is posted whichever it is, so a person triaging the open issue sees what yard did. An issue left open is intended and does not reopen the ticket (move.md section 5; t-654, D-654-1). A value outside the three fails config load. A reload takes it from the next pass |
| `lanes`, `builds` | none | This repo's ceiling on each host, under the host's own cap (section 5) |
| `job_build_dir` | `slot` | Where a job's own builds put their output (section 3) |
| `cache_max_gb` | none | Size at which a slot's build directory is removed (section 3) |
| `park_clean` | unset: every cargo-tagged `target` directory, at any depth | The build directories, relative to the worktree root (such as `["target", "app/target"]`), an idle worktree loses; set, only those listed go (`[]` lists none) at a close, a long park or a low disk (section 3, Idle worktrees). An absolute path, or one with `..`, fails config load |
| `park_clean_after` | `"24h"` | How long a parked or stopped ticket keeps those directories: `<n>h` or `<n>d`. A malformed or zero duration fails config load, naming the key |
| `build_free_gb` | `0` | Free space the lanes disk must have before a build of this repo starts: one cold build directory's size (section 5) |
| `build_mem_gb` | `0` | Available memory a build of this repo needs before it starts: its measured peak (section 5) |
| `pr_title` | `"{title}"` | The PR's title: a template over `{id}` (the ticket's id, `t-<n>`), `{title}` (the ticket's title) and `{issue}` (the linked issue's bare number, so a repo writes `#{issue}` or `PROJ-{issue}` itself). An unknown placeholder fails config load. The text is made one line (each run of whitespace, newlines included, one space), trimmed, and cut at `[tickets] title_max` as a filed title is (descriptions.md section 6); nothing else is checked. A template naming `{issue}` on a ticket with no linked issue parks `no_issue` at the step that fills it (the PR step, or the merge), naming the ticket and the key; it never fills in nothing (D-655-1) |
| `commit_message` | the PR's title | The squash commit's whole subject, with no ` (#N)` added: a template read and filled as `pr_title` is. The commit's body stays as descriptions.md section 4a gives it. Unset, the subject is `<PR title> (#N)`, as before the key |

Briefs gain the placeholder `{{base}}`, filled with the repo's `base_branch`. `briefs/review.md` and `briefs/review-behaviour.md` use it where they name `main`.

### A repo's own briefs

`[repos."<owner>/<name>"] briefs` names a directory, resolved as `[jobs] briefs` is (relative to the config file). For a job of a ticket in that repo, each brief file is read from that directory when it has the file, and from `[jobs] briefs` when it does not, file by file, as `pr_template` wins over `[jobs] templates` (descriptions.md, section 5). A file in the repo's directory that exists but cannot be read fails the job, naming it; only an absent one falls through. Jobs with no ticket repo (activations, stand-up, triage, improve) read `[jobs] briefs` alone. Every file is read when its job's brief is built, so an edit reaches the next job without a restart. Unset, the repo reads `[jobs] briefs` alone.

The shipped `briefs/build.md` and `briefs/fix.md` name no one repo's tools or paths. Yard's own repo keeps its advice (`cargo test <module>`, the one browser test in place of `console/check.sh`) in `deploy/briefs/yard/`, which its deployment names as that repo's `briefs`.

Every word a job is told lives in a brief file, with its variable parts as `{{placeholders}}`. Besides one file per job kind, the runner and the conductor read these sections:

| File | Added to | Placeholders |
|---|---|---|
| `repair.md` | A check repair's brief: the failure and the repair's end form | `{{tests}}`, `{{output}}`, `{{log}}` |
| `resumed.md` | A resumed session's brief, in place of the ticket | `{{news}}` |
| `ending.md` | What a session without the job's environment is told so it can end its job and run a build in a slot (harness.md, section 1); yardd puts it in the order and the supervisor fills it | `{{facts}}`, `{{command}}`, `{{build}}` |
| `every-job.md` | Every model session's prompt, on every harness: run each command in the foreground and never end a turn waiting on a background task (harness.md, section 1) | none |
| `host-cpu.md` | After `every-job.md`, in the same prompt: never load the host's CPU on purpose; a flake that needs load runs in `yard slot run` with more test threads or repeats. Read from `[jobs] briefs` alone, so a repo's own `every-job.md` cannot drop it (harness.md, section 1; t-979) | none |
| `existing-work.md` | The brief of a ticket whose work exists on its branch | `{{pr}}`, ` (PR #<n>)` or empty |
| `cards.md` | Nothing: three worked cards a role reads by path. `activation.md` names the file where it says `{{cards}}`, filled with its path in the briefs directory (console-cards.md, What roles are told) | none |
| `merge-generated.md` | A merge repair's brief (`merge.md`, where it says `{{generated}}`) when generated files conflicted too: the files yard took from main and the command that writes them again (t-838) | `{{regenerate}}` |
| `standup-chair.md`, `standup-read.md` | The stand-up activation's ask, for the chair and for every other role | `{{standup}}`, `{{topic}}` |

Headings and labels that wrap store data (`## Amendments`, `## How to end`, which a resumed brief cuts at, the list of failed tests) stay in code, since parsers key on them.

`yard ticket new` refuses a repo the config does not name, naming the configured repos. The dispatcher logs once, and lists in `yard status`, each open ticket whose repo is not configured.

These settings live in yard's config, not in a file checked in to the repo, so a lane cannot change its own check or its own required checks in the diff it is asking to merge.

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

A Rust repo sets `check_env = ["CARGO_TARGET_DIR={slot_dir}/target", "CARGO_INCREMENTAL=1", "RUSTC_WRAPPER=", "CARGO_BUILD_RUSTC_WRAPPER="]`. The two empty entries turn off a host's compiler wrapper for checks: sccache refuses incremental builds outright, and the slot's directory already keeps dependencies built. Incremental builds pay off here because the slot's checkout never moves: measured on the Mac, a one-line change rebuilt in 32 to 53 s with incremental on, against 137 s with it off. Cargo ties incremental state to the source path, so a warm directory used from a new path gains nothing. Incremental state makes a slot's directory about half again larger (5 to 7 GB for yard after a few builds), and `cache_max_gb` must allow for it. Yard knows nothing about cargo; any build tool with a cache directory uses the same placeholders. `{slot_dir}` is the slot's build directory: the unit of `cache_max_gb`, of the size `yard status` shows (`slot_dir_gb`), and of `build_free_gb`'s "empty or just removed". Anything else a repo puts under `{cache}` is shared by its slots: kept, removed by `yard cache clear`, and outside the per-slot cap.

### Builds inside a job's session take a slot too

A build or fix job runs the narrowest tests for its change, and a merge-repair job runs the full check, inside its own session. On the large repo those are most of the builds and most of the disk. A slot is a build, not a session: build and fix jobs take no build slot, and each `yard slot run` takes one for its command alone, with its own promise of `build_mem_gb` and `build_free_gb`.

| Rule | Detail |
|---|---|
| The command | `yard slot run -- <command>`, on the job's PATH. It waits for a build slot on the job's host, runs the command in the job's worktree with the repo's `check_env` filled for that slot, and frees the slot when the command ends, when the caller dies, or after `check_timeout_secs`. The command runs in its own process group under the runner. Before the slot is freed in the last two cases, the runner kills the group, waits, with no time limit, until no process of it is left, and only then releases the slot, so no build outlives its hold on the directory. The same holds for a conductor check that times out. The command reads the caller's stdin. A slot is given only once its hold is stored: if the write fails, the take waits and tries again, and no command starts on a hold a restart could not find. The hold is stored with its claim deadline, so a restart of yardd keeps the slot, its number and its promises, and a slot no guard claimed within a minute is given back after the restart as before. The guard claims the slot before it makes or removes the slot's directory, so the hold is the guard's through that work. Past its end (the check timeout and ten minutes), or past its claim deadline with no claim, a hold is dropped at a restart unless its guard still runs, in which case it is kept for ten minutes more and, if it was unclaimed, as claimed with no deadline. On a host yardd runs, yardd finds the guard by its pid and by its files; on a worker host the worker's `register` names the keys of the guards it finds running, which its runner lists: each guard writes a file named by its key, holding its pid and then its command's group, under `<worktrees>/.guards`, where only the runner's user can enter, and a runner also finds a guard by the `yard slot-guard <key>` command line, from `/proc` or, on a host with none (a Mac), from `ps`, for one started before the files. A guard that cannot write its file, or find the worktrees root, frees its slot and runs nothing; a file the runner cannot read counts as a running guard. The worker's `heartbeat` names them too, from the same listing (t-772). A `register` or `heartbeat` that names no guards at all, as an older worker's, or one whose runner could not list its guard directory or the processes, means yardd cannot tell, so it drops no hold of that host. A hold kept only because yardd cannot tell, as at a restart before the worker registers, keeps its end rather than ten minutes more, so the next `register` or `heartbeat` that names the host's guards drops it unless its guard is among them, and so does every `register` or `heartbeat` that names them, for any ended, claimed hold of a worker host whose guard is not named, whether kept at a restart or by an earlier yardd. A claimed hold that has not ended is dropped too when a `heartbeat` does not name its guard and the `register` or an earlier `heartbeat` on the same connection did: a guard seen alive and then gone is dead, and waiting out its end only wastes the slot. A `heartbeat` during a forgotten-worktree cleanup counts like any other. While the host's `register` is still reserving its kept holds, a `heartbeat` drops nothing, so a hold the reserve has read is not freed under it, and a sweep that fails keeps what the connection has seen, for the next `heartbeat`. On yardd's own host the guard's pid stays the check. The guard records the command's process group with yardd as soon as the command runs, within thirty seconds; when yardd does not take it, the guard kills the group, frees the slot and fails the build, since a group no hold names could outlive a guard that dies. The guard frees the slot with the lane's token even after an owner's stop revoked it, retrying until yardd answers. The wait before the command starts is capped, so a harness's tool timeout never kills a build that only waited (D-646-1): every wait counts, slots held, start spacing, the host's CPU ceiling at the claim and any other reason a slot is withheld. The cap is the caller's, never a repo, host or global key: `--max-wait <secs>`, else the `CARGO_SLOT_MAX_WAIT` environment variable, else 540 seconds, under the ~600 second tool timeout with room for the command's start. 0 means no cap; a negative or non-integer value is refused. Past the cap `yard slot run` gives up its place in the queue (a slot already taken but not yet claimed is freed), runs nothing, prints `yard: no build slot within N s; run it again (still waiting: <reason>)`, naming what it was still waiting on, and exits 75 |
| The briefs | Every brief that tells a job to build or test tells it to do so through `yard slot run`. A repo that already wraps its build tool to take a slot points the wrapper at `yard slot run` |
| Its build directory | The repo's `job_build_dir`: `slot` (default) uses the slot's directory through `check_env`, every entry filled; `worktree` leaves the build in the lane's worktree and only takes the slot, setting every `check_env` entry that uses no placeholder and leaving out those that use `{slot}`, `{cache}` or `{slot_dir}`; `slot_copy` runs the command in the slot's own copy of the job's files, below. A check always fills every entry |
| Without it | A job that runs its build tool directly still works, in its worktree, outside the cap. `yard slot run` is the fast path, not a fence. Yard cannot see a build it did not start. What shows an ignored brief is indirect: `job_builds` near zero for a repo whose jobs must build, and lane worktrees that hold build output (`worktree_build_gb`, section 6) under `job_build_dir = "slot"` |

A job's build runs from the lane's worktree, a different path each ticket, so with `slot` it rebuilds the workspace's own crates every time while keeping its dependencies warm: cargo ties a crate's build and incremental state to its source path. With `worktree` it is warm after the first build and costs a build directory per lane. `slot_copy` gives a job's build what a check has, a path that never moves. Measured on yard: a one-line change rebuilt at the same path in 25 to 53 s with incremental on; the same warm directory used from a new path took 119 to 160 s, rebuilding the yard crate and its test targets.

| Rule | Detail |
|---|---|
| Where it runs | `{slot_dir}/src`, the slot's copy, which the runner makes and keeps. Before the command, the runner makes the copy equal to the job's worktree: the files git sees there, tracked, and untracked but not ignored, copied over where they differ, and files of the copy no longer in the worktree removed. The worktree's `.git` is not copied. The runner writes `{slot_dir}/src/.git` as a file, `gitdir: <the job worktree's git directory>`, so git commands that only read (`git ls-files`, `git diff <base>...HEAD`, `git log`) work in the copy and see the job's commits and index |
| The command | Runs in the copy, at the same path below `{slot_dir}/src` as the caller's directory in the worktree, with every `check_env` entry filled. Its output and exit status are the caller's, as with `slot` |
| Afterwards | A file the command changed in the copy, tracked or untracked and not ignored, is copied back to the worktree, and one it removed is removed there, so `yard slot run -- cargo fmt` changes the job's files as it would in place. A reviewer job's command (a review or a verify) copies nothing back: its worktree is not written. The job is blocked on the command, so nothing else writes the worktree meanwhile |
| Two slots | Each slot has its own copy, as it has its own directory. Two builds never share one: a slot is held by one command at a time |
| Size | The copy is one checkout of the repo's files, inside `{slot_dir}`, so `cache_max_gb` covers it. A slot directory removed for the cap is made again from the worktree by the next build |
| A check | Unchanged: it already runs in the slot's checkout, at a commit |
| Git in the copy | Read only. The command runs with `GIT_OPTIONAL_LOCKS=0`, so `git status` does not rewrite the shared index. A step that writes git (commit, add, checkout, stash) runs in the job's worktree, outside `yard slot run`: the copy shares the worktree's index and HEAD, and a write from the copy would record the copy's paths |

Which mode is cheaper still depends on the repo, so it stays a key. A Rust repo sets `slot_copy`, yard included: its whole-tree tests read `git ls-files` and `git diff`, which work in the copy.

### Keeping the directories small

| Rule | Detail |
|---|---|
| Size cap | `cache_max_gb` per repo (default none). Before a build, a `{slot_dir}` over the cap is removed and that build is cold. A directory gathers what every branch built in it, so without a cap it only grows |
| Idle worktrees | A ticket's worktree keeps its build output between jobs. yardd deletes the repo's `park_clean` directories (unset: every directory named `target` that holds cargo's `CACHEDIR.TAG`, at any depth, as before the key), keeping the worktree and branch, when the ticket closes (a closed ticket whose worktree was kept, as a return keeps it, included), and `park_clean_after` (default `"24h"`) after it parks or is stopped. The clock starts at the park record that began the current run of stops; a wait on an edge is not a park, and an unpark ends the run, so it keeps the build and a later park starts a new clock. A close request that parked and was cancelled by an unpark is no close. With `park_clean` unset the clear is that older rule, plus one check: a `target` with a tracked file under it is left whole. A listed path is deleted only when it is a real directory (not a symlink), resolves inside the worktree, holds cargo's `CACHEDIR.TAG` at its top and has no tracked file under it (`git ls-files -- <path>` empty); otherwise it is left whole with one yardd log line per ticket and path, and a missing one is passed over silently. Tracked files, `refs/yard/wip`, git's own data and anything outside the worktree are never touched, and nothing is deleted while a job runs. Each path deleted is recorded as `build.cleared` (`bytes`, `why`, `path`, relative to the worktree), with `why` `closed`, `park` or `low disk`; a clear that deleted nothing is recorded once with `path` null; a clear that left a path whole adds `left` (how many), and a park's clear with `left` is repeated each `park_clean_after` while the ticket stays parked, and again at close. The next job on the ticket rebuilds (t-435, t-659) |
| By hand | `yard cache clear --repo <r> [--host <h>]` removes the repo's whole `{cache}` on that host, and is refused while a build of the repo runs there. On a worker host the worker's runner removes it, while yardd lets no build of the repo take a slot |
| Shown | `yard status` reports free space on each guarded disk (section 5) and each `{slot_dir}`'s size, read from the worker's runner on a worker host |

UNVERIFIED, each to be measured on the large repo (#175):
- That a check in the slot's checkout, after a checkout of another branch, recompiles only what differs.
- What a job's build costs from a new worktree path against a warm slot directory: everything, or the workspace's own crates only.
- That a reused directory gives the same result as a clean build. CI on the pushed head is the clean build: a check that passes locally and fails the same test in CI with no flake record counts as `cache_suspect` on the System tab, and the first one is investigated before the count is trusted.

## 4. Which checks count

| Question | Rule |
|---|---|
| When is a pushed head's CI green | Every name in `required_checks` is present and passed, and no check on the head is pending or failed. With an empty list: the checks that exist have all passed, and there is at least one. For a repo with `ci_verdict`, `yard/ci` decides instead: green on `success`, red on `failure`, pending while it has no verdict (ci-throughput.md section 1, What yard reads as green) |
| At the merge step | The checks are read and judged again; a pending one waits and a failed one goes to the rerun path (#171). With `ci_verdict`, the verdict is decided again against main's failing tests then |
| When is main red | A check named in `main_checks` failed on main's head, once every push workflow run on that commit has finished (order.md section 4, Which run decides main). A check that is still running is not red (#164), and nor is anything read while a push run on the head is queued, waiting or running. A failed check outside the list is not red. With `main_checks` empty, which needs `required_checks` empty too, any failed check on main's head is red |
| A red check outside a `main_checks` that names at least one | One `alert` to flywheel per check name per day, naming the run. Main is not held |
| What a red main holds | Every merge but a `fixes_main` ticket's (order.md section 4), while `red_main_holds_merges` is `true`, the default. With `red_main_holds_merges = false` a red main holds no merge; it is red still, so its alert, the `main_red` wait and its fix's place first in the order stay (order.md section 4 (Whether a red main holds merges)). The key changes with `yard config reload` |
| How long a red main's fix waits for a runner | `fix_cancel_after_secs`, default 60: once one of a `fixes_main` ticket's required checks has been queued that long on its head while main is red, yard cancels other tickets' runs to free runners (ci-throughput.md section 6; order.md section 4) |
| Which runs it may cancel | `fix_cancel_max_fraction`, default 0.5: none that has run past that fraction of its workflow's median duration (the median of the workflow's last successful runs), none whose workflow has no median, none of another `fixes_main` ticket and none that is not a ticket's. Both keys change with `yard config reload` |

A repo that runs only some jobs on the pull request and the rest after merge lists the pull-request jobs in both keys. Its after-merge jobs then alert a role and do not stop the factory; a role that judges one serious pauses launching itself.

`yard doctor` (issue #178) compares `required_checks` with the base branch's ruleset and reports names in one and not the other. It does not change either.

## 5. Sharing a host between repos, and guarding it

| Cap | Where set | Meaning |
|---|---|---|
| Host | `[hosts.<name>] lanes`, `builds`, `jobs`; the worker's `capacity` (`lanes`, `builds`, `jobs`); any role through `yard caps --lanes`, `--builds`, `--jobs` | Everything on the host. `jobs` counts model jobs running at once, beside the lanes; with none set it is the lane cap (worker.md section 6a) |
| Repo on a host | `[repos.<name>] lanes`, `builds` | This repo's most on any one host. A repo with no value may use the whole host |

The dispatcher places a ticket only when both the host's cap and the repo's have room. A small repo sharing a host with a large one sets nothing; the large one's ceiling is what keeps a slot free for the small one.

`yard caps --host <h> --lanes <n> --builds <n> --jobs <n>` changes a host's caps while the service runs (#184, D25); any role or admin raises or lowers them. A cap never takes effect above the host's ceiling: its worker's `capacity`, or for a host that runs in process its `[hosts.<name>] lanes`, `builds` and `jobs` (for jobs, `capacity.jobs`, else `capacity.lanes`; in process, `jobs`, else `lanes`: worker.md section 6a). `yard caps` prints the effective cap beside the one asked for when they differ.

Guards stop a full host from taking more work. The worker reports the numbers in each heartbeat:

| Guard | Config, in `worker.toml` | Effect past the limit |
|---|---|---|
| Free space on each disk a build writes to | `[[disks]]` entries of `path` and `min_free_gb`. Default: the lanes disk at 20. A host whose build tool keeps its registry, compiler cache or logs on another disk lists that disk too | The host is offered no new ticket and starts no build; running work goes on |
| Free space before a launch | `clear_below_gb` (default 30), beside `min_free_gb`. Below the higher of the two on the lanes disk, yardd clears `target/` of the host's worktrees with no job running each tick before its launches, so a host its disk guard holds still clears, and again before each build takes its slot: closed tickets first, then parked, then live lanes waiting on CI or review; within each, the earliest last job end first. It stops once free space is back above the higher of the two. A `clear_below_gb` under the lanes disk's `min_free_gb` loads but has no effect, and `yard doctor` says so (a worker's `worker.toml` with `--worker <file>`, run on that host). `yard worker` also warns at startup, in the same words, when its `worker.toml` sets `clear_below_gb` under `min_free_gb` | The free-space guard then decides as before: below `min_free_gb` the host is held and `host:<name>:disk` alerts; otherwise the job launches. No new alert |
| Available memory | `min_avail_mem_pct` (default 10): the memory the system says a new process can have, not free memory: `MemAvailable` on Linux; on macOS the free, inactive and speculative pages of `vm_stat` times the page size. A host that caches files shows no free memory while builds still fit | The same |
| Memory pressure, Linux only | `max_mem_pressure` (default none): the 60-second `some` average from `/proc/pressure/memory`. It rises before available memory runs out | The same |
| CPU pressure, Linux only | `max_cpu_pressure` (default none): the 10-second `some` average from `/proc/pressure/cpu`, rounded up. A macOS host has no pressure file, so its heartbeat carries no reading and the guard never fires (below) | The same. Separately from the ceiling, a host that has a reading waits until 30 seconds after the last build started on it, ceiling set or not (below) |
| Threads per check | `build_threads` (default none), in `worker.toml` and `[hosts.<name>]`: each check's `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` unless `check_env` names them; unset, the division below holds | Not a guard: no limit |

Each is a wait condition, `host:<name>:disk`, `host:<name>:memory` or `host:<name>:cpu` (parks.md section 1), so one alert goes to switchyard and nothing parks. A condition opens when the first pass waits on it: a ready ticket would have been placed on the host, or a placed ticket's start or build is held. It counts the tickets placed on the host that it holds, as `host:<name>` does, and closes when the host is back within the limit. A host past a limit with nothing waiting opens no record; its state shows on System and in `yard status` from its reading.

A worker sends its first reading as it connects, and yardd forgets the last one each time it registers. Until the first one arrives the host is offered no ticket and starts no build, and no condition opens.

A host that runs in process has no worker: yardd reads its disks and memory itself each tick, with the same defaults (the lanes disk, `worktrees`, at 20 GB; 10% available memory). Such a host takes the same keys from `[hosts.<name>]`: `[[hosts.<name>.disks]]`, `min_avail_mem_pct`, `max_mem_pressure`, `max_cpu_pressure`, `build_threads` and `clear_below_gb`.

A floor read when a ticket is placed does not stop three link steps peaking together. So a build is admitted by what it needs, each time one starts:

| Rule | Detail |
|---|---|
| Memory | Each running build holds a promise of `build_mem_gb`. A new build starts only while available memory, minus what the running builds may still grow by (each one's promise less the memory it uses now, never below zero), is at least its own `build_mem_gb` plus the floor. The read, the test and the new promise happen under one lock in yardd's build slots for the host, against the host's latest reading, so two builds cannot pass on one reading. Until a build's own memory is recorded (section 6), a running build's whole promise counts. The promise is dropped when the build ends. A build that does not fit waits for its slot as if none were free |
| Disk | The same, with `build_free_gb` on the lanes disk, promised only to a build whose `{slot_dir}` is empty or was just removed by the cap: a warm directory already holds its space |
| Setting them | Section 6 reports each repo's peak memory per build and its build directory's size; the role that owns the host sets the two keys from those. Until they are set, `builds` alone bounds the host |

A check's thread count is its share of the host. Unless the host sets `build_threads` (below), with a `builds` cap set the runner gives each check `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS` of the host's logical cores over its `builds` cap in effect as the check starts (the one placement uses), rounded down and at least 1, unless `check_env` names them: 24 cores over 5 builds gives 4. An entry naming the variable, a bare inherit entry included, wins over the computed value. `worker.toml` gains `check_env`, appended after the repo's, so a small host can set them for itself: an entry `NAME=value` sets the variable, and as it comes later it overrides the repo's. `yard doctor` warns when a host's `builds` times a `*_JOBS` value in `check_env` passes the host's cores; a computed value cannot, so it never warns. This covers the conductor's checks only: `yard slot run` inside a job keeps the job's environment.

### Builds start on measured headroom

A `builds` count set by hand tracks only the work it was tuned for, and each change in what runs (another repo, a release, a repo moving to yard) means tuning it again. So on Linux the host's measured CPU pressure sets the pace, and the counts are safety limits. CPU pressure, not load average, is the signal: load average counts tasks waiting on disk and averages over a minute, while CPU pressure measures the time runnable work waited for a CPU.

| Part | Rule |
|---|---|
| CPU pressure guard | A guard, Linux only: `max_cpu_pressure` (default none), the ceiling on the 10-second `some` average of `/proc/pressure/cpu`, rounded up. The heartbeat carries `cpu_pressure`. Past the ceiling the host takes no new ticket and starts no build; running work goes on. It is a wait condition, `host:<name>:cpu`, as the memory guards are, and a host that runs in process takes the key from `[hosts.<name>]` |
| One start at a time | After a build starts on a host that reads its CPU pressure (Linux), with `max_cpu_pressure` set or not, the next build on that host waits 30 seconds, so the reading it is admitted on includes the last start. A check starts as its slot is taken; a `yard slot run` when its guard claims the slot, and no other build is given a slot while one waits to be claimed. A restart of yardd keeps the time of the host's last start, kept apart from the holds, so a build that has finished and freed its slot within the 30 seconds still spaces the next start |
| Caps | `lanes` and `builds` stay as safety limits. With `max_cpu_pressure` set, the role that owns the host sets them above what the guards allow, and the guards set the pace. Repo caps work as above |
| Threads | The thread rule above gives a check the host's cores over its `builds` cap, which starves each check once the cap is a high safety limit. A host key, `build_threads`, when set, is what each check gets as `RUST_TEST_THREADS` and `CARGO_BUILD_JOBS`, unless `check_env` names them. Unset, that division stands |
| Setting the ceiling | The role that owns the host sets `max_cpu_pressure` below the pressure at which its most load-sensitive check starts failing, from a measured failure or a step test: with builds queued, raise the starts one at a time and read `cpu_pressure` when that check first fails. Section 6 reports `cpu_pressure`, median and 90th percentile per host |
| macOS | There is no pressure file, so a macOS host's `builds` cap sets its pace |

A configured count then changes only when a host's hardware does, not when the work it runs changes.

`max_cpu_pressure` and `build_threads` load from `worker.toml` and, for a host that runs in process, `[hosts.<name>]`; both default to none and change with a reload. `yard status` shows a host held by the CPU pressure guard.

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

`GET /api/system` gives these per repo and host as `repo_hosts[]`, and `cpu_pressure` per host on `hosts[]` (console-api.md). A repo and host with no build but a `cache_suspect` or a `worktree_build_gb` gets its own entry. A build's record is kept 30 days, and longer while its ticket may still merge into the window (its checks count for the ticket), up to 90 days; a build still holding its slot is never dropped, whatever its age. A cap event past 90 days is dropped, except the last, which is the cap in effect where the window begins.

`slot_busy_pct` above 80 with `slot_wait_minutes` rising is the sign the host is the limit, and section 1's table says what one more slot or a shorter check buys.

## Not in this document

Choosing a model by quota. Lanes on the large repo are paced by quota across several providers: a reading per provider when a job is placed, a floor per provider, the next model on the ladder when one has no headroom, and "no reading" treated as unknown, not as empty. Spec 4.4 says the conductor does this; it is not built. It gets its own design.

## Where this shows elsewhere

| Where | Change |
|---|---|
| contracts.md Config | The `[repos.<name>]` keys of section 2; `worker.toml` `[[disks]]`, `min_avail_mem_pct`, `max_mem_pressure`, `max_cpu_pressure`, `build_threads`, `check_env`; the same guard keys in `[hosts.<name>]` for a host that runs in process |
| contracts.md Conductor (t-838) | A merge of main takes main's copy of conflicted generated files and regenerates them; `Git::take_main` |
| contracts.md Config, Conductor (t-948) | `overlap_wait_minutes`; a conflict with an overlapping open ticket ahead waits for it before the repair |
| contracts.md Conductor (t-910) | The regenerate commit's body lists the files that differ from main's copy; `Git::differ_from` |
| contracts.md Config, Conductor (t-863) | `fix_cancel_after_secs`, `fix_cancel_max_fraction`; the fix's pass cancels other tickets' runs and theirs requeue them |
| contracts.md Config, Conductor and Events (t-955) | `split_lines`; the questions step's split and `ticket.split`; the `too_big` park at PR open and `ticket.whole`; `Git::branch_lines` |
| contracts.md Conductor | CI is green by section 4's rule; the merge step judges the checks again; with `ci_verdict`, by `yard/ci` |
| contracts.md Configuration | `[repos.<name>] ci_verdict`, `ci_test_jobs` |
| contracts.md Conductor (t-656) | With `rerun_failed_checks = false`, a failed check asks for no rerun once main is in the branch |
| `src/conductor/` and `src/conductor/event.rs` (t-847) | After the rerun, yardd's own CI fix round and `ci_fix.sent`; the shared-failure park |
| contracts.md Service | Main is red by `main_checks`; the host guards as wait conditions, `host:<name>:cpu` included; `yard caps`; `yard cache clear` |
| `src/conductor/event.rs`, `check.started` | Adds `slot` |
| worker.md section 2, `heartbeat` | Adds `gauges`: `disks[]` (`path`, `free_gb`, `min_free_gb`, `lanes`, `unreadable`), `memory` (`total_mb`, `avail_mb`), `mem_pressure`, `cpu_pressure`, and the floors `min_avail_mem_pct` and `max_mem_pressure` |
| worker.md section 2, `heartbeat` (t-772) | Adds `guards`, as in `register` |
| spec.md 4.4 | "Builds and checks take a slot ..." gains: a build's directory belongs to its slot, and the conductor's check runs in the slot's own checkout |

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-12: builds start on measured headroom | Section 5: the CPU pressure guard row, the wait conditions, the in-process keys, the thread paragraph and "Builds start on measured headroom"; section 6, `cpu_pressure`; "Where this shows elsewhere" |
