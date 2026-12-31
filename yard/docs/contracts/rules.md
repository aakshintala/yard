## Rules

`yard job end` reads its form once, including from stdin, and asks yardd again in two cases, with a line on stderr per retry.
When yardd is unreachable: after 1 second, doubling the pause, for at most 60 seconds in all.
When yardd answers `deploying` (docs/design/worker.md, section 9a): after 1 second, doubling to at most 10 seconds, for as long as that is the answer; the 60 seconds start again after each such answer, since yardd may restart in between.
yardd gives `yard job end` that answer until the deploy is kept (t-2413).
Other errors are returned at once; when the limit runs out the last unreachable error is returned.
An identical repeat for the same job, outcome and JSON form returns the recorded handoff without another write; a different outcome or form is refused.
`yard slot run` also retries `deploying` at take and claim within its normal wait cap, naming the deploy on exit 75 if the cap runs out (t-3050; worker.md section 9a).
Other commands print a `deploying` refusal and exit 30.

1. Single writer.
   Only `src/store/` contains SQL or opens the database, and one process writes it.
   The `yard` command asks `yardd` over its socket; it opens the file itself only with `--direct`, for tests and recovery, and `yardd` holds an exclusive `flock` on `<store>.lock` for its lifetime (named after the file the configured path resolves to, its directory canonicalized and a symlinked file followed to its target, so two names for one file take one lock; a symlink whose target's directory does not exist is refused), so `Store::open_configured` in any other process, `--direct` among them, refuses while it runs and names its pid; that process holds a shared `flock` on the same file while its store is open, so `yardd` refuses to start beside it.
   `yard doctor` reads the store with `Store::open_read_only`, which writes nothing.
   A `--direct` run's jobs cannot run `yard job end`, and `yard --direct job end` is refused, so a review (behaviour and merge reviews too), verify or diagnose, whose result comes only through it, cannot end there: `yard --direct run` says at its start which of these it will not run, and on reaching one starts no job, writes no park or failure, prints `t-N is at <step>, which needs yardd: start yardd and it goes on from here` and exits non-zero, leaving the ticket at that step for `yardd`.
   The question pass is the exception: there its missing result reads as no questions, with a warning.
2. No derived ids.
   A ticket id is never worked out from a GitHub issue or PR number, nor the reverse.
   Keep `TicketId`, `IssueNumber` and `PrNumber` as separate types and never convert between them.
3. No state file.
   The conductor keeps nothing between passes: no file, no column for "current step", no cache of the PR.
   A new fact is a new event.
4. Position comes from the events and the PR.
   Do not branch on anything else to decide what a ticket does next; `position` stays pure (no clock, store or network).
5. Events are append-only.
   The schema refuses UPDATE and DELETE.
   Do not rename an event or remove a payload field; add a new one.
6. The store holds only what GitHub does not.
   A PR's head, checks and merge state are read from GitHub each time.
7. The conductor acts only while it holds the ticket's claim.
   Every write it makes to a ticket's record goes through a store call that checks the claim, renews it and writes in one transaction; when the claim is lost the call fails with `ClaimLost`, nothing is written and the pass ends.
   A ticket waiting on CI is in flight and keeps its claim.
   A parked ticket's claim is not renewed and lapses at its lease; only `after_merge.done` and `yard ticket close` release a claim.
8. The store takes time from the `Clock` port only, so tests control lease expiry.
   In debug builds, a real-process test sets `YARD_TEST_CLOCK` to a file containing nonnegative milliseconds to add to real time, and advances it by atomically replacing the file with a larger value.
   Every process given that file shares the skip.
   A test must not wait out a real time limit unless it tests real time itself, such as stopping a stuck program.
   Release builds do not include this facility.
9. Nothing under `yard/` names a path outside it, a home directory, a host, a user or an email address.
10. No async runtime; no `unwrap`, `expect`, `todo!`
    or `unimplemented!`
    outside tests (clippy denies them).
    A new dependency needs a reason in the PR body.
11. A job is recorded before it starts.
    The conductor writes the job's row and key, starts the job under that key, then records the handle.
    A step that runs a job first looks for the ticket's unfinished job of that kind and waits on it, asking `JobRunner::find` for it by key when no handle was recorded, so a pass that died never leads to two jobs in one worktree.
    A job ends in the same transaction under the claim as the write that records what it led to: its step's done event, `review.done` or `verify.done` with their findings, `job.retried`, the recorded build-slot wait, or the park; a pass that dies before that write leaves the job unfinished, and the next pass adopts it by key and starts no second job (`Store::end_job_with_next_write`, #97).
    Before a build job starts, the conductor has `Git::commit_patch` commit a diagnosis's `test_patch` by itself; it adds nothing when the patch is committed already, a patch that does not apply parks `job_failed`, and the commit is saved to the wip ref with its own `wip.saved` or `wip.failed`, appended at once, before the job starts (review-rounds.md, section 2e).
    Before the first build job of a step and ticket revision, the conductor appends `build.baseline` with payload `{"head": <worktree head>}`; its attempts share that head.
    A `questions.start_head` recorded before the questions job supplies that baseline when its `wip.saved` holds a different commit, so questions work counts; an unchanged questions job does not make a clean refresh count.
    A clean worktree at that head parks `nothing_built`, while a new head or changed files count as work (pipeline.md, D-1302-1).
    A legacy job with no baseline event retains the earlier recovery rule.
    A build job that succeeded with no `build.done`, in a record from before this rule, is taken as the build: the build step starts no job, and like the fix step commits the worktree when it changed or else records the worktree's head (#97).
12. `GitHub::open_pr` is idempotent by repo and branch: an adapter returns the branch's open PR when there is one.
13. `GitHub::post_resolution` is idempotent by marker: an adapter posts nothing when the agents App has already commented with the marker as the first line of the body.
    A comment by anyone else, or a marker that is quoted or not on the first line, does not count.
    The adapter posts the marker first, then the note.
14. The rule (`docs/design/settings.md`, The rule).
    A value somebody changes in answer to load, cost, a provider or a host is a setting: a key with a default, changed with no release and no restart.
    A value is a constant in code only when it is one of:

    | Class | Examples |
    |---|---|
    | Both ends must agree | The worker's heartbeat and silence times; message size limits on the worker link |
    | A name something outside pins | The `yard/review` status a ruleset requires; the `refs/yard/` namespaces; the lane branch's form |
    | A bound that protects the service | Request and body sizes, connection counts, the life of a sign-in code or a passkey challenge |
    | A format | The grammar of an imported issue's body; how a brief's sections are cut |

    A new number in code that fits none of these is a review finding.
