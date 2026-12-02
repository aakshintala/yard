# Yard: contracts

What the stage 1 modules promise each other. `spec.md` says why; this page says where things live and what must not break. Change a contract in its own PR, not inside a feature.

## Module map

| Path | Holds | Edit it for |
|---|---|---|
| `src/types.rs` | Ids (`TicketId`, `IssueNumber`, `PrNumber`, row ids), `CommitSha`, `Timestamp` (Unix milliseconds) | A new shared id. Additions only |
| `src/store/mod.rs`, `store/migrations/`, `build.rs` | `Store`, open and migrate, the schema | A schema change: add one file to `store/migrations/` and nothing else (see Migrations below) |
| `src/store/tickets.rs` | Tickets, dependency edges, `ready_list` | Ticket fields, edges, import, publishing state |
| `src/store/claims.rs` | `claim`, `claim_for_close` (the same claim, ignoring open blockers; the conductor uses it only for a requested close), `renew_claim`, `release_claim`, `Held` (the claim a write is made under) | Leases, sweep path claims |
| `src/store/events.rs` | `append_held` (the conductor's append), `append_event` (for anyone else), `events` | Event queries |
| `src/store/runs.rs`, `slots.rs`, `reviews.rs` | Runs and jobs; caps per host; reviews and findings | Spend, slot accounting, review records |
| `src/store/decisions.rs` | Decisions on a ticket (`D-<ticket>-<n>`), owner answer or team decision | What the resolution note states |
| `src/store/posts.rs` | The board: posts, topics, reads and waits | `yard post`, `yard read`, `yard wait`, `yard close` |
| `src/store/tokens.rs` | Tokens (hash only, never the token), revoke, the conditional rotate, the append-only `audit` record | Token storage |
| `src/conductor/step.rs` | `Step`, `Outcome`, `Wait`, `ParkReason`, `ParkReport` | A new park reason or wait. Additions only |
| `src/conductor/event.rs` | `Event`: the names and payloads below | A new event. Additions only; update this page |
| `src/conductor/position.rs`, `rounds.rs` | `position` (pure), `Facts`, `Rounds` | Where a ticket is; the round brakes |
| `src/conductor/drive.rs` | `Conductor::run`: what each step does | Step behaviour: reruns, model choice, after-merge work |
| `src/ports/<port>/mod.rs` | The trait and its value types | A change to the port's contract. Update the fake and the adapter in the same PR |
| `src/ports/<port>/live.rs`, `fake.rs`, `remote.rs` | The real adapter; the fake; the adapter over a worker's connection | The ticket that builds that adapter |
| `src/cli.rs`, `src/main.rs` | The `yard` command; one JSON value per command | A new subcommand |
| `src/worker/` | `yard worker` and its messages with `yardd` (`protocol.rs`) | The worker protocol; `docs/design/worker.md` |
| `src/service/`, `src/dispatcher.rs`, `src/bin/yardd.rs` | `yardd`: the socket server, the dispatcher, the build cap and merge hold around a pass, backups | Scheduling, caps, brakes, the CLI's socket |
| `src/service/actor.rs`, `src/service/tokens.rs` | The actor per request (peer uid, token), token format and hash; `yard token` | Who is asking (design: `docs/design/identities.md`) |
| `tests/end_to_end.rs` | One ticket through the conductor on fakes | A case for new conductor behaviour |

One ticket owns one row. A ticket that needs another row's file adds to it and changes nothing that is there.

## Migrations

- A migration is one file in `src/store/migrations/`, named `<YYYYMMDDHHMM>_<slug>.sql`: the UTC date and time it was written, then lowercase letters, digits and `_`. The files from before this rule keep their names, `0001_tickets.sql` to `0013_posts.sql`; they sort before every dated name.
- `build.rs` lists the directory in name order at compile time. There is no list to edit, so two branches that each add a migration do not conflict.
- The store records each applied migration by name in the `migrations` table (`name`, `applied_at`). At open it applies, in name order, every known migration not recorded, each in its own transaction with its record. A migration that merges after one that sorts later has been applied still runs.
- A recorded name this build does not know is refused at open: the binary is older than the store.
- A store from before the `migrations` table is adopted at its first open: the first `user_version` names are recorded as applied, and `user_version` is set to 1000000 so a binary from before refuses it.
- A migration, once on `main`, is never edited. Fix it with a new migration.

## Events

A step that finishes appends `<step>.done` to the ticket's record. The store keeps `seq`, `ticket`, `name`, `payload` (a JSON object) and `at`.

| Name | Payload |
|---|---|
| `claim.done` | `holder`, `worktree` {`path`, `branch`} |
| `questions.done` | `job`, `questions`: the question pass ran at claim; empty passes straight through, otherwise the ticket parks with `questions` |
| `questions.answered` | `by`: surveyor settled the questions (its answers are decisions on the ticket); the lane goes on. `yard answer` appends it with `unparked`, after recording the answer as a `role` decision, in one transaction |
| `diagnose.done` | `job`, `report` (where the report is) |
| `build.done` | `job`, `commit` |
| `check.done` | `job`, `commit`: the worktree's head when the check started; a check whose head moved while it ran is not recorded |
| `check.failed` | `job`, `commit`, `tests`, `log`: the local check on `commit` failed in a way the lane can repair (a failed test the base does not share, or no test named); `tests` are the failed tests and `log` the check's full output. The job that made `commit` runs next to repair it |
| `check.repaired` | `job`, `commit`: the repair job made `commit`, the head from here on, not yet checked |
| `worktree.moved` | `commit`: before the check or the push, the worktree's head was `commit`, not the head the record gives (someone committed there by hand). The fold takes `commit` as the head, not yet checked |
| `push.done` | `commit` (the commit pushed) |
| `open_pr.done` | `pr` |
| `wait_ci.done` | `commit` (every check passed on it) |
| `wait_ci.rerun` | `commit`, `tests`, `runs`: GitHub accepted a rerun of the failed jobs on `commit`; `runs` are the Actions runs rerun, each `{run, attempt}` with the attempt asked for; `tests` are the failed tests the first attempt's logs named. A later `wait_ci.rerun` on the same commit adds its runs and tests |
| `wait_ci.merged_main` | `commit`: the PR conflicted with main at the CI wait or the merge step and merging main made `commit`, the new head |
| `flake.seen` | `test`, `commit`: `test` failed in CI on `commit` and passed when rerun |
| `flake.filed` | `test`, `ticket`: a flake ticket was filed for `test` |
| `host.filed` | `test`, `ticket`: a host ticket was filed for `test` |
| `finding.filed` | `finding`, `ticket`: a verify judged `finding` older than this change; it closed and `ticket` was filed for it |
| `review.done` | `job`, `review`, `commit`, `findings` (ids; empty means approved), `kind` (`code` for Standards and Spec, `behaviour`; `code` when absent). The first review is done once both kinds are recorded |
| `fix.done` | `job`, `commit` (the new head, or the head before when the fix changed no file), `round`, `report` (where the fix job's final text is; absent in older records) |
| `verify.done` | `job`, `commit`, `open` (finding ids still open, including any the verify added), `surveyor` (of `open`, the `UNDECIDED` findings whose proposed doc line changes what a user sees; empty when absent) |
| `findings.settled` | `findings`, `by`: surveyor settled findings held for it; written by `Store::settle_findings` with closing them; `yard settle` also records the ruling as a `role` decision in that transaction |
| `tier.raised` | `to` (`deep`), `paths`: the conductor found the branch's diff under a deep path of the repo and raised the ticket's review tier. Written once, the first time a job launches with the diff in place; the effective tier is the higher of the set tier and this raise |
| `tier.set` | `tier`, `by`: a role set the ticket's tier with `yard ticket tier`, which also writes the tier on the ticket in the same transaction. Not a conductor event |
| `merge.done` | `pr`, `commit` (the merge commit) |
| `close.requested` | `reason`, `by`: close with no merge (won't-do, duplicate, split, abandoned). Appended by anyone, or by `yard ticket close`, which also drops any live claim in the same transaction; the next step is after-merge |
| `after_merge.pr_closed` | `pr`: a close request's PR is closed, by this pass with a comment naming the reason, or found closed without a merge (no comment). A PR merged by hand makes the ticket merged, so this is not written |
| `after_merge.noted` | `issue`: the resolution note is on the issue |
| `after_merge.issue_closed` | `issue` |
| `after_merge.worktree_removed` | `path`: the worktree and its build output are gone |
| `after_merge.branch_deleted` | `branch`: the remote lane branch is gone (already gone is success) |
| `after_merge.done` | `unblocked` (ticket ids) |
| `parked` | `step`, `reason`, `seen`, `logs` |
| `rounds.acknowledged` | `by` |
| `spend.stopped` | `tokens`, `median_tokens`: the spend brake stopped the ticket, at launch or before one of its jobs starts; appended by `yardd`, not the conductor. The brake counts tokens only: wall time is not spend |
| `unparked` | `by`: `yard unpark` or `yard answer`; `yardd` launches a ticket whose last record is `parked` or `spend.stopped` only once this follows |

`job`, `review` and finding ids are row ids in the store. `reason` is one of `job_failed`, `merge_conflict`, `ci_failed`, `ci_missing`, `pr_closed`, `round_limit`, `questions`, `surveyor`, `head_moved`, `no_progress` (the last three events were equal; `seen` names the event), `pass_failed` (appended by `yardd` after three passes in a row end in an error; `seen` carries the last error). `review.done` is written in one transaction with the review and its findings, `verify.done` with the findings it closes, the tickets it files for pre-existing findings (`finding.filed`) and the findings it adds, and `after_merge.done` with closing the ticket and releasing its claim. The conductor skips any name it does not know, but for the no-progress rule below, so another module may append its own events to a ticket.

A failed check on the pushed commit is rerun once: the conductor calls `GitHub::rerun_failed` and, when GitHub accepted the rerun, appends `wait_ci.rerun`, and the pass ends as a wait. When a failed run has not completed, `rerun_failed` asks for nothing and the pass ends as a wait with nothing appended. A failed check that is not an Actions job, or a rerun GitHub refuses, parks with `ci_failed` and the reason, with no rerun recorded. Each check in a PR read carries the Actions run and attempt it belongs to; a check with none counts as attempt 1. After a rerun, a failure on an attempt below the one `wait_ci.rerun` asked for is the old attempt still showing, and the pass waits; a failure on that attempt or later parks with `ci_failed`. Failed means completed with any conclusion but success, neutral or skipped. `rerun_failed` is idempotent by run attempt, so a pass that died between asking and appending reruns nothing twice. When CI then passes, the pass appends a `flake.seen` per test `wait_ci.rerun` named, a flake ticket with `flake.filed` for each test some record shows seen before, and `wait_ci.done`, in one transaction. A failed local check whose every failed test also fails on the base (`JobOutput::Check`; the base run needs the repo's `check_tests`, and with none no failed test counts as failing on the base) while CI on the base branch is green files a host ticket with `host.filed` per test and appends `check.done` in one transaction, and does not park. `Store::file_once` files each test name once across every record, for flake and host tickets alike. A failed local check where at least one failed test does not fail on the base, or that names no test (a compile, format or lint error), goes back to the lane once: when the head was made by a build or fix job and that build or fix round has not had its repair, the conductor appends `check.failed`, then starts that job's kind again (`build` after a build, `fix` after a fix round) with the same brief and findings plus the section in `briefs/check-repair.md`: the failed tests, the last 200 lines of the check's output and the path of the full log. Its commit is recorded as `check.repaired` and the check runs again on it. One repair per build and one per fix round: a second failure parks with `job_failed` as before. A head no build or fix job made (`worktree.moved`, `wait_ci.merged_main`) parks with no repair. A repair that leaves the head where it was parks with `job_failed`, saying it changed nothing; nothing is recorded as `check.repaired` and the check is not rerun. A pass that died while the repair job ran finds it unfinished and waits on it, as at the build and fix steps. A pass that died after the repair job finished and before `check.repaired` finds that job (the build or fix job of the failure's kind with a later id than the failed check) and takes the head's commit as its result, starting no second repair. With no such job, a head other than the one `check.failed` names is someone's commit by hand: the conductor appends `worktree.moved` and checks that head, with no repair.

A failed job parks at once with `job_failed`: no rerun and no step up the model ladder (#2). A job counts as succeeded when `delegate` records `DONE` or `DONE_WITH_CONCERNS` and, for review and verify, its output parses; `BLOCKED`, `NEEDS_CONTEXT` and `ERROR` fail (#14, #30). The output parses when it ends with one fenced `yard-review` or `yard-verify` block, then at most one `STATUS: <WORD>` line. A verify that names a finding id it was not sent fails the job (#14). Tokens are `inputTokens + outputTokens`, unknown (NULL) when the record lacks either (#14). While a job runs, the conductor waits in slices of half the lease and renews the claim between them; a failed renewal is `ClaimLost` (#14).

After merge runs in sub-steps, each appended after its work: for a close request, the PR close (`after_merge.pr_closed`), then the note, the issue close, the worktree removal, the remote branch delete, then `after_merge.done`. A close request reads the PR's state from GitHub once; a PR merged by hand makes the ticket merged, and one already closed without a merge gets no comment. A ticket that is internal or has no issue skips the first two. A pass that dies resumes at the first sub-step the record does not show. `GitHub::post_resolution` is idempotent by a marker naming the ticket, so a pass that died between posting and appending posts no second note. The worktree removal runs whether or not the record names a worktree: `Git::remove_worktree(repo, ticket)` finds it by repo and ticket, and succeeds when there is none, so a claim that conflicted or died before `claim.done` leaves nothing behind (#16). A close request first stops every unfinished job of the ticket and records it `failed`, before anything is posted, closed or removed (#12). One pass runs per ticket per host, under an exclusive OS lock on the ticket's file in the passes directory, held for the whole pass and released when the guard drops. A second pass is an error (`PassRunning`), or, when a close is requested, a wait (`pass_running`) with nothing recorded (#12).

## Reviews

Every model job's brief is the ticket's title and body, then an `## Amendments` section listing its settled decisions (`D-<ticket>-<n>`), which override the ticket text. Briefs live in `briefs/<kind>.md`, one per model job kind.

- The question pass (`questions`) runs once after the claim. Questions park the ticket with `questions` until `questions.answered`.
- The first review is two jobs, each on a model family other than every family recorded on the ticket's build and fix jobs (each job's row records its model and family when it starts, and the live runner refuses to start a review or verify on one of those families): `review` (Standards and Spec, and whether the diff stays in scope) and `review-behaviour`. Each records its own review and `review.done`. Every finding blocks.
- After a fix, the verify is scoped: it gets the open findings, the fix diff (`git diff <head before the fix>..<head>`) and the fix job's report, answers each, and may add only a new P1 that the fix diff introduces. It never re-reviews the rest. A fix that changes no file (it refuted every finding) is not committed: `fix.done` keeps the head, and the verify gets an empty diff and judges the refutations on the report.
- A verify lists in `preexisting` the findings about behaviour this change did not introduce. Each closes and gets a ticket of its own, once across every record.
- Settlement is final. A verify is recorded without any finding the store shows closed, and the position ignores a verify's mention of a finding that `findings.settled` covers, before or after it.
- An `UNDECIDED` finding closes by a doc line the fix proposes. A verify holds a user-visible one for surveyor; when every open finding is held, the ticket parks with `surveyor` and does not merge until `findings.settled`.
- A finding is `UNDECIDED` when its text starts with `UNDECIDED:`; the verify, not the reviewer, decides whether it is user-visible (#19). Findings held for surveyor are left out of the next fix job's input but still go to the verify (#19). The first review runs one kind per pass, `review` then `review-behaviour`, so a pass that dies between them redoes only the second (#19). A model's family comes from config, not from its id (#19). The questions brief asks only what must be settled to meet the ticket's done-when list, or what changes what a user sees (#33).
- `yard answer` records the answer as a decision of kind `role` and appends `questions.answered` and `unparked`; it fails unless the ticket's last record is the `questions` park. `yard settle` fails, writing nothing, when any finding is not held for surveyor, and does not append `unparked`. A `role` decision is settled when recorded, so it reaches the briefs' amendments; the resolution note labels it `role` (#32).
- Reviewers only answer; they never edit, commit, push or comment. The verdict reaches GitHub as the reviewer App's status on the exact head merged.

## How the position is derived

`position(kind, events, pr)` returns `Run(step)`, `Wait`, `Park(report)` or `Finished`, and the round count.

- The next step is the first one the record does not show as done. Check, push and wait-CI are keyed on the branch's newest commit, so a fix commit goes through them again before its verify.
- A round is one fix and its verify. Starting round 4 or later sets `alert`; starting round 6 or later without `rounds.acknowledged` parks with `round_limit`.
- A ticket is `open` or `closed`. Kinds are `task`, `bug` and `sweep`; every `bug` gets a diagnose step before its build (#2).
- The ready list is the open tickets with no open blocker and no live claim. `claim` fails while any live claim exists, the caller's own included; an expired claim is replaced by the next claim, not swept; a closed or blocked ticket cannot be claimed. A live claim held by someone else is an error, not a park (#2). `yard ticket block` refuses an edge that would make a cycle (#12).
- `parked` is a record, not a state. The next pass derives the same step and tries it again.
- The PR is read only through `GitHub::read_pr`, which compares the head to the pushed commit. While the PR is open, a different head or an empty check list is `Wait`, never a state. An empty check list at the pushed head is `ci_missing` once the window has run out: the pass parks the ticket when the PR is open at the pushed head, not conflicting, with no checks, and `push.done` for that head, or the latest `unparked` if later, is more than `ci_start_minutes` (per `[repos.<name>]`, default 15) ago. The clock is the store's, read in the conductor's pass, not in `position`; the park reads "no check started on <7-char sha> in <whole minutes> minutes" and nothing re-triggers CI. A check list that is not empty is never `ci_missing`. A merged or closed PR is read as that, whatever its head and checks.
- A PR read carries whether GitHub reports the PR as conflicting with its base; while GitHub is still computing it, it counts as not conflicting. A conflicting open PR at the pushed head is read as it is, with no checks: GitHub runs none on it. At the CI wait, a conflicting read merges main into the worktree (never a rebase): a clean merge appends `wait_ci.merged_main`, and check, push and wait-CI run on the new head as after a fix; a conflict parks with `merge_conflict` and the paths, leaving the worktree as it was. The merge step does the same with a conflicting read, under the same cap. A merge of main changes no reviewed code: the reviews and verifies recorded before it still count, so after its CI wait the ticket goes straight back to the merge step. When the worktree's head is ahead of the record (a pass that died after the merge commit, or a role or lane that resolved a conflict there), the conductor adopts it as the merge. After two `wait_ci.merged_main`, a conflicting read parks with `merge_conflict`.
- Merge needs a read it can trust: at Merge, a `Wait` read or no read is `Wait`. Review runs on a `Wait` read once CI passed on the head.
- A moved worktree is checked again. Before the check step and before the push step, the conductor reads the worktree's head (`Git::current_head`). When it differs from the head the record gives, it appends `worktree.moved` with that commit and ends the step; the next position is the local check on it, then the push. The check reads the head again when its job ends: when it moved, the check is not recorded, passed or failed, and the step ends the same way. A check job records the commit it was started on; a check left unfinished by an earlier pass is adopted only when that commit is the head now checked, and otherwise is stopped, ended as discarded, and a fresh check runs (#56).
- No progress parks. When the last three events of a ticket are equal in name and payload, the position is a park with `no_progress`, at the step the record gives, naming the event. Every event counts, whether the fold knows its name or not: an intervening `tier.set` breaks a run, and three equal events of a name the fold does not know make one. The one exception is `parked`, which neither joins nor breaks the run, so the park this rule writes does not end the run it reports; `unparked` breaks it. The rule is in the fold, so it holds across passes and restarts (#56).
- A head the record never pushed is `head_moved` when git says it is not in the history of the pushed commit. The conductor asks `Git::is_ancestor` (which fetches the branch first) only for a head that is not a pushed commit and that GitHub shows while the PR is open. A head that is an ancestor, such as an earlier push or the base, is a `Wait`. The park names both commits. Yard never force-pushes or adopts the outside commit; a role decides. If GitHub later shows the pushed commit again, the next pass derives the position afresh and carries on.

## Adapters

- GitHub: the agents App opens PRs, reads them and merges; the reviewer App only posts the review status, under the context `yard/review`. Merge is a squash merge sent with the head `sha`: 409 is `HeadMoved`, 405 `NotMergeable` (#13). A PR read is three calls (the PR, check runs, commit statuses), each paged until a short page, plus one call per failed Actions check for its run and attempt (#13, #17). An installation token is scoped to one repo and renewed 50 minutes after it was made (#13). The JWT's times are taken after the key is read, just before signing; a 401 is retried once with a fresh JWT and token, and a second 401 fails (#29).
- Rate limits: a 429, a 403 that gives a wait, or a 403 that names a secondary rate limit is retried up to 3 times while the waits of one call add up to at most 60 seconds; a response that gives no wait gets a default one. A longer wait is not slept: the call returns `PortError::RateLimited` with the time GitHub gave, and the conductor ends the pass as `Wait::RateLimited`, not as an error. A plain 403 is a permission error and is not retried (#13). Every request, retries included, goes to the `github_calls` log, tagged with the ticket it was made for (#13).
- Git: one writer per clone. Prune, fetch, worktree add, push and worktree removal, which write the clone's shared refs or worktree list, each take an exclusive lock on a file under `<clones>/.yard-locks/`, and block rather than fail; a commit or a merge in a lane's worktree writes only that lane's branch and takes no lock (#32). The repo must be exactly `owner/name`, so it cannot place a worktree outside the roots (#11). `merge_main` aborts a conflicting merge and reports the paths; `commit` fails when nothing changed; `push` sends `<sha>:refs/heads/<branch>` for the head it returns and never forces. Every command has a timeout, runs with every inherited `GIT_*` variable removed and `GIT_TERMINAL_PROMPT=0`, and reads its output from temp files, so a hook's child that holds the output does not hold the call (#11).
- The local check runs as a child of `yardd` in its own process group, with a cleared environment: `PATH`, `HOME`, `USER`, `LANG`, `CARGO_HOME`, `RUSTUP_HOME`, the names in `check_env`, and a per-lane `TMPDIR`. Briefs are read at run time from the installed briefs directory (#14).

## Service

- The lane cap counts a ticket from the time this host holds its claim, whether it is running, waiting on CI or parked. A parked ticket keeps its lane until its lease runs out or it is unparked (#20).
- A red main stops new launches in that repo and holds its merges: `HoldMerges` answers `merge` with `RateLimited`, which the conductor already turns into a wait. In-flight tickets keep running. Pause and red state are in memory: a restart resumes launching and rereads main. Main counts as red while its CI is running (#20).
- A sweep holds its whole repo: it does not start beside another lane there, and nothing starts there while it is in flight (#20).
- The spend brake needs at least 3 merged tickets and uses their upper median. It is checked at launch and before each job starts, and does not stop a ticket again once `spend.stopped` is in its record (#20).
- Build, fix and check jobs take a build slot; diagnose, review, verify and questions do not. A start that finds every slot taken waits at most half the lease, then ends the pass as a wait. A job found again by key after a restart holds a slot only when the runner still has it (#20).
- A pass that ends in an error is retried after the wait; the third error in a row parks the ticket with `pass_failed`. A `PassRunning` error neither counts nor resets the count. The count is in memory, and `yardd` appends the park without the claim (#32).
- Each request resolves an actor: a peer on yardd's own uid is `admin`; otherwise a live token's identity, its `bind_uid` matching the peer; otherwise `uid:<n>`. `yard token issue`, `list` and `revoke` are admin only and `rotate` acts on the token presented, under every `enforce` value; a bad token is `unauthorized` for `yard token` and logged for every other command, which runs as before. Claims carry `gen`, from a store-wide counter, never reused.
- The socket mode is 0660. The server refuses any request that names a path; a body file goes over the socket as stdin. `yard run` through `yardd` goes through the dispatcher's admission and runs as `run@<host>` (#20). Backups are `VACUUM INTO` every `backup_secs`, keeping the newest `backup_keep` (#20).

## Console

- `[console] listen` is a socket address such as `127.0.0.1:7878`. Absent, `yardd` opens no TCP port. Until the console has sign-in (passkey slice), an address that is not loopback fails to load (#61).
- `yardd` serves `yard/console/` compiled into the binary: `index.html` at `/`, `app.js` and `app.css` at their names. The fixtures are not served. `GET /api/system` returns the system table of `docs/design/console-api.md`, with `quota: []` (#61).
- `GET` and `HEAD` only; any other method gets 405. A `..` in the path gets 400, a request line and headers over 8 KiB get 431, a body over 64 KiB gets 413, an unknown path 404. At most 16 connections at once, a thread each; one over the cap is closed unanswered. A client gets 5 seconds to send its request. Every response has `Connection: close`, `X-Content-Type-Options: nosniff` and a CSP starting `default-src 'self'`; `/api/` responses, and every refusal written before the path is known (400, 413, 431), add `Cache-Control: no-store`; a refusal to a `HEAD` request has no body (#61).

## Board

Posts are what an agent or the owner writes on purpose. They are not events: they sit in the `posts` table (migrations `0013_posts` and `202612022136_board_topics`), outside every ticket's record, and the conductor never reads them.

- Columns: `id` (ascending), `at` (ms), `sender`, `addressee`, `kind`, `ticket` (optional ticket id), `reply_to` (optional post id), `body`, `topic` (the root's id, on a `reply`, `answer` or `closed` and on no other post). Names match `[a-z][a-z0-9-]*`; `all` is an addressee, never a sender. The body is stored as given.
- Kinds: `question`, `answer`, `decision`, `alert`, `report`, `note`, `reply`, `closed`. Every kind but `reply`, `answer` and `closed` needs `--to`, and may carry `reply_to` as a plain pointer that no topic rule touches.
- A topic is a root post, a `question` or a `note`, and every `reply`, `answer` and `closed` in it. A reply to a reply is in the root's topic: `yardd` stores the root's id in `topic`. A topic is open until an `answer` or a `closed` post is in it. A question or note from before topics is a topic with no replies; one an answer replied to is closed.
- Who may write in a topic, and to whom. In a topic between two names, only the root's author and recipient may write a `reply`, `answer` or `closed`, and each is addressed to the other party. In a topic for `all`, anyone may reply: a reply by anyone but the author goes to the author, the author's goes to `all`, and only the author may close it. `--to` is optional on a `reply` or `answer`; when given it must equal the derived addressee, or the post is refused.
- `reply` (`yard post --kind reply --reply-to <id>`) names any post in a topic; one whose target is in no topic is refused. `answer` is a reply that closes, and its topic must be a question's; it may name any post in it. In a topic for `all` only the author may answer, as only the author may close. `closed` is written only by `yard close <id> --by <name> [--text ...]`: it replies to the post named, carries the root's ticket and the text (empty when none), so the record shows who closed the topic and when. Its sender is the root's author or recipient.
- A `reply`, `answer` or `close` on a closed topic is refused with `topic <root> is closed`, writing nothing.
- Who owes the next post in an open topic: the party that did not write the last post, which is the last post's addressee. In a topic for `all` that is the author when someone else wrote last, otherwise `all`.
- `yard read --topic <id>`, with any post id in the topic, prints `topic`, the root's id, then `open` and who owes, or `closed` and `-`, tab-separated; then the root and every post in the topic, oldest first, in the `read` format.
- `yard read --for <name> --open-topics` prints the open topics the name takes part in, oldest first, one tab-separated line each: root id, kind, ticket or `-`, the other party, who owes, and the root's first line escaped. In a topic between two names both take part; in one for `all`, the author and everyone who has written in it. The other party of the author of a topic for `all` is `all`.
- `yard read --open-questions` lists the questions whose topic is open, in the `read` format. `yard wait` returns replies and closes addressed to the waiter as it does other posts.
- `yardd` is the only writer. `yard post`, `yard read`, `yard wait` and `yard close` go through the socket, or open the file with `--direct`.
- `yard wait` holds no transaction and reads at most twice a second. A waiter whose client disconnects stops within that interval.

## Rules

1. Single writer. Only `src/store/` contains SQL or opens the database, and one process writes it. The `yard` command asks `yardd` over its socket; it opens the file itself only with `--direct`, for tests and recovery.
2. No derived ids. A ticket id is never worked out from a GitHub issue or PR number, nor the reverse. Keep `TicketId`, `IssueNumber` and `PrNumber` as separate types and never convert between them.
3. No state file. The conductor keeps nothing between passes: no file, no column for "current step", no cache of the PR. A new fact is a new event.
4. Position comes from the events and the PR. Do not branch on anything else to decide what a ticket does next; `position` stays pure (no clock, store or network).
5. Events are append-only. The schema refuses UPDATE and DELETE. Do not rename an event or remove a payload field; add a new one.
6. The store holds only what GitHub does not. A PR's head, checks and merge state are read from GitHub each time.
7. The conductor acts only while it holds the ticket's claim. Every write it makes to a ticket's record goes through a store call that checks the claim, renews it and writes in one transaction; when the claim is lost the call fails with `ClaimLost`, nothing is written and the pass ends. A ticket waiting on CI is in flight and keeps its claim; only a park that waits on an edge gives it up.
8. The store takes time from the `Clock` port only, so tests control lease expiry.
9. Nothing under `yard/` names a path outside it, a home directory, a host, a user or an email address.
10. No async runtime; no `unwrap`, `expect`, `todo!` or `unimplemented!` outside tests (clippy denies them). A new dependency needs a reason in the PR body.
11. A job is recorded before it starts. The conductor writes the job's row and key, starts the job under that key, then records the handle. A step that runs a job first looks for the ticket's unfinished job of that kind and waits on it, asking `JobRunner::find` for it by key when no handle was recorded, so a pass that died never leads to two jobs in one worktree.
12. `GitHub::open_pr` is idempotent by repo and branch: an adapter returns the branch's open PR when there is one.
13. `GitHub::post_resolution` is idempotent by marker: an adapter posts nothing when the agents App has already commented with the marker as the first line of the body. A comment by anyone else, or a marker that is quoted or not on the first line, does not count. The adapter posts the marker first, then the note.
