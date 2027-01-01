## 5. The check and its receipt

During a CI wait, queue tracking keeps the pass's first PR read after host checks taking less than ten seconds.
After host checks taking at least ten seconds it refreshes the PR; a failed refresh leaves no snapshot, and an access-only repo reads none (t-3296).

The local check stays a step yard runs, not something a job reports.
It runs when an author job ends `done` and the next node is `check`.

Rejected: the job calls a `yard check` command and its turn goes on.
The job then holds its turn open through a run that can take half an hour, and the receipt below already gives what the command was for.

### Receipts

A passed `check` node writes a receipt, and so does a passed `command` node that sets `receipt = true` (default false).
A receipt says the command's only result is its exit status for this tree.
A command that acts outside the worktree, one that uploads or notifies, must run every time and does not set it: `check_receipts` (`repo`, `tree`, `command_hash`, `tools`, `host`, `job`, `at`).
`tree` is the git tree of the head commit, `command_hash` is a hash of the command line and the names and values of `check_env`, and for a `check` node also the base the change was diffed against, `Git::merge_base` of the head and `origin/<main>` (ci-throughput.md section 4: the tests a scoped check chooses depend on it), and the head's commit (a check or build script may read it), `tools` is the worker's tools version (worker.md section 9), and `host` is the host that ran it.
A receipt is written only when the worktree was clean when the run started and when it ended, so a check that rewrites a lock file leaves none.

Before a `check` node or a `command` node with `receipt = true` runs, yard looks for a receipt with the same five values, written in the last `[repos.<name>] receipt_days` (default 3).
A receipt is good only on the host that wrote it: tests differ by operating system, and what a host has installed beyond yard's tools is not pinned and changes under it, which is what the age limit is for.
When one exists, the node is done with `pass` and `check.done` records `receipt: <job>` in place of a run.
So the same head checked again, on a ticket or another, does not run the check again; a head with the same tree as an earlier one but another commit does, for a `check` node (a `command` node, which diffs nothing, keys on the tree alone, so a fix that changed no file does not run it again).

A receipt is never written for a failure, and never read across repos.
`yard check forget <ticket>` deletes a ticket's receipts, for a role that has reason to distrust one.

### A failed check goes back to its author

`check` `fail` leads to a `job` node with `session = "continue"`: the session that wrote the code is resumed with the failed tests and the log.
This replaces the fresh check-repair job and `briefs/check-repair.md`, whose rules on what a repair may not do move into the prompt of section 4.
The limits on repairs per head are today's.

The full log a repair, or a group's fix, is named is a file the job can read on its own host (t-2292).
On `yardd`'s host it is the check's own log.
For a job on another host `yardd` sends the whole log in the order, never a part of it, and that host writes it as `check.log` in the job dir and names it in the brief.
One log goes per job, the repair's before the group's.
Where a log cannot be read or sent (one over 16 MiB is not sent), or the host's worker predates this, the brief says the full log is not available and gives no path.

### File size never gates

File size never gates a ticket (t-1051): yard has no step, event or job of its own for it.
It raises no ceiling and clamps nothing after a merge of main; `file-size-raise.sh`, `file-size-clamp.sh`, `Git::clamp_ceilings` and the code that wrote `check.file_size_only` and `check.ceilings_raised` are gone (t-1052).
Those two events stay readable in old records and are never written.
No check looks at file size either: `file-size.sh`, its ceilings file and its CI step are gone (t-1053), so a branch that grows a file past 800 lines passes every check.
A daily report that lists oversized files to split replaces the ratchet (t-1051).

Size is an architecture signal, never a gate (owner ruling 12-19): a daily review reads the largest, busiest files and files a split ticket for each one that carries more than one job.
`yard/scripts/file-size-report.sh` gives it its list, and no CI job runs it (t-1054, D-1054-1).
The report holds every tracked `.rs`, `.js` and `.md` file under `yard/` and `app/` over 800 lines, except any path with a `fixtures/`, `vendor/` or `node_modules/` component, `*.min.js` and `app/screens/*.txt`.
Each is one line, `lines commits path`, where commits are the commits on main (`origin/main` when the clone has it) touching the file in the last 7 days.
Lines are ordered by lines times commits, largest first, so a file with no commits in the window follows the busy ones; ties break by lines, then by path.
A big quiet file is still a split candidate: churn only orders the list.

### A check that could not run

A `check` or `command` that exits 75 with its own recorded build-slot timeout for a full-slot cause waits on `build_slot`, releases its lane and retries without recording `check.lost` (parks.md section 1).
This also applies to merge and host checks.
Otherwise, when exit 75 has an output line starting `not started: ` or containing `: not started: `, the last such line is a refusal.
A local check or command records `check.lost` once and parks `environment` immediately, quoting up to 500 characters of the line; no repair starts, and unpark retries the step.
A merge or host check retains its existing park reason and quotes the line too.
An exit 75 without matching slot evidence or a refusal, or a signal other than yard's own timeout, is recorded as `check.lost` for a local check or command: the node runs again and no repair starts.
Three such losses in a row on one head park the ticket `environment`; merge and host checks retain their existing treatment for unmatched exits.

### Narrow locally, full in CI

`[repos.<name>] check` should be the tests that catch a broken change quickly: the crates the repo's lanes usually touch, without the slow suites.
CI is the full gate, and `wait_ci` is where the ticket waits for it.
A local check that repeats CI doubles the time to a PR and proves nothing CI does not.
The measures of section 6 say when a repo's local check is too narrow.
Yard's tracked replacement, `yard/scripts/lane-check.sh`, runs source scans, fmt and conditional clippy, plus app tests on a Mac when the app changes; it runs no server tests.
The chief switches the live configuration after it lands (ci-throughput.md section 4).
The proposed crate-based replacement and its separate local-check decision are in crates.md.

A job runs only the tests for the code it changed, through `yard slot run`, except a command that compiles nothing, which runs directly in the worktree; `briefs/host-cpu.md` holds the list of what takes a slot (t-2014).
It runs them as evidence it works: a module filter, one test file, one named test, or the one browser test that covers the change in place of all of `console/check.sh`.
Those are examples, not the rule.
The whole suite runs in CI on the pull request, and a failure there goes to a `fix_ci` job (section 1); the job does not run the whole suite.
The build and fix briefs say so, and the job names each test it ran, with its command and result, in its handoff's `check`, which becomes the PR body's How to check.
New behaviour gets a new or changed test, named there; a test for the change that also fails on main is named as such and not fixed.
The reviewer reads the named tests against the diff, and a claim with no test or a weak one is a finding.
Those runs write no receipt: they are the job's own evidence, and the check yard runs is the record.

### A red main files its fix

A macOS-only break is found after merge by the timed `yard-macos` run, every three hours; a failed one starts a session for the repo's role (order.md, A failed listed workflow starts the repo's role), and its check run stays on that commit (t-2337).
While that commit is main's head and `check-macos` counts for `main_checks`, main reads red as below; yard's own repo leaves it out of the list.
A break main's own run finds after merge is fixed forward through a ticket: no revert, no merge hold beyond order.md section 4's.
yardd files that ticket (t-552).
It acts when main is red by its `main_checks` on a finished push run, the read of order.md section 4, "Which run decides main"; a run still going files nothing.
It reads the head's failed jobs' logs, takes the failing test names with the repo's `failed_test_pattern` (the libtest line when it has none; the counted failed checks' names when the logs name no test), and reads back up to 30 of main's commits for the newest that was green by the same `main_checks` (a failed workflow outside them does not disqualify it, and the workflow's name does not matter).
The head, the red read, the failed checks and the head again are read as one snapshot: if main moved between them nothing is filed and the next tick reads again.
A run is the head plus the Actions run and attempt of each failed check, so a rerun of one commit is a new run; a run already filed or noted is skipped.

A run is matched against yardd's open fix tickets by those names (D-552-1):

1. Overlap adds.
   A run that shares at least one failing name with an open `fixes_main` ticket's list adds to that ticket, the oldest when several overlap, and its new names join the list.
   A run that shares no name with any open one files its own ticket: a second, different break gets its own fix.
2. Only an open ticket is added to.
   A closed ticket is never reopened.
   A red run after its fix landed files a new ticket whose body begins "Red again after t-<n>".
3. "Adds to" is a `yard note` from yardd on the ticket: the run and its head commit, the range since the last green run, and the names new to the list.
   The ticket's body is not rewritten.
   The list the match reads is kept by yardd beside the ticket, never parsed from the body: `main_fix.filed` {`commit`, `run`, `tests`} and `main_fix.noted` {`commit`, `run`, `tests`, the new names} on the ticket's record, whose union is the list.

A new ticket is a bug filed by yardd, `urgent` and marked `fixes_main` (order.md section 4), in one transaction with its `main_fix.filed`.
Its body names the run and its failed checks, the range `<green>..<head>` with the commits in it (or says no green run was found in the 30), the failing tests, and failure contexts from each counted job's log and each failed job in the same Actions run, bounded to 40 lines and 4,000 bytes per log.
This includes shard failures behind an aggregate counted check, without taking logs from an unrelated run.
When no log matches a counted job or its run, the available failed logs are used as before.
Each `##[error]` gets preceding context no earlier than its step's `##[group]Run ` line, sharing the budget across failures.
With no error annotation, the excerpt is the tail before a `Post job cleanup:` or `Post job cleanup.`
line (or the log's end).
When an excerpt omits log content, yardd stores the full log as `<job>.log` on a self-addressed evidence post on the new ticket, in the same transaction as filing; this post wakes no role or activation.
The body gives `yard file get <id> --out "$TMPDIR/<job>.log"`, which a lane on any host can read with its existing lane token.
A log over the configured file limit keeps only its last allowed bytes, cut on a character boundary, and says so; a refused file leaves the ticket's excerpt and a line saying the log was not kept.
Jobs have no GitHub sign-in and cannot use `gh` to fetch logs; no GitHub token is passed to them.
A green run closes nothing: the ticket closes when its fix merges, like any other.

### One failure on many tickets

When one test fails on two or more tickets of a repo within that repo's `failure_group_hours` (repos.md section 2, default 24), yardd alerts the repo's role once (t-1213, D-1213-1).
It lives in `src/store/failure_groups.rs` (`Store::group_failures`), which the dispatcher runs for each repo every tick (`src/dispatcher/upkeep.rs`).
It is a query over the store, not over GitHub, and names no CI job.
A failure is a test identity: the tests of a `wait_ci.failed` and the `test` of each `flake.seen` (a pass on rerun included).
For a repo with `ci_verdict` the tests are the event's `new` list; for one without, `new` stays empty and the tests are in its `tests` list, each test the logs of the failed checks name, or `job:<workflow>/<job>` for a check whose log names none.
A failure that names only a job or a whole check is counted on no ticket (t-1720): a `job:` or `check:` name (`conductor::names_no_test`), or a verdict entry for a job with no test (`<workflow>/<job> ended failure`, no report, an unrun binary), which `wait_ci.failed` and `ci.tests_failed` list in `jobs`, as the verdict recorded them apart from its tests; yard does not tell them by their text, which a test's name can match.
The name says where something failed, not why, and a job that checks each branch's own diff, such as a mutation test, fails for each branch's own reason.
The cost is that a job broken for every ticket with no test named, such as a runner fault, raises no group alert.
A stale quarantine entry (`stale quarantine entry <file>`, ci-throughput.md section 1) is the branch's own file, not a test, so it is counted on no ticket (t-1252).
A name is cut to the bare test (`conductor::test_identity`) before it is counted: the verdict's full `<workflow>/<job>: <binary> <test>` and its ` (fixes_main target)` mark both go, so one test failing on an ordinary ticket and on its `fixes_main` ticket is one group.
A failure forgiven because main was already red on it is in neither list, so it is not counted.
A failure recorded before the merge (`merge.done`) of the test's closed flake ticket is not counted either (t-2961): it is the fault that ticket fixed.
One whose head already holds the merged commit still counts, whenever it was recorded; yardd asks its own clone of the repo, fetching a commit it lacks, so a removed worktree changes nothing; when git cannot answer (a head that was never pushed from another host, say) the older failure is not counted.
An open ticket with the same test beside the closed one does not stop this: it only names what covers the alert.
With no closed flake ticket for the test in the repo, or no merge known for it (a quiet close, a host ticket), every failure counts.
"Same cause" means the same recorded name.
A repo that wants such a job's failures grouped sets `failed_test_pattern` to read the cause from the job's log (repos.md section 2), and two tickets with the same cause then alert as one test does (with `ci_verdict`, `new` comes from the test reports, so the pattern adds no cause to it); yard itself knows no job by name.
A pipeline whose `wait_ci` `fail` has no `fix_ci` edge writes no `wait_ci.failed`; `ci_failed` writes `ci.tests_failed` {`commit`, `tests`} on it instead, the same tests by the same rules, and the groups count it as that event.
The caller parks or runs yardd's own CI fix round as before.

Tests reaching the threshold on the same set of tickets in one pass share one alert naming every test and its coverage.
The alert sweep gives the role every grouped test name even when the board moves long text into the post's detail.
The shared post is recorded in a `ci.failure_grouped` event for each test, so the existing per-test window suppression remains in force and one reply answers the shared alert.
Tests with different ticket sets remain separate.
A JUnit case reporting a failed build remains a failure for repair, but is listed separately as `build_failed` on `wait_ci.failed` and is not a flake sighting or a failure-group member; older events without that field retain their original meaning.
Where only job logs are available, an explicit failed-build message applies to the names from that job's log, since the log does not reliably associate output with an individual test.
The markers read are `error: could not compile`, `did not build:`, and `build failed` (case-insensitive).

The alert is a `yardd` post of kind `alert` to the repo's role (`[repos.<name>] role`, else its triage role) naming the tests and the tickets, and the open ticket of that repo that covers the test when one does: its open flake ticket; else the ticket main's quarantine lists it under, read from the repo's newest `flake.seen` of the test inside the window: the `flake.sighted` with `quarantine` set that the same sighting wrote on the listed ticket, which names the ticket the test was seen on (a sighting that found the test unlisted writes none, so an entry since removed or moved covers nothing, and a `flake.sighted` that only tracks a test after `--into` or during a close is no quarantine); else the oldest open `fixes_main` ticket whose `main_fix.filed` and `main_fix.noted` lists name the test (`is_target`, so `store::t::slow` matches a fix for `slow`), not any open fix for red main.
`ci.failure_grouped` {`test`, `tickets`, `post`, `covered`} on the group's newest ticket records it, and no second alert for that test and repo is posted while one is within the window.
Past the window, the test alerts again only once two tickets have failed on it inside the new window.

A failure of a test whose flake ticket (in the same repo) is closed reopens that ticket rather than filing a new one, whatever the close reason, unless the failing head lacks its merged fix commit, and whether the test passed its rerun (`flake.seen`) or failed it too: `ci_failed` reopens the ticket of each failed test, on a pipeline with a `fix_ci` edge as it writes `wait_ci.failed` and on one without as it writes `ci.tests_failed`.
A recurrence while the close is still under way is noted on the ticket and reopens it once the close finishes, except when its head lacks the merged fix.
Such a sighting is recorded without reopening or filing, and wait_ci merges main and runs CI again rather than starting a fix job for that test.
A ticket without a merged fix reopens as before.
A branch's own repeated failure is the exception (D-1520-1): a test in the verdict's `new` list that failed twice on a head holding the fix, while main passes it, is only noted on the closed ticket, and a second ticket doing so posts to the repo's role.
Contracts.md's flake ticket paragraph and move.md section 4a hold the rule.
