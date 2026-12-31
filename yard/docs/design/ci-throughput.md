# Design: more tickets through CI, with main allowed to be red

This design changes how a ticket meets CI: who decides a PR's CI, when the PR is reviewed, what runs locally, who fixes a CI failure, how builds and tests share a host, and what a red main's fix may take from other tickets.
It amends pipeline.md, order.md, repos.md, review-rounds.md, identities.md, worker.md, contracts.md and the fix brief; the list is at the end.

## The problem

A red main can fail otherwise good PRs; a PR's own failures and changes after review each cost a CI round.

## What this design sets

1. yardd decides a PR's CI and posts it as the `yard/ci` status.
   Test failures main already has do not fail a PR.
2. Review comes before the first push.
   CI runs on a reviewed head.
3. A CI failure starts a fix-CI job at once, with its own brief.
4. The local check catches what CI would: every cheap check, and the tests of the modules the change touches.
5. Builds and tests take separate slots, so a host runs more of both without overloading.
6. A red main's fix may take a waiting ticket's lane, and may cancel CI runs that keep it from a runner.

Already on main (c42ffd00): `--no-fail-fast` in the app's tests, the console check and the eval unit test run locally when their paths change, and two flaky tests quarantined.
Test speedups are tickets t-851 to t-856.
Nextest in CI with JUnit reports is in flight and is a prerequisite of section 1.

## 1. yardd decides a PR's CI

### The verdict

When every Actions run that a PR's head started has finished, yardd reads each run's jobs and their conclusions, and downloads the JUnit report each test job uploads.
It posts the result on the head as the commit status `yard/ci`, through the reviewer App, which already posts `yard/review` and holds the statuses permission (identities.md section 5).
No permission widens.

`yard/ci` is `success` only when all of these hold:

1. Every run of every workflow on the head finished.
   A run cancelled, queued or in progress means no verdict yet; yardd posts `pending` and waits.
2. Every job that is not a test job ended `success` or `skipped`: build, clippy, fmt, the source-scan scripts, the console check, the app job.
   A skip is trusted because the workflow files that decide it are held paths (below).
3. Every test job uploaded its report, with the list of test binaries it built, and the report has a result for every binary on the list.
   A binary that did not build, crashed or timed out leaves tests unrun, and unrun tests fail the verdict, naming the binary.
   A test job that failed with no failed test in its report fails the verdict.
   When that job's log holds `quarantine-skips.sh --check-listed`'s line `quarantine-skips: error: scripts/quarantine/<ws>/<test> names no test`, the failure is named `stale quarantine entry scripts/quarantine/<ws>/<test>` instead, once per entry: a renamed or deleted test whose entry the branch left (t-1252).
   It is no test, so the failure groups count it on no ticket, and wait_ci sends it straight to the fix with no merge of main or rerun (pipeline.md, "wait_ci").
   yardd reads the head's failed logs for it only when a test job failed; a log it cannot read leaves the plain failure.
4. Every failed test is one main fails now, by its full identity: workflow, job, binary and test name.
   A test that passed on a nextest retry counts as the repo's `flake` setting says, and records `flake.seen` as today.
5. On a ticket marked `fixes_main`, none of the tests it was filed for failed.
   Its target tests are never forgiven, so a fix that does not fix them cannot merge (D-552-1 names them).

The status's description names what was forgiven: "passed; 2 tests known failing on main at <commit>", or the first new failure.
The ticket's record and the PR body get the full list.

After a CI rerun, only an original failure absent from the head's latest verdict failures and forgiven list is a flake sighting; a forgiven failure neither files nor reopens a flake ticket.
Log-derived names are compared to verdict identities by their bare test name.
With `flake = "fail"`, a rerun with a passing test still parks, but one whose named failures all remain forgiven passes without a flake park.
Without a verdict, reruns keep their existing behavior.

A failed job whose log names no test is sighted and filed as `job:<workflow>/<job>`, except an aggregate job that failed only because a job it needs did not succeed, when that job is named in the same attempt.
yard reads this from the aggregate's log: every step with an error either lists needed results (`tests: cancelled`), each failed or cancelled one named; or is `merge-parts.py` reporting only named parts (or the missing list of a named `build` or `app-build`); or is the quarantine check finding no test list after that.
Any other error keeps the job filed: the lint or root checks it runs itself, a problem in merging complete reports, a report missing from a part that succeeded, or a log that cannot be read.

### What "main fails now" means

main's failing tests are read the way order.md section 4 reads main ("Which run decides main"), test by test from main's runs' JUnit reports, by the same identity.
A test is on the list when it failed on main's newest decided head.
When main's newest head is still running, the last decided head's list stands.

The verdict is computed again at the merge, against main's list with the run-list freshness in order.md section 4, from the reports yardd already stored.
A PR whose failures were forgiven while main was red, and are not on main's list at the merge, does not merge: `wait_ci` merges main into the branch and waits on CI again, as it does when main moves.
A forgiven failure that was main's goes away with the merge; one that was the PR's own then fails as new and goes to `fix_ci`.

### What a lane cannot change

The verdict's logic lives in yardd, out of a lane's reach.
Its inputs are the workflow files, already held (a push that changes `.github/workflows/` parks `workflow_edit`), and two paths that decide which tests run and how they are retried: `.config/nextest.toml` and the quarantine directory `yard/scripts/quarantine/` (one file per entry, held as a prefix).
A push that changes either is held the same way.

### What yard reads as green

For a repo with `ci_verdict` set (below), a head's CI is green when `yard/ci` is `success` on it, and red when it is `failure`; the checks' own conclusions no longer decide.
The `main_red` wait and its comparison of failed check names (contracts.md, Service, the line on a pushed head whose failed checks all fail on main) do not apply: the verdict already compares test by test, so a failure it does not forgive is the PR's own and goes to `fix_ci`.
The repo sets `red_main_holds_merges = false`, since a red main no longer says anything about a PR whose verdict passed.

main's own red state is read as today, by `main_checks`, which names the real jobs; `yard/ci` is never posted on main.

The ruleset requires `yard/ci` and `yard/review`, in place of the workflow jobs.

### Which PRs get `yard/ci`

In a repo with `ci_verdict` set, yardd posts `yard/ci` on every open PR against the repo's base branch whose head branch is in the repo itself, ticket or not: a design docs PR, a workflow PR pushed by hand, a coordinator's PR.
Without it, the ruleset above would block every PR no ticket made, and merging one would take the owner's admin merge (t-1013).

- A ticket's PR (its head branch is an open ticket's) gets its verdict from the ticket's pass, as below.
- Any other PR gets the same verdict from its head's runs, decided by the dispatcher once a minute per repo, and posted when the head's runs have all ended.
  While a run goes on, or when a read fails, nothing is posted, so a PR whose CI never ran gets no status, and is read again next minute without an error or an alert.
  A verdict is posted again only when its state, its description or the head's runs change.
  The last one on each PR is kept in the store (`hand_verdicts`), dropped once the PR closes, so a later read on the same runs downloads no artifact again.
- A PR from a fork gets no `yard/ci`, and yardd reads none of its runs or artifacts: it is triaged first and merged by hand if wanted.

### Settings

`[repos.<name>] ci_verdict`: unset, yard reads the checks as today.
`"known_failing"`: the verdict above.
`"strict"`: yardd still computes and posts `yard/ci`, and any failed test fails it, which is the fallback if forgiving turns out to cost too much (section 7) or the verdict itself is wrong.
Changed with `yard config reload`.

### What it costs

- A PR that breaks a test main already fails, in a new way, merges while main is red.
  The full identity keeps it to that one test.
  Section 7 counts these, and the coordinator moves the repo to `"strict"` when they pass its bar.
- The tests are no longer enforced by GitHub on its own: the required status is yardd's judgment of them.
  A bug in the verdict could pass a broken PR.
  The rules above fail closed on everything they cannot read; the verdict's code gets tests for each rule.
  A verdict bug that fails every PR also fails the PR that fixes it: the coordinator then sets `"strict"`, or, if the verdict cannot post at all, points the ruleset back at the workflow jobs, as a break-glass change.
- yardd down, or an artifact download failing, means no status and no merge.
  The ticket waits `ci` with "no verdict: <why>".
- One artifact download per test job per run: at about 100 runs a day, a few hundred API calls.

### Prerequisites

The verdict is not turned on until both workflows run their tests with nextest, upload a JUnit report and the binary list from every test job whether it passed or failed.
Yard's CI nextest profiles terminate a test after five 60-second slow periods and record it as a JUnit failure; the other tests continue (repos.md).

What each test job uploads, and how yardd finds it (D-858-1):

- One artifact per test job, named `<suite>-junit-<os>`: `yard-junit-linux` from yard.yml, `yard-junit-macos` from yard-macos.yml, `app-junit-linux` from app.yml.
  It holds `junit.xml`, nextest's JUnit report from the `ci` profile (`target/nextest/ci/junit.xml`), and `binaries.json`, the output of `cargo nextest list --message-format json` run with the same profile, filter and features as the run.
  That full listing names each test and whether the filter matches it, so the binaries yardd expects a result from are those with at least one matching test: a binary with no tests, or none the filter leaves, is not expected (t-950).
  The binaries-only listing named every binary built, `yard::bin/yard` among them, and failed passing PRs.
  yardd still reads that older shape, expecting a result from every binary on it.
  A test job whose scope step skips the suite (yard.yml for a change to docs only, app.yml for a change to docs only or to nothing under `app/`, `yard/` or app.yml, section 1, "The split") uploads the artifact with an empty report, zero tests and no binary, so its skip is never a missing artifact (pipeline.md, "Already on main").
- A test's identity is (workflow, job, nextest binary-id, test name).
  The JUnit testsuite's name is the binary-id.
- Which artifact is which job's is declared per repo next to `main_checks`: `ci_test_jobs`, a list of `{ job, artifact, parts }`, with `parts` an optional list of job names defaulting to empty.
  A part name cannot occur twice or also name a test job.
  yardd does not guess from names.
  A failed part adds no separate failure only when its test job failed in the same run; that job's artifact holds the part's results and identities keep the test job's name.
  A failed part beside a missing, skipped or successful test job, or a part ending otherwise than success, skipped or failure, is an unforgiven job failure.
  Parts upload nothing yardd reads.
  With no parts in a run the verdict is unchanged; rerunning failed jobs still reruns failed parts and their dependants.
  A test job on that list that ran with no such artifact fails the verdict (rule 3); a job not on the list or named as a part is held to rule 2.

### The split

One Linux machine took about 26 minutes over a pull request, 22 of them in the tests.
On pull requests and main pushes yard.yml runs these jobs at once, each on a standard `ubuntu-latest` runner (t-2306, t-3165):

| Job | What it runs | Waits for |
|---|---|---|
| `build` | `cargo nextest archive`, once, and the full test list | |
| `tests (1)` to `tests (8)` | one part of the suite each, `--partition hash:<n>/8`, from the archive | `build` |
| `root` | the two reruns as root and with a lane user, from the archive | `build` |
| `lint` | clippy, fmt, repo-checks, the quarantine check, the console's checks and contract, eval | |
| `check` | no check of its own: joins the parts' reports, holds the quarantine entries against the full list, and passes only if every job above ended `success` | all of them |
| `arm-build` | on main only, build the ARM archive and test list without a cache | |
| `arm-tests (1)` to `arm-tests (8)` | on main only, run one ARM part each without browser setup | `arm-build` |
| `check-linux-arm64` | on main only, join ARM reports and fail for any missing, failed, skipped or cancelled part, or missing or duplicate result | `arm-build`, `arm-tests` |

On pull requests **and main**, app.yml runs the app's suite in four parts (t-3167):

| Job | What it runs | Waits for |
|---|---|---|
| `app-build` | the test archive and full filtered test list | |
| `app-tests (1)` to `(3)` | the non-`live-build` tests, `--partition hash:<n>/3` | `app-build` |
| `app-tests (4)` | the `live-build` group, after building its live-test programs | `app-build` |
| `app-lint` | fmt, clippy, the two Python tests, the web build and browser test | |
| `app` | joins reports, checks quarantine entries against the list and requires every job above to succeed | all of them |

The live filter is read from the group's nextest override, so group membership and part selection cannot drift.
Each part unpacks the archive over its checkout at the build path and is itself red when its tests fail.
The aggregate runs even after a failed, skipped or cancelled job and fails unless all succeeded.
A scope skip leaves all jobs running with their checks skipped and `app` uploads an empty report.
The merged `app-junit-linux` retains the two files and test identities of the original job; `merge-parts.py` accepts the app's separate artifact prefix.
Only main saves caches: the archive build owns `web-quick`, lint owns its own key, and part 4 saves the live dependencies without yard's crates.
Main also publishes the tested release web bundle and warms the quick web cache.
The live `ci_test_jobs` setting must name the four parts before the split merges.

- `check` stays the one required job.
  It runs whatever the others ended as (`always()`), since GitHub takes a skipped required check as passed; a job that failed, was cancelled or was skipped fails it.
- A docs-only change runs every job with its Rust steps skipped, and `check` uploads the empty report.
  No job is skipped, so `check` needs no exception for one.
- The app job (app.yml) skips its steps the same way when a pull request changes only documentation: the `docs` pattern of yard.yml's scope step.
  Documentation that the app's tests or the yardd build read is never skipped: `yard/docs/design/app.md` (`app/tests/design_lines.rs`), `yard/docs/design/settings.md` (`yard/src/settings.rs`), and anything under `yard/briefs/` or `yard/console/`.
  A pull request that mixes documentation with another file, or whose changed files cannot be listed or are none, runs every step.
  A change to nothing under `app/`, `yard/` or app.yml still skips, as before.
- The app's macOS `platform` job runs only on main pushes, when the app or its workflow changes or the scope cannot be determined.
  Its Rust cache uses a separate `v1-rust` prefix and attempts a save on failure too.
  The 50-minute job limit leaves time for a cold build and cache save; the nextest step, which also compiles, has a 35-minute limit so an overlong test step fails rather than leaving the job cancelled at its limit (t-2823).
  After a lock-file change, check that a main run saves the cache and a subsequent run restores an exact match and passes in under 20 minutes.
  If the new prefix also cannot be saved, investigate cache space.
- On main `build` alone saves the `check` Rust cache and `lint` alone saves the separate `lint` cache; pull requests restore them without saving.
  ARM has no cache.
  The 10 GB cache limit is shared with the app's caches; the role checks cache sizes after the merge.
  The first two main runs are checked by the Yard role, which reverts if either is wrong.
- Main's `check` and `check-linux-arm64` logs print failed test names from the joined reports in libtest format, so yardd can identify main failures from counted jobs.
  The `root` job uploads its test output under an attempt-specific name, and `check` forwards its failed-test lines when root fails on a main push; an earlier attempt's log is never reused.
- Steps shared by split jobs are written once in `check` and named by YAML alias.
- The tests read files by the path they were built at, so a part unpacks the archive over its own checkout, at the same path.

How the verdict reads it:

- yardd reads one report, `yard-junit-linux` from `check`, so a test keeps the identity it has on main (`yard`/`check`/binary/test) and a failure main has is still forgiven.
  `scripts/merge-parts.py` joins the parts' `junit.xml` files and holds them against the list.
  Each part uploads beside its report an `outcome` file: its `job.status` after its last step that can fail it, and the run attempt.
  `check` uploads nothing, fails and names the part when any of the eight parts left no readable report and outcome, or ended other than `success` without a failed test in its own report: else another part's known failure would forgive the broken part.
  With every report there, a test with no result or two and a result not on the list each fail `check`, and each is written into `binaries.json` as a binary with no result, so rule 3 fails the head by name even where every failed test is forgiven.
  With no list (`build` failed) nothing is uploaded, which fails too.
- A part whose test fails is itself red, so a rerun of the failed jobs runs its tests again and then `check`.
  A part that ended green with only `check` red would run no test again.
- A red part is therefore a failed job the verdict has to judge by the report of `check`, not as a job outside `ci_test_jobs`.
  The entry for `check` names them: `parts = ["tests (1)", "tests (2)", "tests (3)", "tests (4)", "tests (5)", "tests (6)", "tests (7)", "tests (8)"]` (t-2333).
  A pull request that changes the number of parts needs that list changed first; a name on it that no run has does no harm.
- A rerun's uploads replace the same-named artifacts of the earlier attempt (`overwrite: true`); a part that passed keeps its report.
  A failed part's report from an earlier attempt is stale, since a rerun of the failed jobs runs that part again, and counts as none.
  Known gap: in a rerun of all jobs, a part that dies before its upload leaves its earlier successful report in the join.
  The part is red, so `check` is too.

The parts are cut by a hash of each test's name, so a test stays in its part when others are added.
The longest test sets the floor: more parts help only until one test is as long as a part.

The verdict's code is built and tested against fixture artifacts of that shape.
Its run against real artifacts waits on the workflows uploading `binaries.json`.

How yardd holds it (as built):

- yardd decides on every pass that reads an open, mergeable PR of a `ci_verdict` repo, lays the verdict over the checks it read (a success passes the failed Actions jobs, no verdict while a run goes on holds them pending, a failure keeps them failed and adds a failed `yard/ci` when none failed), and posts `yard/ci` once the pass holds the claim, only when the state, its description or the head's runs changed.
  Each post records `verdict.posted`, with the failures it read and main's list, so a later pass on the same runs reads no artifact again.
- Because every read decides again, the pass that would merge judges against main's list with the run-list freshness in order.md section 4; a forgiven failure main no longer has is then a failed check, and `wait_ci` merges main in before a rerun as it does for any failure.
- main's list is read from its newest decided head among its 30 newest commits: the newest commit whose push runs all completed and none was cancelled.
  A timed or hand-started run is not one of them, so yard's macOS tests, which run only so (t-2337), put no test on the list.
- The PRs no ticket owns are listed with `open_prs` (the open PRs against the base branch, each with its head, head branch and whether it is a fork); their verdicts go through the same decision as a ticket's, with no `fixes_main` targets, and record no event.
- The two held files join the second review's paths (`check_paths`) for a repo with `ci_verdict`, so a push that changes either is held as the workflow files are.

## 2. Review before the first push

The default pipeline becomes:

```
questions → diagnose (bugs) → build → check → review → publish → wait_ci → merge
                                        ↑          │ findings       │ fail
                                        ├── fix ←──┘                │
                                        └──────── fix_ci ←──────────┘
```

`review` is still two nodes in a row, `code` then `behaviour`.
A fix leads to `check` and then to `review`, whose scoped verify reads the fix.
A fix-CI job (section 3) does the same.
After the verify approves, `publish` pushes and `wait_ci` waits.

A repo may instead list `check` and its `review` nodes as the members of one `group` node (pipeline.md section 1, "Groups"; t-1736).
All its reviews then run before the author is sent back, once, with every finding.
The members still run one after another, and the built-in pipeline has no group.

The reviewer reads a head nobody has pushed to a branch from its wip ref (D-859-2).
When the newest `wip.saved` instead records `kept: true` for that head, yardd sends the kept commit as a git bundle in the review order, and the worker fetches the base branch and takes the exact ordered head from the bundle.
A missing kept ref, broken bundle or different commit is a host error, not a finding.
For any other unpublished head, the job that made it (build, fix or fix-CI) has saved it to `refs/yard/wip/<branch>`, as every job does (parks.md section 3), and the review order names that ref.
The review worker fetches it, and reviews only when the fetched commit is the head yardd recorded for the job; a ref at any other commit, or none, fails the job as a host error, not a finding, and the sha is not fetched in its place (D-859-9).
The order says whether a push already carried the head to its branch: only a head already pushed is fetched by its sha.
`publish` then pushes the same commit to `refs/heads/<branch>` and opens the PR.
A push to a ref outside `refs/heads` and `refs/tags` starts no workflow, so CI still runs once, on the reviewed head.

Most reviews ask for changes.
Today each costs a CI run on a head that will change; after this, CI runs once on a head the reviewers approved, and again only for a CI failure.

The merge rule does not change: the merge node merges only a head whose CI is green and on which every review node is approved.
What changes is how config load proves the order.
pipeline.md section 1's two rules on edges into `merge` and into `review` are replaced by:

- An edge into a `merge` node comes from the `pass` outcome of a `wait_ci` node, or from the `approved` outcome of a `review` node, or from the `pass` outcome of a `group` node.
- On every path into a `merge` node, after the last job node, there is an `approved` outcome of each `review` node the pipeline has and a `pass` outcome of a `wait_ci` node, in either order.
  A group's `pass` counts as the `approved` of each review in it.
  In a pipeline that sets `unreviewed = true`, the `wait_ci` alone.

`wait_ci` changes the tree only by merging main into the branch, and that keeps its rule from conductor-holes.md section 4: a clean merge keeps the reviews, a repaired one gets a `merge` review.
The load rule counts job nodes because they are the nodes a model writes in.

The PR opens later, at `publish`, after review.
Review notes from passes before it are posted on the PR when `publish` opens it, with the existing marker so a retry edits rather than adds (review-rounds.md, Posting).

## 3. A CI failure starts a fix-CI job

`wait_ci` `fail` becomes an edge to a new job node, `fix_ci`, with brief `fix-ci`.
Inside `wait_ci` the engine keeps what it does now first: one rerun of failed jobs per commit, the flake record, a merge of main and its repair.
Only a failure that stands after those leads to `fix_ci`.
Failures only in `mac_checks` send `fix_ci` to a connected Mac host (repos.md section 2).
The `ci_failed` park stays for the limit below, not for every failure.

The fix-CI brief differs from the review-findings fix brief in what it is given and in its steps:

- Given: the failed jobs, each failing test by full identity, an excerpt of each selected job's log, the file of whole logs, and the verdict's list of new failures.
  The brief carries the excerpts and the file carries every selected job's whole log, under a line naming the job (t-3306).
  The logs' part of the brief, headings, fences and left-out markers included, is at most 50,000 bytes over all jobs; logs that fit it together stay whole.
  Otherwise lines are taken a kind at a time over all the logs: panic and assertion lines with their compared values, surviving mutants, the rest of the messages, failed tests, last lines, errors.
  A panic or assertion line, its first message line and its compared values are never cut, unless those lines alone pass the limit: then each long one keeps both ends, at least 300 bytes, and the file holds it whole.
  A further message line is whole or left out, and any other line is cut to 2,000 bytes, keeping both ends.
  Mutant lines past the limit are counted as only in the file, as is a job no line of which fits.
  The runner writes the file in the job's directory on the job's host and names it in the brief.
  A host that can't be sent it says the log is not available, and the job still runs; a log past the 16 MiB a host is sent is named as missing.
  main's failures are not its business: the verdict already left them out.
  When the verdict supplies a synthetic `yard/ci` failure while the PR check read still shows the jobs pending, the brief selects their logs by the new failures' full workflow/job identities, and includes each `fix_first_pattern` match as for a failed job read directly.
- Steps, in order: reproduce each failing test locally, through `yard slot run`, or directly when it compiles nothing (`briefs/host-cpu.md` holds the list, t-2014).
  Name the cause in the handoff before changing code; change the code; run each failing test again, by exact name, and name the result.
- A test it cannot make fail locally, and whose log shows no cause in the change, it may report as a suspected flake: the job ends `blocked` with kind `flake`.
  yard then reruns that test's job once more, outside `wait_ci`'s one rerun.
  A pass records `flake.seen` and the ticket goes on; a second failure counts the round and starts the next `fix_ci`, told the rerun failed.
  A claim is never a flake record on its own.

From the second round on the same failing test, the brief adds the earlier rounds' handoffs: what was tried, the `rejected` and `traps` fields.
From the third, the job must show the cause before any change: a local run that fails the same way, and the line that makes it fail.
It is the same job and the same node, so the graph has no hidden step.

`fix_ci` carries `limit = { alert = 3, park = 5, reason = "ci_failed" }`.
Every round counts, a `blocked` one included.

The review-findings fix brief drops "The whole suite runs on main after merge, not before", which stopped being true when PR CI came back.
The same line goes from build.md, worker.md section 6d and pipeline.md section 5.

For each new test named by the verdict, yardd reads the matching workflow and job's current-attempt JUnit report and adds the failure message and captured output to the fix brief, up to the first 8,000 characters per test; the tests share 40,000 characters, at least 600 each.
If the report cannot be read, names no matching test, or has no message or output, the brief says the JUnit failure message is missing and retains the usual log excerpts.
The job gets no GitHub access; yardd reads the report.

With a verdict, `wait_ci.failed` carries the unforgiven tests in `new` and every failed check in `checks`: main's own red does not remove a check, since the verdict judged it test by test, and the brief names each new test and leaves the rest of a job's log to main.
A `blocked` round counts whatever its kind: `flake` as `fix_ci.flake`, and any other kind (`environment`, `denied`, `main_red`, `other`), which parks for its taker (parks.md), as `fix_ci.blocked` with the job and its kind; the failure stands, so the next pass after the park starts the next round, and that round's brief carries the blocked job's handoff like any earlier round's.
`fix_ci.flake` is written when the job ends, before GitHub is asked for the rerun, so a rerun GitHub refuses or has not yet room for (`NotYet`) leaves the round counted and the rerun owed: the next pass asks again and starts no new fix job.
The flake rerun is not `wait_ci`'s once-per-commit rerun, which leaves a run past attempt 1 alone: it asks GitHub to rerun the failed jobs of each failed run at whatever attempt that run is on (`rerun_failed_jobs`; attempt 2 becomes attempt 3), refused only by GitHub's 403, 404 or 422 (t-994).
`fix_ci.rerun_asked` is written before GitHub is asked, with `requested`, the attempt each failed run was on, and again with `declined` when GitHub answers `NotYet` or refuses.
A stop between the ask and `wait_ci.rerun` landing leaves an ask with no answer, and the next pass replays it by the recorded attempts, since GitHub raises `run_attempt` as soon as it takes a rerun: a run past its recorded attempt took the request, so the pass records that attempt and waits on it; a run still on it did not, so the request is sent again.
A 422 because the run is already in progress counts as taken: the run is read again and waited on.
Only a real refusal parks `ci_failed`.
Each run is asked on its own: when GitHub takes some and refuses (or has no room for) another, the ask stays recorded and the pass parks `ci_failed` (or waits), so the next pass reads the taken runs back, asks the rest again, and no run is dropped.
An ask recorded before t-994, with no `requested` (an older `runs` list there named the runs past their first attempt, not the runs asked of, and is not read), has no baseline to tell a taken request from `wait_ci`'s own rerun, so it parks `ci_failed` and the next pass asks afresh (t-971).
An owed rerun finishes a round already counted, so the node's limit neither parks nor alerts before it is retried; only the failure that stands after it is a new round.

When an owed flake rerun finds no failed Actions run, yard records that fact, clears the old failure and the obligation, and returns to `wait_ci` without counting another round.
It reads the checks live: pending waits, green passes, and a new Actions failure follows the normal failure path.
If a check still fails while no Actions run is failed (including an external status or a verdict with a missing report), it parks `ci_failed` naming the check, without another fix loop.
No failed Actions run alone is not a CI pass; GitHub's actual refusals still park as above.

Built (t-860), as pipeline.md section 1 describes.
Until section 1 is built, "the new failures" are the failed checks less those main's own red run failed, unless the ticket fixes main; with section 1 they are the verdict's unforgiven ones.
A `mac_checks`-only failure sends `fix_ci` to a connected Mac host, or parks `ci_failed` with none (t-940).
Measure 3 reads `parks[].total_secs` for `ci_failed` and `fix_ci_rounds` of `GET /api/rounds`.

## 4. The local check catches what CI would

The local check runs, on the slot's checkout of the head:

- every check CI runs that takes seconds: the repo-checks scripts (leak scan, deploy, briefs, fixtures, hermetic), fmt.
  File size is never a gate: no check looks at it (pipeline.md section 5, "File size never gates");
- the source-scan tests moved out of `cargo test` into scripts (below);
- clippy;
- the build of every test target;
- the tests of the modules the change touches, chosen from the diff by a script in the repo;
- every build-script test when `build.rs` or `build_version.rs` changes;
- the app's live tests when the change touches yard's service or wire types (`yard/src/service`, `yard/src/types`, or the shared identities now defined in `yard/values/src/values/ids.rs`);
- the console check when `console/`, `console-api.md` or `app.md` change, the eval unit tests when `eval/` changes, and the Python tests in `deploy/` and `deploy/setup/` when any `deploy/` file changes; either deploy test part failing fails the check.
  CI and the local check run eval through `python3 eval/run_tests.py`: it discovers each `test_*.py` file and runs one process per file, with at most four workers and no more than available cores.
  It runs all files even on failure, reports failed output and the total test count, and fails for no files, a file running no tests, or any failed process.

A changed path the script cannot map selects the whole workspace's tests, including yard-values.
Packaged identity changes retain the app-live gate and use this fallback to run the moved values tests.
The choice is a script in the repo, not yard config, so yard stays ignorant of cargo, as repos.md section 3 holds.

How well the changed modules' tests catch, two ways.
Against the 26 PRs from 12-13 to 12-15 with a CI test failure of their own (one PR each, two flakes left out), they caught 25, at a median of 46 s of test time on CI.
The miss was a change to yard that broke the app's live tests, which the live-tests rule covers; one more, a `build.rs` change, needs the build-script rule.
Against the 30 local-check failures before 12-11 whose failing test belonged to the PR, they caught 18.
The truth for a scoped check lies between the two.
The 46 s is test time only; the whole check, with clippy and the build of every test target, is not yet measured (section 7).

The full suite stays in CI: it takes 7 to 14 minutes on a lane host, which the hosts' slots cannot carry for every check.
Module-plus-dependents selection was measured and rejected: yard's modules form one cycle, so it selects the whole suite.

The repo's `merge_check` runs the migration-version check and quick source scans on the merged tree, not a compile recheck.
PRs have run the full Linux suite since 14 December; the recheck caught compile clashes in two tickets ever, last on 16 December.
A clash only visible when changes compile together is found by main's run and fixed forward (t-2900).

Source scans written as tests (the hermetic lint, `this_tree_passes`, the migration-version check) read the source tree, not the code's behaviour.
As scripts they run in seconds without a build, before the build starts, locally and in CI and in `merge_check`; their test bodies move to the scripts unchanged in what they refuse.

The check's receipt is keyed by the head and the base it was diffed against, since the tests chosen depend on both.

### Prepared replacement: tracked lane check (t-3284)

`yard/scripts/lane-check.sh` is a tested replacement, not yet the live check.
It is run from the repo root and can be loaded from main with `check = 's="$(git show origin/main:yard/scripts/lane-check.sh)" && bash -c "$s" lane-check'`.
The chief changes the live configuration after the replacement lands; a failed `git show` must not pass as an empty check.

The replacement runs repo checks (leak scan, deploy, briefs, fixtures and hermetic), the quarantine bring-back check, app fmt, app clippy for app or console fixture changes, and on a Mac the iOS check and unquarantined app tests for app changes.
It then runs yard fmt, console checks for console or app/console API documentation changes, eval tests for eval changes, and deploy and setup tests independently for their respective paths.
Yard clippy runs for Rust, Cargo or migration changes and any deletion or rename; otherwise it reports a skip.
On Linux, macOS clippy follows the historical script's `target_os` and `CHECK_SCOPE=all` conditions.
No server tests run.
Every part continues after a failure, reports its duration in the `local-check:` format and any failure fails the check.
`--dry-run` accepts paths and prints selected parts.
There is no file-size part: pipeline.md section 5 removed that gate (D-3284-1).

### As built: live configuration (checked for t-2632)

The live `yard.toml` check runs source scans, fmt and clippy, and the app's tests for app changes.
It runs **no server tests**.
The repository contains `local-check.sh` and `check-select.sh`, but the live check does not call them.
Their existence is not evidence that module-selected server tests run today.
This live-state correction uses the t-2632 measurement report; the deployed configuration is not a tracked file in this repository.

The `hermetic` repo-check also runs the literal-main scan directly on the current checkout's `yard/src` and `yard/values/src` (the `yard-values` crate; `yard/harness` is not scanned), before any compiled test can read a path from a previous build.
It keeps the old test's exclusions and exceptions; the Rust test calls the same scanner.
A rejected source file fails the lane check as `scan:hermetic`, and CI and merge checks run that same scan.
This adds no server-test selection.
The old source-test selection in the historical script below was not evidence that the live check ran that test; the two t-2755 check logs were not available to establish what happened in those individual runs.

[crates.md](crates.md) proposes crate boundaries and conservative reverse- dependency selection, with full main tests, unchanged report/quarantine safety and a second-role agreement before enabling fewer PR tests.
Once the split exists, adding fast crate-selected server tests locally is a separate measured configuration decision; do not restore module filters as a substitute.

### Historical implementation: t-861 scripts, not the live check

The following describes the checked-in scripts and t-861's earlier run, not what the live `yard.toml` invokes now.

With `check = "bash yard/scripts/local-check.sh"`, the script runs, in order: `repo-checks.sh`, the quarantine bring-back check, the console's fixture contract when its paths changed, fmt, clippy on every target, and `cargo test --all-targets --no-run`.
On Linux, immediately after clippy it also runs `cargo clippy --all-targets --target aarch64-apple-darwin -- -D warnings` when a changed `yard/` Rust file contains `target_os` in the base or working tree, including deleted and untracked files, or when `CHECK_SCOPE=all`.
Its target-only C compiler and archiver stand-in writes empty outputs, leaving host C builds real; clippy does not link.
The script attempts to install a missing target using yard's pinned toolchain, and reports a skipped part without failing if installation fails.
On macOS the ordinary clippy covers the host.
This does not change GitHub's scheduled macOS check or add a PR job; an unused helper in a file without `target_os` still relies on that scheduled check.
Then come the tests `yard/scripts/check-select.sh` chooses from the paths changed since `git merge-base HEAD origin/main`, committed or not, untracked included:

- a file under `yard/src/<module>` selects the lib tests under `<module>::`, and `tests/<module>.rs` when it exists;
- a file under `yard/tests/<name>` selects that file's tests (below);
- a script selects the tests in its `tests/<name>_script.rs`;
- a crate root, `testing`, a Cargo file, a brief, or anything outside `yard/` and `app/`, selects every test of yard's crates;
- `yard/build.rs` selects `build_script` and `build_version`;
- `yard/src/service` or `types` selects the app's `live_tests`, and the console contract test;
- `console/` and the two docs select `console/check.sh`;
- `eval/` selects the eval unit tests;
- `deploy/` selects Python unittest discovery separately in `deploy/` and `deploy/setup/`;
- `app/` selects the app's own fmt, clippy and tests.

Yard's test files are built as one program, `suite` (`yard/tests/suite.rs`, which names each as a module), so that a rebuild links once, not once per file (t-2318).
`autotests` is off, and a test fails when a file in `tests/` is in no program.
`lane_uid` stays its own program, since a root step in CI starts it by name.
A changed test file is therefore chosen by filter, `cargo test --test suite -- <file>::`, with `lane_uid` run by `--test lane_uid`, and a change to `suite.rs` runs the whole program.
Under `cargo test` the modules share one process (nextest gives each test its own), so a test that changes process-wide state, such as `TZ`, runs itself in a child process (`tests/support/own_process.rs`).
`harness/tests/` is built the same way.

After the build, `yard-check-listed` lists yard's compiled tests with libtest (`cargo test --all-targets -- --list --format terse`) and runs `quarantine-skips.sh yard --check-listed` over that list, the guard CI runs over nextest's; after the app's tests, `app-check-listed` does the same for the app, whenever the app is selected (t-1252).
So a branch that renames or deletes a quarantined test fails its lane check with the script's message, not CI.
Docs and the quarantine list select nothing.
`CHECK_SCOPE=all` selects every test.
Every part runs even after one fails, so one run names every failure.
The exception is the tests, which do not run when the test targets did not build.
Each part prints `local-check: <part> ok|failed <N>s`, and the run ends `local-check: total ok|failed <N>s base <sha>`.

Decisions made while building:

- A change with no changed path selects no tests, only the fixed parts.
  A base run on main would otherwise run the whole suite.
- The choice is per top-level module of `src/`, the unit the 26-PR count above used.
- The check runs `cargo test`, not nextest, so `check_tests` and the libtest `failed_test_pattern` read it as before.
  Section 5's split moves it to nextest.
- The source scans run as scripts, before the build, in every local check and in `merge_check`: `repo-checks.sh` (migration clashes, hermetic lint) and `quarantine-check.sh`.
  No scan looks at file size (pipeline.md section 5).
  The one source-scan test left, the migration-version test in `store/migration_checks.rs`, is removed: `migration_clashes` reads the same list and refuses the same clashes.
- A `src/<module>` that does not exist, or has no `cfg(test)` and no `tests/<module>.rs`, selects every test, since a filter on it could run none.
- The check's receipt keys on the head's commit and the base, as well as its tree (pipeline.md section 5).
  A `command` node and `merge_check` key on the tree.
- The base is `Git::merge_base`, the commit where the head left `origin/<main>` as the clone last fetched it.
  It joins the receipt's command hash as `base=<sha>` for the `check` node only.
  A `command` node and `merge_check` diff nothing, so their keys are unchanged.

`yard/eval/check_measures.py` gives measures 5 and 6 of section 7 from a copy of the store.

## 5. Builds and tests take separate slots

A build slot today is held from the start of the build to the end of the tests.
The tests use the slot's directory but not the compiler's memory and CPU in the same way, and on the slowest host most of a check is tests.

### The two pools

| Pool | Runs | Cap | Directory |
|---|---|---|---|
| Build slot | The repo's `check_build`: the build, ending in an archive of the test binaries (`cargo nextest archive`) | Today's `build_slots`, with today's memory, disk and CPU guards | The slot's directory, as today |
| Test slot | The repo's `check_test`, on that archive | New `[hosts.<h>] test_slots`, default 0 | The test slot's own directory |

A repo that splits its check sets `check_build` and `check_test` in place of `check`; one that does not keeps `check` and holds a build slot throughout, as today.
A host with `test_slots = 0` runs both commands in the build slot, so nothing changes until a host turns it on.

A check takes a build slot and runs `check_build`, which writes the archive to `{archive}`.
yard copies the archive out of the slot's directory, frees the build slot, takes a test slot and runs `check_test`.
Running test binaries from a freed build slot would let the next build rewrite them under a running test.

The hand-off is inside the gate: `check_build` and `check_test` are two ordinary supervised jobs, the second launched by the gate when the first ends in success, on the same host.
The conductor, the worker protocol and the receipt still see one check with one outcome.
A rerun runs `check_test` alone while the archive is kept, and both commands once it is gone.

Tests read source files at run time (fixtures, scripts), by the path they were built at.
The test slot therefore gets its own checkout of the same commit, `{source}`, and `check_test` unpacks the archive against it (`--workspace-remap`), so a test reads the tree its binary was built from.

Tests that build things themselves stay in the build phase: a test that calls `cargo` (`yard_binary()` today, until t-851 makes that a no-op; the sccache probe) runs in `check_build`, which the repo's script decides.

### Guards

A test slot is given only when the host is under its CPU ceiling, has `test_mem_gb` of memory available and `test_free_gb` of disk free (repo keys, measured peaks, as `build_mem_gb` and `build_free_gb` are).
Its CPU promise is `test_slot_threads` cores, passed as `NEXTEST_TEST_THREADS`.
The name is new because `test_threads` already means the threads a lane's own `cargo test` gets (worker.md section 6).
The archive and the checkout are removed when the test slot is freed.

### Timeouts, reruns and the receipt

Each command has `check_timeout_secs` on its own.
A flaky test's rerun runs in the test slot.
The receipt is written when `check_test` passes, for the head and base of section 4.
A `check_build` that fails is the check's failure and takes no test slot.

### Which slot a ticket gets

A ticket prefers the build slot its last build used, if that slot is free when it asks, because the slot's directory already holds most of its build.
It never waits for that slot: when it is taken, the ticket takes any free one and pays the larger rebuild.
Test slots have no preference.

### Jobs

A build or fix job's `yard slot run` keeps one build slot for its command: a job's tests are the narrow ones, a minute or less, and yard cannot split a command it does not understand.
A split for jobs waits until section 7 shows jobs waiting on build slots behind each other's tests.

### Order of tests

A check after a failed round runs the tests that failed last round first, then the rest, so a fix that did not work fails in seconds.

### Decided while building (t-874)

- **Where it runs.**
  Test slots are a per-host key, and a worker host splits as a host in `yardd` does (D-874-1): the hand-off runs inside the gate on the same host, and a worker carries it as the `test` call of worker.md (`awaits`, `slot_of`, `start`, and `needs_token` and `give_token` after a restart), asked of the worker's runner, which starts the test job beside the build's in the same job state; the protocol gains that one call and nothing else.
  A host that should not split keeps `test_slots = 0`, and its split check runs both commands in its build slot.
  `[hosts.<h>] test_slots` (default 0) and `test_slot_threads` (default none: no `NEXTEST_TEST_THREADS` is set) are read with the host's other caps.
- **The archive.**
  `{archive}` names a file in `<check temp>/<check key>-archive/`, outside every slot, so `check_build` writes the archive where it is kept and nothing is copied; when it exits 0 the build slot is freed.
  Measured for yard on a Linux host with cargo-nextest 0.9: 669 MB in 87 files, packed in 1.8 s of a 75 s `cargo nextest archive`; a copy on the same xfs disk takes no measurable time (reflink).
  The archive is removed when the check ends or is stopped, not when the test slot frees, so a rerun of `check_test` still has it.
- **The test slot's checkout.**
  Slot `n` of the test pool has its own checkout `<worktrees>/.slots/<owner>/<name>/test-<n>` and `{slot_dir}` `{cache}/test-<n>`, made ready (reset, clean, checkout detached, head read) as a build slot's is.
  It is kept between checks, as a build slot's checkout is, rather than removed when the slot frees: recreating it each time costs a checkout of the whole tree.
  `cache_max_gb` does not apply to it.
- **Reruns and the base run.**
  A failed `check_build` is not rerun and takes no test slot.
  A failed `check_test`'s rerun runs `check_test` alone, in the same test slot, on the kept archive.
  A base run of either half runs the whole check (`check_build` then `check_test`, with no test names passed) at the base in the test slot's checkout, building its own archive under its own key, since the kept archive is the branch's; its timeout is the base timeout, doubled for the two halves.
- **Guards.**
  A test slot is taken only while the host is under its CPU ceiling and, as with builds, while the reading's available memory less every running build's and test's promise is at least `test_mem_gb` plus the floor, and the same on the lanes disk with `test_free_gb`.
  Builds count the test slots' memory and disk promises too.
  A held test start waits in the ticket's build-slot wait row with a `test_` cause (`test_full`, `test_unread`, `test_guard_cpu`, `test_memory`, `test_disk`, `test_other`); the conductor's next wait starts it.
- **After a restart.**
  A check runs on through a restart of its runner, of the worker and of `yardd` (worker.md section 6a; t-2330), and its build slot, or its test slot, and its checkout stay held for it until its result is collected; no other build may use them.
  The split registry and test holds are in memory, and `reserve_unfinished` rebuilds them from the jobs found again, with each check's repo need.
  A test half still running (its job, its rerun or its base run has not ended, or the wait on it is not over) takes the test slot its order names (`test_slot_of`); a check whose build passed and whose tests have not started is registered as awaiting a test slot under its own need (`mark_split`).
  So a new check cannot take a surviving test half's checkout, and the cap, memory and disk promises count it.
  A test hold is not kept in `slot_holds`: it is rebuilt from the job's own files.
- **Which slot a ticket gets.**
  The preference is held in memory: the build slot the ticket's last take used, for any take that names a ticket, checks and slot runs alike.
  Lost at a restart, it costs only one cold-ish build.
- **Failed tests first.**
  yard cannot reorder tests inside a command it does not understand, so it passes the names: a check gets `YARD_FAILED_FIRST`, the failed and still-running tests of the ticket's last failed check, one per line, kept until a check passes.
  The repo's `check_test` (or `check`) runs those first, for nextest as a filter run before the full run.
- **Measure 7.**
  Test-slot waits are recorded in the same wait rows as build-slot waits, under their `test_` causes, so measure 7's waits per host come from the store.
  A test slot's peak memory (the test job's supervisor sample) and disk (the largest size its checkout reached while the test job ran: the supervisor walks it every 5 s and once more as the job ends) are kept on the check's `builds` row as `test_peak_mem_mb` and `test_disk_mb`, and reach `GET /api/system` as `repo_hosts[].test_peak_mem_gb` and `test_disk_gb`, so `test_mem_gb` and `test_free_gb` can be sized from them.

## 6. A red main's fix goes first, for a lane and for a runner

order.md section 4 already makes a `fixes_main` ticket urgent, first in order, first for a build slot, and able to start over a host's lane cap up to the worker's `capacity`.
This adds two things.

### It may take a waiting ticket's lane

When no host that can run the fix (it serves the repo and can run the fix's steps) has a free lane and none is under its `capacity`, yardd parks one ticket on such a host to free a lane.
The victim is a ticket in `wait_ci` with no job running that holds a lane, the one last in the order of order.md section 3.
One that gave its lane up to wait on GitHub's checks (worker.md section 6a) is never a victim, since parking it frees no lane.
A ticket running a job is never a victim, nor is another `fixes_main` ticket.
With no such ticket, the fix waits for a lane as today.

The victim is parked with reason `evicted`.
A parked ticket keeps its claim and takes no lane (contracts.md, Service), so nothing about claims changes: its pass ends at the wait, its worktree, branch and PR stay, and CI goes on running on GitHub.
yardd unparks it when a lane frees on that host or when the fix merges or closes, whichever comes first; an unparked ticket that holds a placement goes ahead of unplaced work, as today.
The park records `ticket.evicted` {`by`, `for`}.

order.md section 3's "A running ticket is never stopped or held for another" stays true of running tickets.
A ticket waiting on CI is held for a red main's fix, under the rule above.
In general a ticket waiting on GitHub's checks gives up its lane by itself, up to the host's `ci_released` (worker.md section 6a), and takes it back without waiting; so this rule is for the tickets past that bound, or for a host where it is 0.
An evicted ticket waits only behind the fix, and goes before new work when it comes back.

### It may cancel CI runs ahead of it

When a `fixes_main` ticket's CI job has waited for a runner for more than `[repos.<name>] fix_cancel_after_secs` (default 60), yard cancels other PRs' runs to free runners, least finished first, as many as the fix's waiting jobs need.
It never cancels one that has run past `fix_cancel_max_fraction` (default 0.5) of its workflow's median duration, nor one of another `fixes_main` ticket.
Today runners free within seconds, so this rarely fires.

A cancelled run gives no verdict, so it is no failure: no fix round, no rerun count, no `ci_failed`.
yard reruns it once the fix's jobs have all started, and records `ci.cancelled_for_fix` {`run`, `attempt`, `for`, `saved_secs`} and `ci.requeued`.

### Decided while building (t-863)

- The `evicted` park is the ticket's repo's role's to take, and its `by` is yardd.
  yardd also ends it once the fix no longer fixes a red main (main went green or the mark was cleared), as well as when it merges or closes, because the fix is then no longer first.
- Only runs of an open yard ticket's branch are cancelled, and only one whose workflow has a median from its recent successful runs.
  A run yard cannot place on that scale is never cancelled.
- Cancels already made for the fix in its current queued stretch count toward what it needs, so one stretch never cancels more runs than the fix has waiting jobs.
- `ci.cancelled_for_fix` and `ci.requeued` are recorded on the ticket whose run it was, with {`run`, `attempt`, `for`}.
  The rerun is asked on that ticket's own pass, once the fix's queued stretch has ended, it closed, or it no longer fixes a red main.
  Before asking, yard reads the PR head and its runs; if the cancelled run is not on that head it ends the debt without a rerun and records `reason` on `ci.requeued`.
  A failed read leaves the debt owed.
- A workflow run that ends cancelled gives no verdict on any of its jobs, including dependency failures, even when another run in its concurrency group cancelled it.
  A workflow run at the current head in `pending`, `queued`, `waiting` or `requested` prevents a `ci_missing` park even if no check has started.
- Measure 8 reads from the record: `ci.cancelled_for_fix` carries `saved_secs`, the median less the time the run had run (the most the fix could have waited for that runner).
  An eviction's saved time is from its `ticket.evicted` to the `unparked` that a freed lane ended, which is when the fix would otherwise have had a lane.
  The weekly report of section 7 is not built for any measure yet.

- If GitHub confirms that it refused a cancel with a 4xx answer, `ci.requeued` records `reason: "cancel refused"`; that recorded attempt is not treated as cancelled.
  A lost answer, timeout, 5xx or unreadable cancel attempt keeps its debt and no-verdict protection.
  Before a rerun, yard compares the live run's attempt to the owed attempt: a newer attempt settles the debt without another request, as does the owed attempt already completed successfully.
  A failed read leaves the debt owed.
  Events from before `attempt` was recorded continue to use attempt 1 for reconciliation, while settlement retains the original event payload.

### Decided while building (t-913)

- GitHub cancels a run by its id, on whichever attempt is current, so the `attempt` yard records can be older than the one it cancelled when the run was rerun between the list and the cancel.
  The read decides, not the cancel: all failed checks of the recorded attempt give no verdict, including dependent jobs that report failure; an earlier attempt waits as before.
  A later attempt that ended `cancelled` is also no verdict, while a later attempt that failed on its own is judged (D-913-1, t-2262).
- An old `ci.cancelled_for_fix` without `attempt` makes any attempt of that run that ended `cancelled` no verdict.

## 7. Measures

From the store, weekly, against the four weeks before.
`python3 eval/verdict_measures.py --db yard.db [--repo NAME] [--days 7] [--before-weeks 4]`, on a copy of the store, prints measures 1, 2 and 4 for the last week and for the four weeks before it, each with the same fields:

1. Of PR runs that failed while main was red, how many failed only on tests main failed (forgiven by the verdict) and how many on a build, clippy, fmt or other job (not forgiven).
2. CI runs per merged ticket, and runner-hours per merged ticket.
   `eval/verdict_measures.py` (below) reports it.
3. Ticket-hours parked `ci_failed`, and `fix_ci` rounds per merged ticket.
4. Forgiven failures, and masked ones (`eval/verdict_measures.py` reports the count): a test forgiven on a PR that merged, which still fails on main after the fix of main's break merged.
   Each masked one records `verdict.masked` {`test`, `pr`} and alerts the coordinator, who decides whether the repo goes `"strict"`.
5. Local checks passed whose head then failed CI on a test the check chose, and on one it did not (the scoped tests' miss rate), per unique head.
   `eval/check_measures.py` reads the heads from `cache.suspect`, and whether a test was chosen from the passing check's log.
6. The whole local check's time, per host, and its parts.
   `eval/check_measures.py` reads the check jobs' wall time and the `local-check:` lines of their logs.
7. Wait for a build slot and for a test slot, per host (a test slot's waits carry `test_` causes, t-874); peak memory and disk of a test slot (`test_peak_mem_gb`, `test_disk_gb` of `repo_hosts[]`).
8. Evictions and CI cancellations for a fix, with the time each saved the fix.

## Contract changes

- pipeline.md section 1: the default pipeline above; the two load rules on `merge` and `review` edges replaced; node `fix_ci` and brief `fix-ci`; `wait_ci` `fail` is an edge.
- pipeline.md section 5: "Narrow locally, full in CI" says what section 4 lists; the job paragraph and "A red main files its fix" lose "the whole suite runs on main after merge".
- order.md section 3: the eviction exception.
  Section 4: CI cancellation.
- repos.md section 3: `check_build`, `check_test`, `{archive}`, `{source}`, test slots, slot preference.
  Section 4: `fix_cancel_after_secs`, `fix_cancel_max_fraction`, `test_mem_gb`, `test_free_gb`.
- review-rounds.md, Posting: notes from reviews before the PR are posted at `publish`.
- conductor-holes.md section 4: unchanged, cited by the new load rule.
- worker.md section 6: test slots, `test_slot_threads` and their guards; 6a's rejection gains the eviction exception; 6d loses the stale line.
- `src/conductor/event.rs`: `ticket.evicted`, `ci.cancelled_for_fix`, `ci.requeued`, `test_slot.*`
  as `build_slot.*`.
- settings.md: the keys above, and `[hosts.<h>] test_slots`, `test_slot_threads`.
- Briefs: `fix-ci.md` new; `fix.md` and `build.md` lose the stale line.
- `.github/workflows`: nextest, a JUnit report and the binary list from every test job (a prerequisite of section 1, useful without it).

For section 1:

- order.md section 4: `ci_verdict` and `red_main_holds_merges = false` for yard's repo.
- repos.md section 4: `ci_verdict`; "When is a pushed head's CI green" reads `yard/ci` for a repo with `ci_verdict`.
- identities.md section 5: the reviewer App posts `yard/ci` as well as `yard/review`.
- contracts.md Service: the `main_red` wait does not apply to a repo with `ci_verdict`; held paths gain `.config/nextest.toml` and `yard/scripts/quarantine/`.
- `src/conductor/event.rs`: `verdict.posted` {`head`, `state`, `forgiven`, `new`, `main_commit`}, `verdict.masked`.
- A repo that sets `ci_verdict` must also set `ci_test_jobs` and a `second_review` section: the load fails otherwise, so the verdict cannot be green with no report read and the files that choose which tests run are always held.
- The artifact read for a run attempt is the earliest of its name made since that attempt started (GitHub keeps every attempt's upload and gives an artifact no attempt number, only its creation time and the attempt's `run_started_at`); an attempt that uploaded none reads as none, so the verdict fails closed rather than judging it by an earlier attempt's report; the runs on a head are read on every page; a report that is cut short or does not close its elements is unreadable and fails the verdict.
- main's failing list is kept on `verdict.posted` with the commit and the (run, attempt) pairs it was read from; it is reused only while both are the same, so a rerun of main's run on the same commit is read again.
- A test that passed on nextest's retry records `flake.seen` (source `ci`) once per head.
  Tests the verdict forgave are written to the PR body under "Known failing on main" (descriptions.md, `{forgiven}`).
- `verdict.posted` also carries `main_failing` (main's failing tests), `main_red` (whether main's decided head had any run that did not succeed, on any job, which `main_failing` cannot say; measure 1 reads red or green from it and, in an older record without it, from `main_failing`), `main_runs` and `runner_seconds` (each run's job seconds, `[run, attempt, seconds]`); measure 2's runner-hours are the sum over a merged ticket's distinct runs.
  `failed_in` is the failed tests by the run that failed them (`[run, attempt, tests]`), so a new attempt of one workflow's run is not read as a rerun of a test another failed (move.md, section 4a).
- The ruleset requires `yard/ci` and `yard/review` in place of the workflow jobs.
- contracts.md, GitHub: the port lists a repo's open PRs against its base branch (`open_prs`), for the PRs no ticket owns.

## Open

- Whether nextest's JUnit report names every binary it was asked to run, including one that failed to start: settled by running nextest (verdict/tests.rs).
  A binary that aborts at start is a testsuite with one failed case (`type="test abort"`, message "process aborted with signal 6"), so it is a failure no main list forgives.
  A listed binary that did not run (nextest cancels the rest after a failure) or has no tests has no testsuite at all.
  yardd therefore requires every binary in `binaries.json` with a test the filter matches to have at least one case in the report, and fails the verdict naming one that has none, except in a job that passed: with no fail-fast, nextest exits 0 only when every test it was asked to run passed, so a passed job vouches for the binaries it did not report (t-950).
- How long a runner takes to upload and download yard's nextest archive.
  Its size is settled: 988 MB, made in 5 s once compiled and unpacked in 9 to 13 s on the lane's host (t-2306).
  Merging the integration binaries into one (t-856) shrinks it.
