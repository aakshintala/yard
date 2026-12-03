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

Local checks per ticket: one after the build, one per fix round, and one each time main is merged in before a rerun. The narrower builds that jobs run in their own sessions come on top (section 3) and are not in the figure. Yard's first 14 merged tickets averaged 1.4 fix rounds, so about 2.5 checks a ticket is the planning figure.

Tickets a day that `B` build slots can check, when a check takes `T` minutes and slots are busy all day: `B × 1440 / (2.5 × T)`.

| Check time `T` | 1 slot | 2 slots | 4 slots |
|---|---|---|---|
| 5 min | 115 | 230 | 460 |
| 20 min | 28 | 57 | 115 |
| 40 min | 14 | 28 | 57 |

So at 30 merges a day:
- One build slot is not enough for any check over about 19 minutes.
- Four slots carry a 40-minute check with half the slots' time to spare, and no more than that. A base run after each failed check (section 3) and a queue that is never perfectly full both eat into it.
- Check time is the lever. Halving it is worth as much as doubling the slots, and slots are bounded by the host's memory.

What makes a check slow that yard controls: each lane's worktree has its own build directory, so a lane's first check compiles the whole workspace from nothing. Section 3 removes that.

UNVERIFIED: 2.5 checks a ticket for a large repo; the figure comes from 14 tickets of a small one. Section 6 measures it.

## 2. Settings a repo owns

`[repos."<owner>/<name>"]` gains the keys below. Each falls back to the global value, or to the default shown, so a config that sets none behaves as today.

| Key | Default | Use |
|---|---|---|
| `check_timeout_secs` | `[jobs] check_timeout_secs` | The check's timeout for this repo |
| `base_timeout_secs` | `check_timeout_secs` | The base run's own timeout (section 3) |
| `check_env` | `[jobs] check_env` | Environment for this repo's checks; takes the placeholders of section 3 |
| `failed_test_pattern` | The libtest line, `test <name> ... FAILED` | A regular expression with one capture group, the test's name, matched against each line of a failed check's log. A pattern that does not compile, or has no group, fails config load |
| `required_checks` | `[]` | Names of the checks a pushed head must have before CI counts as green (section 4) |
| `main_checks` | `required_checks` | Names of the checks that decide whether main is red (section 4) |
| `lanes`, `builds` | none | This repo's ceiling on each host, under the host's own cap (section 5) |

Briefs gain the placeholder `{{base}}`, filled with the repo's `base_branch`. `briefs/review.md` and `briefs/review-behaviour.md` use it where they name `main`.

`yard ticket new` refuses a repo the config does not name, naming the configured repos. The dispatcher logs once, and lists in `yard status`, each open ticket whose repo is not configured.

Rejected: a config file per repo, checked in to that repo. A lane could then change its own check and its own required checks in the diff it is asking to merge.

## 3. Build directories belong to slots, not lanes

A check runs while holding one of the host's build slots, and a slot runs one check at a time. So a build directory per slot is never used by two builds at once, and it stays warm from one ticket's check to the next.

`check_env` values take two placeholders, filled when the check starts:

| Placeholder | Value |
|---|---|
| `{slot}` | The number of the build slot the check holds, from 1 |
| `{cache}` | `<worktrees>/.cache/<owner>/<name>`, a directory the worker makes, on the lanes disk |

A Rust repo sets `check_env = ["CARGO_TARGET_DIR={cache}/target-{slot}"]`. Yard knows nothing about cargo; any build tool with a cache directory uses the same two placeholders.

| Effect | Detail |
|---|---|
| Time | A check compiles what the ticket changed against the slot's last build, not the workspace from nothing |
| Disk | `builds` build directories per repo per host, not one per lane. A parked ticket's worktree holds source only |
| The base run | After a failed check, the base branch is checked out to one worktree per repo, `<worktrees>/.base/<owner>/<name>`, reused across runs, and built in the same slot's directory under `base_timeout_secs` (#184, D17) |
| Cleaning | `yard cache clear --repo <r> [--host <h>]` removes the directories while no check of the repo runs on that host. `yard status` reports free space on each host's lanes disk |

A model job also builds: a build or fix job runs the narrowest tests for its change, and a merge-repair job runs the full check, each inside its own session. Today those builds hold no slot and use the worktree's own build directory, so on a large workspace each is a compile from nothing that the build cap does not count. They go through a slot too:

| Rule | Detail |
|---|---|
| The command | `yard slot run -- <command>`, on the job's PATH. It waits for a build slot on the job's host, runs the command with the repo's `check_env` filled for that slot, and frees the slot when the command ends or after `check_timeout_secs` |
| The briefs | Every brief that tells a job to build or test tells it to do so through `yard slot run` |
| Without it | A job that runs its build tool directly still works, in its worktree's own directory, outside the cap. `yard slot run` is the fast path, not a fence. The System tab counts builds started each way (section 6), so a brief that is ignored shows |

Rejected: one shared build directory per repo. Two checks at once would wait on its lock, which makes every extra build slot worthless. Rejected: a build directory per lane, kept warm. With a dozen lanes it is a dozen copies of the largest thing on the disk.

UNVERIFIED: that a slot's directory, reused across branches, gives the same check result as a clean build. Cargo's fingerprints are meant to guarantee it. The test: for the first week, CI on the pushed head is the clean build; a check that passes locally and fails the same test in CI with no flake record is counted on the System tab as `cache_suspect`, and the first one is investigated before the count is trusted.

## 4. Which checks count

| Question | Rule |
|---|---|
| When is a pushed head's CI green | Every name in `required_checks` is present and passed, and no check on the head is pending or failed. With an empty list, as today: the checks that exist have all passed, and there is at least one |
| At the merge step | The checks are read and judged again; a pending one waits and a failed one goes to the rerun path (#171) |
| When is main red | A check named in `main_checks` failed on main's head. A check that is still running is not red (#164). A failed check outside the list is not red |
| A red check outside `main_checks` | One `alert` to flywheel per check name per day, naming the run. Main is not held |

A repo that runs only some jobs on the pull request and the rest after merge lists the pull-request jobs in both keys. Its after-merge jobs then alert a role and do not stop the factory; a role that judges one serious pauses launching itself.

`yard doctor` (issue #178) compares `required_checks` with the base branch's ruleset and reports names in one and not the other. It does not change either.

Rejected: reading the required checks from the ruleset alone. A repo may require fewer checks than it wants yard to wait for, and the ruleset says nothing about which checks make main red.

## 5. Sharing a host between repos, and guarding it

| Cap | Where set | Meaning |
|---|---|---|
| Host | `[hosts.<name>] lanes`, `builds`; the worker's `capacity`; flywheel through `yard caps` | Everything on the host, as today |
| Repo on a host | `[repos.<name>] lanes`, `builds` | This repo's most on any one host. A repo with no value may use the whole host |

The dispatcher places a ticket only when both the host's cap and the repo's have room. A small repo sharing a host with a large one sets nothing; the large one's ceiling is what keeps a slot free for the small one.

`yard caps --host <h> --lanes <n> --builds <n>` changes a host's caps while the service runs (#184, D25); it is flywheel's and admin's.

Two guards stop a full host from taking more work. The worker reports both numbers in each heartbeat:

| Guard | Config, in `worker.toml` | Effect below the floor |
|---|---|---|
| Free space on the lanes disk | `min_free_gb` (default 20) | The host is offered no new ticket and starts no check; running work goes on |
| Free memory | `min_free_mem_pct` (default 10) | The same |

Each is a wait condition `host:<name>:disk` or `host:<name>:memory` (parks.md section 1), so one alert goes to switchyard and nothing parks.

A check's own thread count is the repo's business: it sets `CARGO_BUILD_JOBS` or its test runner's thread variable in `check_env`. `worker.toml` gains `check_env`, appended after the repo's, so a small host can lower them for itself.

## 6. What to measure

`GET /api/system` gains, per repo and host, over the last 7 days:

| Field | Meaning |
|---|---|
| `checks_per_ticket` | Local checks per merged ticket: mean and 90th percentile |
| `check_minutes` | Median and 90th percentile time of a check, and of a base run |
| `slot_busy_pct` | Share of the time the host's build slots were held |
| `slot_wait_minutes` | Median and 90th percentile time a check waited for a slot |
| `cache_suspect` | Section 3's count |
| `job_builds` | Builds jobs ran through `yard slot run`, and their slot minutes, so section 1's arithmetic can count them |

`slot_busy_pct` above 80 with `slot_wait_minutes` rising is the sign the host is the limit, and section 1's table says what one more slot or a shorter check buys.

## Contract changes

| Where | Change |
|---|---|
| contracts.md Config | The `[repos.<name>]` keys of section 2; `worker.toml` `min_free_gb`, `min_free_mem_pct`, `check_env` |
| contracts.md Conductor | CI is green by section 4's rule; the merge step judges the checks again |
| contracts.md Service | Main is red by `main_checks`; the two host guards as wait conditions; `yard caps`; `yard cache clear` |
| contracts.md Events, `check.started` | Adds `slot` |
| worker.md section 2, `heartbeat` | Adds `free_gb`, `free_mem_pct` |
| spec.md 4.4 | "Builds and checks take a slot ..." gains: a check's build directory belongs to its slot |

## Tickets

Each is filed by the coordinator. S1 and S2 take the place of #184's D15, D16, D18 and D19; S3 takes D17; S5 takes D25. #171 and #164 stand as filed and S4 depends on them.

### S1. Per-repo check settings

Done when:
- [ ] `[repos.<name>]` takes `check_timeout_secs`, `base_timeout_secs`, `check_env` and `failed_test_pattern` with the fallbacks of section 2; a bad pattern fails config load.
- [ ] `{{base}}` is filled in every brief and both review briefs use it.
- [ ] Tests: a repo with `check_timeout_secs = 5400` loads and its check gets that timeout; a review for a repo with `base_branch = "develop"` names `origin/develop`; a pattern for another runner's failure line names the failed test.

### S2. A ticket's repo must be configured

Done when:
- [ ] `yard ticket new --repo` refuses an unconfigured repo; the dispatcher logs each skipped ticket once and `yard status` lists them.
- [ ] Tests: both.

### S3. Build directories per slot, and one base worktree per repo

Depends on: S1.

Done when:
- [ ] A check is given its slot's number; `{slot}` and `{cache}` are filled in `check_env`; `check.started` carries `slot`.
- [ ] The base run uses `<worktrees>/.base/<owner>/<name>`, reused, in the failed check's slot, under `base_timeout_secs`.
- [ ] `yard cache clear` exists and is refused while a check of that repo runs on that host; `yard status` shows free space on each host's lanes disk.
- [ ] `yard slot run -- <command>` takes a slot on the caller's host with the lane's token, fills `check_env`, and frees the slot at exit or timeout, also when the caller dies; the build, fix and merge briefs name it.
- [ ] Tests on the fake runner: two checks at once get different `{slot}` values and a later check reuses one; `yard slot run` waits while every slot is held and its slot is freed when its caller is killed; two failed checks in a row reuse one base worktree.

### S4. Required checks and main's checks

Depends on: #171, #164.

Done when:
- [ ] `required_checks` and `main_checks` follow section 4, with the alert for a red check outside `main_checks`.
- [ ] Tests in `position.rs` and the dispatcher: a head with one passed check and a required one missing waits; main with a failed check outside `main_checks` is not red and raises one alert; one inside it is red.

### S5. Caps per repo and at run time; host guards

Depends on: parks.md P2 for the wait conditions.

Done when:
- [ ] `[repos.<name>] lanes` and `builds` hold per host; `yard caps` changes a host's caps with no restart.
- [ ] The worker's heartbeat carries `free_gb` and `free_mem_pct`; below a floor the host is offered no ticket and starts no check, as a wait condition.
- [ ] `worker.toml` `check_env` is appended to the repo's.
- [ ] Tests on fakes: a repo at its ceiling leaves a host slot for another repo; a host below `min_free_gb` gets no placement and one alert, and placement resumes when space returns.

### S6. Check and slot measures

Depends on: S3.

Done when:
- [ ] `GET /api/system` returns the fields of section 6 per repo and host, and the System tab shows them.
- [ ] Test: a store with known checks and slot holds gives the expected figures.
