# Design: more tickets through CI, with main allowed to be red

This design changes how a ticket meets CI: when it is reviewed, what a red main costs it, what runs locally, who fixes a CI failure, and how builds and tests share a host. It amends pipeline.md, order.md, repos.md section 3 and the fix brief.

## The problem

From 12-13 15:12Z to 12-15 19:18Z, 150 tickets merged with a median of 2.84 h from placement to merge. Their time went to:

| Phase | Ticket-hours |
|---|---|
| Waiting on PR CI | 131.5 (median 0.47 h a ticket) |
| Parked `ci_failed` | 77.4 (35 tickets) |
| Build jobs | 72.4 |
| Fix jobs | 72.4 |
| Review jobs | 35.6 |
| Waiting for a build slot | 34.7 |
| Verify jobs | 22.2 |
| Local check | 16.4 |

Runners are not short: the median wait for a runner was 3 s. The CI time is failures. Of 617 failed PR run attempts (101 runner-hours) on 76 branches:

| Class | Runs | Share |
|---|---|---|
| main's own failures, inherited by the PR | 374 | 61% |
| the PR's own failure | 210 | 34% |
| unknown, flake, infrastructure | 33 | 5% |

So three things cost the most: a red main fails every PR that runs while it is red; a PR's own failures cost a CI round each, and a review that asks for changes costs another; and a failed run is followed by a park, not a fix.

## What this design sets

1. A verdict job decides a PR's CI. Failures main already has do not fail a PR.
2. Review comes before the first push. CI runs on a reviewed head.
3. A CI failure starts a fix-CI job at once, with its own brief.
4. The local check catches what CI would: every cheap check, and the tests of the modules the change touches.
5. Builds and tests take separate slots, so a host runs more of both without overloading.
6. A red main's fix may take a lane from another ticket, and may cancel CI runs that keep it from a runner.

The CI and local-check changes that need no yard code are already made or in flight: `--no-fail-fast` everywhere tests run, the file-size check blocking in CI and locally, the console check and the eval unit test run locally when their paths change, nextest in CI with its JUnit report, and two flaky tests quarantined. Test speedups are tickets t-851 to t-856.

## 1. The verdict job decides a PR's CI

### Main's known failures, published

yardd already reads main's failing tests from main's newest red run (order.md section 4, "Main's known failing tests"). It publishes that list as a repository variable, `YARD_KNOWN_FAILING`: the commit of main it was read from on the first line, then one exact test name per line. yardd writes it with its App token whenever the list changes, and writes only the commit line when main turns green. A workflow reads it as `${{ vars.YARD_KNOWN_FAILING }}` with no checkout and no credential, and a run, or a rerun of one job, reads the value current when its job starts. A variable holds up to 48 KB, room for some thousands of test names; a list past that is cut and the verdict fails closed on any test not in what was written.

Writing a variable needs the App's Variables write permission, which the owner grants. A lane's token cannot write it, and no push to the repo can, so a lane cannot add its own failure to the list.

Rejected: a file on a branch of the repo. It is readable without a credential too, but anything that can push a branch could rewrite it, and it adds a fetch and a history of commits nobody reads. Rejected: committing the list on main. A commit to main moves every PR's base.

### The job

Every PR workflow ends with one job, `verdict`, that needs every other job and runs whatever their results (`if: always()`). It is the only required check. It reads:

- each test job's JUnit report, uploaded as an artifact by that job whether it passed or failed;
- each job's result;
- `YARD_KNOWN_FAILING`, as it is when the verdict job starts.

It passes only when all of these hold:

1. Every job that is not a test step passed: build, clippy, fmt, file size, the source-scan scripts, the console check.
2. Every test job uploaded its report, and the report covers every test binary the job ran. A binary that did not build, crashed, or timed out leaves tests unrun, and unrun tests are not passes: the verdict fails and names the binary.
3. Every failed test is on the list by exact name.

It prints each failed test with "known on main at <commit>" or "new". A pass with known failures adds a line to the job summary naming them, which yard copies to the PR body.

### Rerunning only the verdict

When a PR's run finished red before main's break was known, yard reruns the verdict job alone (`POST /actions/jobs/<id>/rerun`), not the run. It does so when the list grows and an open PR's last verdict failed only on tests now on it.

UNVERIFIED: that a rerun of one job reads the artifacts of the jobs it needs from the earlier attempt. If it does not, the verdict falls back to rerunning the failed test jobs, which nextest with `--no-fail-fast` makes no longer than a normal run.

### What it costs

A PR that breaks a test main already fails, in a new way, merges. The fix of main's break then fails on it, and the fix ticket sees it. This is the price of not failing every PR on main's break, and it is bounded by how long main stays red.

### Merges while main is red

The verdict only helps if a green verdict may merge while main is red, so yard's repo sets `red_main_holds_merges = false` (order.md section 4). The `main_red` wait stays: a head whose failures yard's own read finds all on main waits rather than going to a fix. With the verdict it rarely waits, because its verdict is green.

## 2. Review before the first push

The default pipeline becomes:

```
questions → diagnose (bugs) → build → check → review → publish → wait_ci → merge
                                        ↑          │ findings       │ fail
                                        ├── fix ←──┘                │
                                        └──────── fix_ci ←──────────┘
```

`review` is still two nodes in a row, `code` then `behaviour`. A fix leads to `check` and then to `review`, whose scoped verify reads the fix. A fix-CI job (section 3) does the same. After the verify approves, `publish` pushes and `wait_ci` waits.

Most reviews ask for changes. Today each costs a CI run on a head that will change; after this, CI runs once on a head the reviewers approved, and again only for a CI failure.

The merge rule does not change: the merge node merges only a head on which every required check passed and every review node is approved for that head. What changes is how load proves it. pipeline.md's rule "an edge into a `review` node that a path reaches without passing the `pass` outcome of a `wait_ci` node" is refused, is replaced by: on every path from a node that can change the tree to a `merge` node, there is a `check`, a `review` and a `wait_ci` node. Together with the merge node's own guard on the head this keeps "passed CI and an approving review on the head that merges", which is what the old rule protected.

A clean merge of main into the branch, which `wait_ci` makes when the PR conflicts, keeps the reviews as today (conductor-holes.md section 4). A repaired merge gets its `merge` review as today.

The PR opens later, at `publish` after review. Nothing reads a PR before then.

## 3. A CI failure starts a fix-CI job

`wait_ci` `fail` becomes an edge to a new job node, `fix_ci`, with brief `fix-ci`. Inside `wait_ci` the engine keeps what it does now first: one rerun of failed jobs per commit, the flake record, a merge of main and its repair. Only a failure that stands after those leads to `fix_ci`. The `ci_failed` park stays for the limit below, not for every failure.

The fix-CI brief differs from the review-findings fix brief in what it is given and in its steps:

- Given: the failed jobs, each failing test by name, the failing lines of each log, the verdict's "new" list, and main's known failures.
- Steps, in order: classify each failure (the change's own, main's, or a flake); reproduce each failing test of the change's own locally, through `yard slot run`; name the cause in the handoff before changing code; change the code; run each failing test again, by exact name, and name the result.
- A failure it classifies as main's or a flake ends the job `blocked` with that class, and the ticket waits as it would for `main_red`, or reruns once.

From the second `fix_ci` round on the same failing test, the brief adds the earlier rounds' handoffs: what was tried, the `rejected` and `traps` fields. At the third failure of the same test, the round runs the diagnose brief first, which names and proves the cause without changing code, and the fix-CI job after it is given that diagnosis.

`fix_ci` carries `limit = { alert = 3, park = 5, reason = "ci_failed" }`.

The review-findings fix brief keeps its job and drops "The whole suite runs on main after merge, not before", which stopped being true when PR CI came back.

## 4. The local check catches what CI would

The local check runs, on the slot's checkout of the head:

- every check CI runs that takes seconds: the repo-checks scripts (leak scan, deploy, briefs, fixtures, hermetic), fmt, the file-size check (blocking; the ceiling raise of pipeline.md section 5 still applies);
- the source-scan tests moved out of `cargo test` into scripts (below);
- clippy;
- the build of every test target;
- the tests of the modules the change touches, chosen from the diff;
- the app's live tests when the change touches yard's service or wire types;
- the console check when `console/`, `console-api.md` or `app.md` change, and the eval unit test when `eval/` changes.

Measured against 26 PR-own CI failures, the tests of the touched modules caught 25, at a median of 46 s. The one miss was a change to yard that broke the app's live tests, which the live-tests rule above covers. The full suite stays in CI: it takes 7 to 14 minutes on a lane host, which the hosts' slots cannot carry for every check.

Source scans written as tests (the hermetic lint, `this_tree_passes`, the migration-version check) read the source tree, not the code's behaviour. As scripts they run in seconds without a build, before the build starts, locally and in CI and in `merge_check`; their test bodies move to the scripts unchanged in what they refuse.

## 5. Builds and tests take separate slots

A build slot today is held from the start of the build to the end of the tests. The tests use the slot's directory but not the compiler's memory and CPU in the same way, and on the slowest host most of a check is tests.

### The two pools

| Pool | Holds | Cap | Directory |
|---|---|---|---|
| Build slot | The compile: `cargo nextest archive` (or `cargo test --no-run`) | Today's `build_slots`, with today's memory, disk and CPU guards | The slot's directory, as today |
| Test slot | Running an archive | New `[hosts.<h>] test_slots`, and `test_threads`, passed as `NEXTEST_TEST_THREADS` | The test slot's own directory, where the archive is unpacked |

A check takes a build slot, archives, frees it, then takes a test slot and runs the archive there. The build slot is free for the next compile while the tests run.

The archive is copied out of the build slot's directory before the build slot is freed. Running test binaries from the build slot's directory after freeing it would let the next build rewrite them under a running test.

Tests that build things themselves stay in the build slot: a test that calls `cargo` (`yard_binary()` today, until t-851 makes that a no-op; the sccache probe) is listed in a repo key, `build_slot_tests`, and runs in the build phase.

A host's CPU guard counts both pools: a test slot's promise is `test_threads` cores, a build slot's is today's. A test slot is not given while the host is over its CPU ceiling, the same rule builds have.

### Which slot a ticket gets

A ticket prefers the build slot its last build used, if that slot is free when it asks, because the slot's directory already holds most of its build. It never waits for that slot: when it is taken, the ticket takes any free one and pays the larger rebuild. Test slots have no preference.

### Jobs

A build or fix job's `yard slot run` keeps one slot for its command in this design: a job's tests are the narrow ones, a minute or less, and yard cannot split a command it does not understand. `yard slot run --test` is reserved for a later change once the measures show jobs waiting on build slots behind each other's tests.

### Order of tests

A check after a failed round runs the tests that failed last round first, then the rest, so a fix that did not work fails in seconds.

## 6. A red main's fix goes first, for a lane and for a runner

order.md section 4 already makes a `fixes_main` ticket urgent, first in order, first for a build slot, and able to start over a host's lane cap up to the worker's `capacity`. This adds two things.

### It may take a lane

When no host that serves the repo has a free lane and none is under its `capacity`, the fix takes a lane from a running ticket. The victim is, in this order of preference:

1. a ticket in `wait_ci`, or waiting on a review job that has not started, on any host: it holds a lane but no local resource;
2. otherwise the running ticket last in the order of order.md section 3 whose job holds no build slot.

The victim is not stopped mid-job when the first kind exists. A victim's lane is released; the ticket goes back to the ready list as started, so it takes the next free lane before unstarted work, and its state (branch, PR, wip ref) carries it on. A job stopped to free a lane is stopped as a stop does today, with its wip saved, and is not a round. `ticket.evicted` {`by`, `for`} records it. A `fixes_main` ticket is never a victim.

This replaces order.md section 3's "A running ticket is never stopped or held for another" with that rule plus this one exception.

### It may cancel CI runs ahead of it

When a `fixes_main` ticket's CI job has waited for a runner for more than 60 s, yard cancels other PRs' runs to free runners, least finished first, as many as the fix's waiting jobs need, and never one that has run past half of its workflow's median duration, nor one of another `fixes_main` ticket. Today runners free within seconds, so this rarely fires.

A cancelled run is not a failure: no fix round, no rerun count, no `ci_failed`. yard reruns it once the fix's jobs have all started, and records `ci.cancelled_for_fix` {`run`, `for`} and `ci.requeued`.

## 7. Measures

From the store, weekly, against the four weeks before:

- CI runs per merged ticket, and runner-hours per merged ticket.
- Ticket-hours parked `ci_failed`, and `fix_ci` rounds per merged ticket.
- Verdict passes with known failures, and how many of those tests the fix of main later found broken in a new way (the masking cost).
- Local checks passed whose head then failed CI on a test of a touched module (the scoped tests' miss rate).
- Wait for a build slot and for a test slot, per host.
- Evictions and CI cancellations for a fix, with the time each saved the fix.

## Contract changes

- pipeline.md section 1: the default pipeline above; the load rule on `review` edges replaced; node `fix_ci` and brief `fix-ci`; `wait_ci` `fail` is an edge.
- pipeline.md section 5: "Narrow locally, full in CI" says what section 4 lists; the job paragraph loses "The whole suite runs on main after merge".
- order.md sections 3 and 4: eviction and CI cancellation; `red_main_holds_merges = false` for yard's repo.
- repos.md section 3: test slots, the archive, slot preference, `build_slot_tests`.
- worker.md section 6: test slots in the slot order and the CPU guard.
- contracts.md Events: `ticket.evicted`, `ci.cancelled_for_fix`, `ci.requeued`, `verdict.passed_known` {`tests`, `main_commit`}, `test_slot.*` as `build_slot.*`.
- settings.md: `test_slots`, `test_threads`, `build_slot_tests`.
- briefs: `fix-ci.md` new; `fix.md` loses its stale line.
- The App: Variables write on the repo. `.github/workflows`: the `verdict` job; JUnit artifacts from every test job; the required check becomes `verdict`.

## Open

- Whether a single-job rerun reads earlier attempts' artifacts (section 1).
- The size of a nextest archive for yard with 26 integration binaries, and how long copying it takes; t-856's merge into one binary shrinks it.
- Whether the module choice from the diff should run as a script in the repo (`check` command) or as yard config. A script keeps yard ignorant of cargo, which repos.md section 3 holds to.
