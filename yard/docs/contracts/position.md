## How the position is derived

`position(kind, events, pr)` returns `Run(step)`, `Wait`, `Park(report)` or `Finished`, and the round count.

`values/src/values/` owns typed event decoding, the full-history `Facts::fold`, placement, group membership, review supersession and the pure pipeline walk and round rules.
They take shared values only: no Store, Config or execution callback.
`src/ticket_state/` and the conductor retain their existing paths as re-exports of the same definitions; persistence adapts tickets into `Shape`.
Pure park-hint assembly lives in `values::step`, with matching and hint inputs in `values::environment_hint`; `ticket_state::step` is a compatibility re-export.
Configured hint inputs are assembled upstairs; merge measurement stays in `ticket_state`.
Strict read errors and lenient drop reporting stay in the conductor's event reader.
This boundary changes neither event payloads nor stored state.

`src/ticket_state/position/tests/orders.rs` checks safety rules over every order of events up to a set length and longer random ones, for the default pipeline; a new event goes in its table, or in its list of those left out, with why.

- The next step is the first one the record does not show as done, found by walking the pipeline (`values/src/values/pipeline_history.rs`; `yard pipeline show` prints it) from its first node: a done node is passed along the edge of its outcome.
  Only the built-in `default`, this order, exists yet.
  Check, push and wait-CI are keyed on the branch's newest commit, so a fix commit goes through them again before its verify: the walk comes back round to the first `review` node, whose job after a fix is the verify.
  A `group` node is one place in that walk: the next step is its first member not done, in `members` order, and it is passed along `pass` or `fail` only when every member is done on the head.
  A failed check in it does not stop the reviews, so `fail` means the check failed, a review left a finding open, or both.
  The merge runs only on a head checked, pushed, green, read by every review node, with any fix verified and no finding open, whatever the edges.
- A round is one fix and its verify.
  The round number is the ticket's `rounds_before` plus its fixes on yard.
  Starting round 4 or later sets `alert`; starting round 6 or later without `rounds.acknowledged` parks with `round_limit`.
  `yard ack` acknowledges before round 6 is reached; `yard unpark` of the `round_limit` park acknowledges it.
- A finding that two `verify.done` in a row hold in `open` parks the ticket with `finding_stuck` at `verify`, before the next fix.
  A finding a verify adds is counted from that verify; a settled finding is not counted.
  After an `unparked` that follows a `finding_stuck` park, the count starts again, so the same finding parks again only after two more verifies leave it open.
  `finding_stuck` wins over a `surveyor` park and over `round_limit` (#141).
  The first `verify.done` of a fix whose `unquoted` holds a finding still open is unverified: it counts toward no finding, and the fix is verified once more, with the fix's report and a note naming those findings in the brief.
  That retry counts as any verify does, whether or not it quotes.
  A finding in a `verify.done`'s `refused` is not counted by that verify, and does not make the fix unverified: it goes to a fix job (t-819).
- A finding in `verify.done.unsent` was raised by another review and not sent to this verify: it stays open but this verify does not count it toward `finding_stuck`.
  The field is absent when empty; older records without it retain their former counting rule (t-2244).
- An `unparked` with a `ruling` that releases a `finding_stuck` or `round_limit` park owes one fix round: the next fix runs, with the ruling in its brief's amendments, though a finding is stuck or the round limit holds, and only after it can either park the ticket again.
  A bare unpark owes none: a `round_limit` park whose round is not acknowledged, or a stuck finding the unpark does not reset, parks again at once (#274).
- An `unparked` with a `ruling` that releases a `ci_failed` park owes one fix round too: while the PR read at the CI wait or the merge step shows a failed check, the position is the fix step, not the rerun.
  That fix is sent no finding; its brief adds a `## CI failed` section with the last 200 lines of each failed job's log (`GitHub::failed_logs`: the failed jobs of the failed Actions runs on the pushed commit, each at its latest attempt) and the ruling in its amendments.
  Its verify runs as after any fix, from the base of a fix still unverified when there is one.
  CI passing before the fix ends the debt (#274).
- An `unparked` that releases a `job_failed` park at `check` from a check repair that changed nothing (the park's `logs` hold the failed check's log) owes no fix and starts no repair, ruling or not: it spends that round's repair and the local check runs again on the same head (see the failed-check rules above).
  The two unpark rules release different parks, so at most one applies to an unpark (#285, t-85).
- An `unparked` with a `ruling` that releases a `merge_conflict` park past the claim merges current main on top of the branch as it stands; a conflict starts the merge repair.
  When main is already in the branch (nothing to merge), it never parks `merge_conflict` again: if the park reported a failed check on that head, the check repair starts with the ruling in its brief; otherwise the local check runs on that head, even one it passed on, and a failure starts the check repair with the ruling in its brief.
  A pass goes on to the next step; GitHub's conflict read of that head is then waited on (`Wait::StaleConflict`), not parked on.
  A plain `unparked` with no ruling is unchanged (docs/design/parks.md section 3a).
- A `ticket.placed` at node `check` drops the failed check standing before it, its repair and the repair an earlier `unparked` ruling owed, so the check runs next, on the same commit too.
  A ruled `unparked` after it starts the repair as above, also when the placement came while the ticket was parked.
  Repair rounds and limits do not change (t-1463, D-1463-1; pipeline.md, "How the position is derived").
  A placement at any member of a group starts the walk at the group.
  One at a `review` node or a group makes that review (the group's reviews) and each code or behaviour review after it unread until it ends again in a job newer than `after_job`; one at `second_review` is refused where that review is not due on the head (D-1773-1).
  None is written while the merge call is under way or after the merge, and one written before the call stops it (t-1773; pipeline.md, "How the position is derived").
- A ticket is `open` or `closed`.
  Kinds are `task`, `bug` and `sweep`; every `bug` gets a diagnose step before its build (#2), and so does a ticket of any kind with `diagnose_first` (`yard ticket new --diagnose-first`; move.md section 2).
- Milestones and labels (console-api.md (Milestones)).
  Every ticket carries `milestone` (one or none) and `labels` (free text, any number); `yard ticket new` and `yard ticket edit` take `--label <text>`, repeatable, which adds it (a blank one is refused and nothing is written; `--label` alone on `edit` changes no text and needs no `--at`).
  There is no `goal`.
  Each repo's milestones are rows of `milestones` (`repo`, `name`, `rank`; migration `202612112000_milestones`), ranked 1 to the count with no gap and no tie.
  The migration ranked the names in use by first use, and gave each ticket whose title has a series word (the text before the first colon, when its last token holds a digit) the label `area:<word>`, title unchanged.
  A name a ticket holds for the first time is created ranked last (triggers on `tickets`).
  At the first open after the migration (`Store::open_configured`), a repo's `[repos."<owner>/<name>"] milestones` list, when set, ranks its names first in its order, then the rest by first use; after that the list is not read.
  `yard milestone rank <name> <n> --why <text> [--repo <owner>/<name>]` moves one to place `n` (past the end is the end) and shifts those between, for any role or admin; a lane, an unknown name, a blank `--why`, `n` below 1, and a name more than one repo has with no `--repo` are each refused and nothing is written.
  It appends `milestone.ranked`.
  `yard milestone list [--repo <owner>/<name>]` prints each repo's milestones in order with their open and done ticket counts.
- A ticket moved from another tracker carries `labels` (a set of strings yard gives no meaning; `yard ticket label <ticket> <label> [--remove]`), `milestone` (`yard ticket milestone <ticket> <name>` or `--clear`), `branch`, `rounds_before` and `imported_label`, the state label it came in with (written by an import only; `yard import github`, move.md section 3, whose rulings are decisions with their old id as `ref` and the comment's `url`).
  The same import fills the archive: closed issues and every comment of every issue it takes (never one with a `skip_labels` label or outside `only_label`), one row per text keyed by its URL, with an FTS5 index.
  `yard archive search <words> [--repo] [--skip n]` (each word a quoted phrase, all required; 50 hits a page, and a page with more behind it says so, in `more` and in the text) and `yard archive show <owner>/<name>#<n>` read it, for a role, the owner or admin.
  The archive is not a ticket: no ready list, brief or launch reads it.
  `yard ticket list --label <l> --milestone <m>` matches exactly; repeated `--label` and `--label` with `--milestone` are AND.
  A ticket with a `branch` gets its worktree from that remote branch: the local branch `yard/t-<n>` tracks it, pushes and fetches go to it, its PR is from it (`open_pr` returns the open one), and after merge it is the branch deleted.
  The build, diagnose and fix briefs gain move.md section 4's paragraph, naming the branch's open PR read live, or none.
- `yardd` syncs each configured repo with GitHub (move.md section 5).
  Every `[github] issue_poll_secs` (default 300) it reads the issues changed since its cursor (`issue_polls`).
  Each repo's sync runs on its own thread, so a long one holds no tick and no launch, and a repo still syncing is not started again.
  The poll lists changed issues in creation order so an update cannot move an already eligible issue across a page boundary, then processes them in `updated_at` order and saves the cursor as each is done, never past one that failed or the time before the listing began, so changes during the listing are revisited and a poll that stops goes on from there.
  A pause of launching, global or the repo's, stops a running poll at its next issue, and a poll and an import of the same repo take turns, so an import starts only once the poll has stopped (move.md section 5).
  A finished import leaves a record (`issue_imports`: when it began and its `only_label`) for the next poll, which starts at the saved cursor, or with none at the import's start if no issue had a ticket then and else at the first issue, and passes over, before any request of its own, an issue last updated before the import began unless its ticket is older than that (move.md section 3).
  With no such record, a changed `only_label` starts the poll from the first issue.
  An open issue with no ticket, inside `only_label` and with no `skip_labels` label, becomes a ticket with the import's kind, carried labels, milestone and `diagnose_first`, `outside` as its author says, filed by `yardd` and parked `imported` for the repo's triage role (`[repos.<name>.import] triage`, else `[console] triage`).
  A closed one is archived.
  New comments go to the archive; those by a login outside `team_logins` and not a `[bot]` go into one note topic per poll and ticket, from `yardd` to the triage role, headed `Outside comments on #<n>`, whose text no brief shows.
  A new comment by a `[repos.<repo>] sighting_logins` login ends the ticket's `sighting` hold and reopens a ticket closed `quiet` (`ticket.reopened`, then its issue, `issue.reopened`), and the poll ends each `issue` hold whose issue closed.
  After each poll, an open ticket whose `sighting` hold has lasted the repo's `quiet_close` gets `close.requested` with reason `quiet`: whole `days` since the hold was set, and, when `base_runs` is set, that many distinct base-branch commits with a workflow run finished `success` or `failure` since then, asked of GitHub once the days are met and at most once a day a ticket (`holds.runs_asked_at`, migration `202612061700_quiet_close`); a failed ask closes nothing that pass.
  While the ticket is parked `imported`, an edit to the issue's title or body is taken into the ticket; after, a difference from what yard last wrote (`issue_published`) is written over and the replaced text archived as a comment.
  Yard writes a ticket's title, body, carried labels and milestone to its issue whenever they change, and puts a carried label or milestone changed on GitHub back; other labels stay.
  `yard ticket new` without `--internal` or `--github-issue` marks the ticket to get an issue, filed on the next tick with the repo's `only_label`.
  The issue ends with a hidden filing word of the ticket; a poll or a retry links an issue to a ticket that wants one only when it carries the word and its author is yard's own App login (`GitHub::own_login`), since anyone can copy the word.
  A copy by another author is an ordinary outside issue.
  A closed ticket's issue reopened on GitHub is closed again.
- `yard export github <owner>/<name>` and `yard ticket return <ticket> --why <line>` (move.md sections 6 and 8) give tickets back to their issues, as a role or admin under every `enforce` value, through yardd only.
  For each open ticket with an issue, the export pushes its saved head (the last `wip.saved` commit) to its branch without force, unless the branch already holds it; writes one comment on the issue, found by its marker line `<!-- yard:export t-<n> -->` on the agents App's own comment, edited in place and left alone when the text is the same, holding its edges as `blocked on #N`, its holds, its park, each decision with its id (`D-<ticket>-<n>`, or `ref` for an imported ruling) at the start of a line, its notes and its plan; and sets one process label: `imported_label` when that label's state in `[repos.<r>.import] state` has the same coarse state (ready, blocked or parked; a held ticket is blocked; the taker is not compared), else `[repos.<r>.export] state.<ready|blocked|parked>`, removing the other process labels.
  It checks every ticket first and writes nothing while any ticket is running, any state has no `export` entry, a rendered decision misses `ruling_pattern` or the plan misses `plan_pattern`, naming the tickets.
  A ticket with no issue is listed to file by hand.
  A kept save is read from yardd's kept ref, not wip; before any ticket's handoff writes, every kept save is checked by identities.md's workflow compare rule.
  A change still to push refuses the whole export, naming every ticket, sha, branch and path and asking a holder of the `workflows` grant, else the owner, to read the diff and push that exact sha unforced, then rerun.
  A branch already holding the sha needs no wip fetch or push.
  No wider token or new commit-transfer route is added.
  `ticket return` does the same for one ticket, removes `only_label` when set, and closes it with close reason `returned` and a `ticket.returned` event (`by`, `why`, `label`), without closing the issue, the PR or the branch; it is refused on a running, closed or issueless ticket.
- A date, sighting or issue hold can be set on a parked ticket with a retained claim only when it has no unfinished job; setting it releases the park in the same transaction (move.md section 3).
- Manual sighting holds and capture warnings follow the eligibility rules in move.md section 3: clearing a sighting hold remains available when setting one is refused.

- The ready list is the open tickets with no live claim and no hold; an open blocker excludes a ticket unless it has a pushed head.
  They are ordered: `urgent` tickets first, by the time `urgent` was set, earliest first; then by effective milestone rank, no milestone last; then `normal` before `low`; then id (`docs/design/order.md`, section 3).
  A ticket's effective milestone is the earliest-ranked among its own and those of every open ticket it blocks, through any number of edges, computed when the list is read.
  No label orders anything.
  While a repo's main is red (its newest `main_states` row), a ticket of it marked `fixes_main` is `urgent` from the time it was marked (or earlier, when it already was) and sorts ahead of every other `urgent` ticket, marked tickets by the time each was marked; its blockers inherit `urgent` as from any urgent ticket.
  While main is green the mark adds nothing.
  Tickets carry `fixes_main`, `fixes_main_by`, `fixes_main_why` and `fixes_main_at` (migration `202612041200_fixes_main`); closing the ticket clears them.
  `Store::set_fixes_main` refuses a `by` naming a lane, setting with no `why`, a `why` over 200 bytes or of more than one line, and a closed ticket.
  A ticket's effective priority is the highest of its own and that of every open ticket it blocks, through any number of edges; its urgent time is the earliest of its own and every inherited one.
  Both are computed when the list is read and stored nowhere, so closing the urgent ticket or removing the edge lowers its blockers at the next read.
  Tickets carry `fixes_main`, `fixes_main_by`, `fixes_main_why` and `fixes_main_at` (migration `202612041100_fixes_main`); closing the ticket clears them.
  `Store::set_fixes_main` refuses a `by` naming a lane, setting with no `why`, a `why` over 200 bytes or of more than one line, and a closed ticket.
  Tickets carry `priority` (default `normal`; migration `202612032100_ticket_priority` made every earlier ticket `normal`), `priority_by` and `priority_why` (null for a level nobody set) and `priority_at`, when the current unbroken `urgent` stretch began: marking an urgent ticket `urgent` again keeps it and replaces only the reason, and clearing it ends the stretch.
  `Store::set_priority` refuses a `by` naming a lane, `urgent` with no `why`, a `why` over 200 bytes or of more than one line (checked as given, before any trimming), and a role's change to a level `owner` set, naming `owner`.
  The dispatcher starts the ready list in this order; a ticket it cannot place or admit does not keep the next from starting.
  In the lane order (`docs/design/worker.md`, section 6a) a `low` ticket goes after every other ticket of its repo, so it takes a lane only one left free after those that could start; a ticket that started in the tick no longer holds it back.
  A running ticket is never stopped or held for one that sorts before it.
  A hold is `date` (until 00:00 UTC of a day; at most one, a second replaces it; it ends by itself), `sighting` (at most one) or `issue <n>` (any number).
  `yard ticket hold <ticket> --until <YYYY-MM-DD> | --sighting | --issue <n>` sets one on a ticket that is not running; `--clear` alone removes every hold, and with a kind removes that one.
  `yard ticket show` prints each hold.
  An external hold (`--external <url>`, any number; move.md section 3; migration `202612271200_external_holds`) is a row of `external_holds`, not of `holds`: the issue's repo and number, its state (`open`, `closed`, `merged`), `checked_at` and the newest comment's time and URL, as read through `GitHub::external_issue` before the write.
  It keeps a ticket off the ready list as any start hold does.
  It may also be set on a parked ticket, or a ticket already held after leaving a park, while its claim remains live, provided no job is unfinished.
  `claim` fails while any live claim exists, the caller's own included; an expired claim is replaced by the next claim, not swept; a closed ticket cannot be claimed, nor can a ticket with an open blocker and no pushed head.
  A ticket with a pushed head may be claimed and continues its passes despite open blockers; its merge waits for those blockers to close.
  A pass already running continues to its end.
  A close request also runs past open blockers (#268).
  A live claim held by someone else is an error, not a park (#2).
  `yard ticket block` refuses an edge that would make a cycle (#12).
- `parked` is a record, not a state.
  The next pass derives the same step and tries it again.
- The PR is read only through `GitHub::read_pr`, which compares the head to the pushed commit.
  While the PR is open, a different head or an empty check list is `Wait`, never a state.
  An empty check list at the pushed head is `ci_missing` once the window has run out: the pass parks the ticket when the PR is open at the pushed head, not conflicting, with no checks, and `push.done` for that head, or the latest `unparked` if later, is more than `ci_start_minutes` (per `[repos.<name>]`, default 15) ago.
  The clock is the store's, read in the conductor's pass, not in `position`; the park reads "<cause>; no check started on <7-char sha> in <whole minutes> minutes" and nothing re-triggers CI.
  The cause is read from the files under `.github/workflows/` at the head (`Git::workflows`), once the window has run out: "every changed path is ignored by the workflows" when there is at least one and each has a `paths:` or `paths-ignore:` filter, else "no workflow run was created for <sha>".
  A conflicting PR is never `ci_missing`: it is read as ready and gets the merge repair, which parks `merge_conflict` when it fails.
  A no-checks wait whose `mergeable` is `Conflicting` merges main the same way, at the CI wait and at the merge step; `Unknown` is read again next pass.
  The wip saves do not push the branch; push only `refs/yard/wip/<branch>`, which `after_merge` deletes with the branch.
  A worktree made where the branch has no local copy (another host) fetches that ref by name and starts from it only when it descends from the pushed branch head: a saved head is checked out, and a snapshot's files are put in the worktree uncommitted on its parent.
  A check list that is not empty is never `ci_missing`.
  A merged or closed PR is read as that, whatever its head and checks.
  Each name in `required_checks` (per `[repos.<name>]`, default none) that an open, not conflicting read lists no check for counts as a pending check: GitHub creates a check only when its job is queued (#171).
  In a repo with `[repos.<name>.pull_requests] draft` set, a PR GitHub shows as a draft (`PrSnapshot.draft`, read with the PR) is read against that table's `draft_checks` in place of `required_checks`, here and by the CI wait's queue clock; a PR that is ready is read against `required_checks` however it became ready (marked by yard, by hand, or opened ready and adopted), whatever the record holds.
  Config load refuses `draft` with no `draft_checks`.
  A GraphQL answer of HTTP 200 whose `errors` name a rate limit (type `RATE_LIMITED`, or a message that says so) is a rate limit like a 403 or 429: the adapter waits what `retry-after` or `x-ratelimit-reset` gives (a minute when neither), retries within its bound, and then returns `RateLimited` with the status and message.
- In a repo with `pull_requests.draft` set, the merge step first marks a PR the record has not marked ready as ready, after reading a merge hold and before anything else (`GitHub::mark_ready`, GraphQL's `markPullRequestReadyForReview`, with yardd's agents App), appends `pr.ready` and ends the step: the next pass reads the PR against `required_checks`, so the merge waits on them.
  An error that may clear is recorded as `pr.ready_retry` and waited out once; a refusal (403, 404, 422) or a second such error parks `ready_failed` at the merge step, with GitHub's status and message in `seen`.
- The merge step judges the read's checks again, as the CI wait does: a pending check waits and a failed one goes to the rerun step.
  A rerun asked for on the commit CI passed on undoes `wait_ci.done`: the CI wait runs again, and the merge after it (#171).
- `[repos.<name>] merge_method` (default `squash`) is how the merge call merges the PR: `squash` or `merge`, with the title and message of descriptions.md section 4a either way (repos.md section 2).
  Any other value fails the load; `rebase` and `queue` say "not supported; see t-653".
  Yard's own repo's `merge_check` runs the migration-version check and quick source scans on the merged tree, not a compile recheck.
  PRs have run the full Linux suite since 14 December; the recheck caught compile clashes in two tickets ever, last on 16 December.
  A clash only visible when changes compile together is found by main's run and fixed forward (t-2900).

- `[repos.<name>] merge_check` (optional) is a command the merge step runs before the merge call (and before the review status is posted), on the pushed head merged with the base branch fetched at that step (t-398).
  It runs as the local check does: a check job, where the local check runs and under a build slot, with `check_env` and `check_timeout_secs`, and no base run.
  A check job that has ended gives back its build slot without waiting to be read, this one or any other: each tick, yardd asks the runner about every check job that holds a slot and whose ticket has no pass running, and frees the slot once the runner reports its end, after any rerun or base run of it (one that lost its lane token has not ended and keeps the slot).
  It does not wait for the ticket's merge turn, so a finished check of a ticket behind never keeps the first in the queue waiting.
  The job stays unfinished in the store: its result is read on the ticket's turn, or the check runs again when the base has moved (t-2753).
  Unset, the merge step is unchanged.
  Yard knows nothing of what it checks; yard's own repo runs `yard/scripts/repo-checks.sh`, including the migration-version check, which fails, naming both files, when two migrations share a version outside `SHARED_VERSIONS`.
  Before it, a quarantine entry the pushed head adds or changes that names a closed or nonexistent ticket or the ticket being merged parks `job_failed` with no repair, and main's entries naming a ticket are recorded for `yard status`, which lists those whose ticket is closed; an unreadable main or another store error fails the pass (`docs/design/repos.md` section 2, "Quarantine entries need an open ticket", t-1228, t-3397).
  Before that, a worktree head other than the pushed head is dropped when it is a merge of main onto it (a pass that died with the merge in place), unless an unread check still judges that exact merge against the current base, and otherwise recorded as `worktree.moved`.
  While a merge sent at the pushed head is unresolved, main is not merged: a pushed head that holds main's head as read before the check is checked as it is, and any other moves first (code-hosts.md section 1).
  Merging main makes a merge commit, or finds main in the branch, or conflicts, which goes to the merge repair below with no check run.
  A pass puts the worktree back at the pushed head and the merge goes on, of the pushed head.
  A failure is a failed check on the merge with main, with no park reason or repair kind of its own: a merge it made is recorded as `wait_ci.merged_main_before_rerun`, then `merge_check.failed`, then `check.failed` with the merge check's job and log and no test, in one transaction, so the lane's last build or fix job is sent back to repair it with the command's output as what failed, once for this merge.
  On the pushed head itself (main already in the branch) that repair is the round's, given when the head is a build or fix job's and its repair is not spent.
  Otherwise it parks `job_failed` at the merge step, its `seen` naming the failure with the last 20 lines of the output, after `merge_check.failed`.
  A merge check killed at `check_timeout_secs` is a failed check like any other and takes the same repair, with the tests still running kept on `check.failed`.
  One that did not run to a result for another reason (a lost or killed run, a command that never ran) parks `job_failed` with no repair, the worktree back at the pushed head.
  The merge call guards only the pushed head, so the base branch's head is read before the merge check and again right before the merge call (after the review status is posted); a base that moved between the two reads is a merge refusal: `merge.refused` and a wait, and the next pass checks the merge with the new base.
  One merge at a time per repo that sets `merge_check` (t-473): before the first base read the pass takes the repo's merge lock, a row in the store (`merge_locks`: repo, ticket, holder, lease end), so it holds across lanes, workers and hosts.
  The lock's lease is `merge_lock_lease_secs` (default 60).
  A keeper thread, with a connection of its own to the store, renews it at a third of the lease from the take until the release, whatever the pass is doing: the base reads, the merge of main, the check job, the status post and the merge call, with the pause and retries of any GitHub call in them.
  The pass releases the lock when the merge call returns or fails, or the step ends any other way; a pass that dies leaves the lock to its lease.
  A merge or host check at merge asks for a build slot without blocking the turn; a reserved check with no runner handle yields until it can start (t-2824).
  A running or finished-unread merge check retains that ticket's current turn while its lane claim is live: release leaves an expired lock marker, and after the live lease ends later callers wait for that check to be collected before taking a turn.
  An unread job is collected even when its earlier pass already wrote a passing receipt; a receipt never substitutes for committing that job's end.
  The recovering pass keeps the exact temporary merge commit when its pushed head and base still match, so adopting the job reads its result rather than discarding it for a newly timestamped merge.
  With no unfinished check the repo is free within one lease.
  A lock is the pass's own only when its ticket and holder both match (one host runs one pass per ticket, so the same holder's earlier pass is dead); the same ticket under another holder, whose claim lapsed while its first pass may be inside the merge call, waits like any other until the lease ends.
  A ticket that finds the lock held waits: `Wait::Held` with `HeldBy::MergeLock` naming the repo and the ticket that holds it, retried at a third of the lease, recorded as the wait reason `merge_lock`.
  Among tickets waiting for that repo, the longest-waiting eligible ticket takes the next free lock (t-2573, t-2722); a later caller waits naming the ticket ahead even when the lock is free.
  A new pass, an expired claim or a replacement claim does not reset that order.
  A missing or expired lane claim is skipped until the ticket reclaims a lane, even when the claim had lapsed before it joined; its dormant queue place does not hold healthy lanes behind a capped ticket or a disconnected worker.
  A caller with neither claims nor lane runs still takes turns.
  A ticket waiting on another merge yields the turn: the latest `merge.overlap_wait` or `merge.overlap_done` event being `merge.overlap_wait` excludes it from the front of the queue, recovery of an expired turn and taking a free turn until the overlap wait ends; a merge call already under way still keeps its lease.
  A ticket that is held, parked, closed or sent back to work loses its place and does not hold the others.
  The order is kept in process memory and starts afresh when yardd restarts; it does not change the wait rows or lease.
  It is a hold, never a refusal: no `merge.refused`, no count toward any park.
  Its next pass starts the merge step again, so it reads main and runs the merge check against it.
  Right before the merge call the pass renews the lock once more; when its lease ran out, or the keeper has failed to open its connection or write a renewal, it does not merge: it releases and takes its turn again, the same wait.
  The keeper does not retry a failure: it stops at once and marks the lock lost, with most of the lease still left.
  The keeper writes the end of each lease it renews to a watch the merge call holds, and the pass's own renewal right before the call writes it too.
  Before each request it sends, the first and each retry after a rate-limit pause, the merge call (`GitHub::merge_unless_lost`) checks the watch: the keeper has not marked the lock lost, and the lease has more than the adapter's 30 second request timeout left at that moment.
  A call that finds either not so is not sent, ends as `PortError::LockLost`, and is the same wait.
  That holds whatever delayed the call after the pass's renewal (a suspended process, a late keeper, a slow token request, a retry): a request that goes out has a lease that outlasts its timeout, so no other merge can land while a request of this pass is pending.
  A request already on the wire is not taken back and not given up: the call waits for its answer, holding the lock, and the answer is used (a merge that landed is recorded as one).
  A call that gets no answer (`PortError::Unknown`) is read back under the lock (`merge_readback.rs`): merged is recorded, closed parks `pr_closed`, no answer keeps the lock and is read again until 10 minutes are up, and open releases the lock and is a wait of 60 seconds.
  With or without a lock, that request may still land, so before any work that can add commits to the branch the pass moves the head with an empty commit (code-hosts.md section 1, "An answer that never comes"; t-1847).
  A repo with `merge_check` unset takes no lock.
  The window that remains is a merge made outside yard, or a request already sent when the keeper fails; main's migration tests are the backstop.
  After a repair the new head gets everything a new head gets: the local check, push, CI, the reviews the round rules call for, and the merge check again.
- Interrupted mechanical migration renumbers (t-2727): before its first edit, the Git adapter atomically writes `yard-renumber.json` in the worktree's own git directory, recording the starting head, every affected leaf path, original and planned blobs, and the renumbers.
  A retry checks this record before declining a dirty tree.
  At the starting head it validates all recorded paths in both index and worktree: each must be original, planned, or absent; any other edit stops recovery with an error naming the path, before changing anything.
  It restores only the recorded paths to the starting head and repeats the recorded plan.
  Unrelated staged and unstaged work stays untouched, including when a step fails and is rolled back; the commit includes only recorded paths.
  After success the record is removed.
  If HEAD moved and its recorded paths have the planned blobs, the commit already landed: remove the record and return that renumber.
  If HEAD moved otherwise, discard the stale record and take the normal path.
  A dirty tree without a record is still declined.
  A leftover Git `index.lock` is outside this recovery.
- A PR read carries whether GitHub reports the PR as conflicting with its base; while GitHub is still computing it, it counts as not conflicting.
  A conflicting open PR at the pushed head is read as it is, with no checks: GitHub runs none on it.
  At the CI wait, a conflicting read merges main into the worktree (never a rebase): a clean merge appends `wait_ci.merged_main`, and check, push and wait-CI run on the new head as after a fix, except that on a host in the repo's `ci_covers_check_on` the event carries `carried: true` and no local check runs: the pass on the pushed head stands for the merge (repos.md section 2 gives the conditions, t-2762); a conflict gets the merge repair below, every time.
  The merge step does the same with a conflicting read.
  Neither a clean merge nor a repair is counted: there is no cap.
  A clean merge of main changes no reviewed code: the reviews and verifies recorded before it still count, so after its CI wait the ticket goes straight back to the merge step.
  Before merging main, and after judging a repair in progress (its merge commit is the repair's result, not a new head), the conductor reads the worktree's head; main is merged only onto the head the record gives.
  When the worktree's head is ahead of the record (a pass that died after the merge commit, or a role or lane that resolved a conflict there), the conductor adopts it as the merge, with no merge of its own, only when it is a merge of main (`Git::is_main_merge`): two parents, the first the record's head and the second in main's history (fetched first) and not in the head's.
  Any other new head is appended as `worktree.moved`.
  An adopted merge's conflict resolution is reviewed by the rule below.
  The claim step also merges main into the worktree it creates or reuses; a conflict there parks with `merge_conflict` at `claim`, records no `claim.done`, and gets no repair: nothing of the ticket's is in that worktree yet.
  Before a fresh build job, the conductor fetches and merges main into its worktree, recording `build.main_refreshed` with `commit` when main changes the head or a conflict starts; that record is not a build result.
  A conflict takes the same repair and overlap path below.
  The refresh is skipped for an unfinished build or another attempt sharing its baseline, and an up-to-date branch gets no refresh record (pipeline.md, "Already on main").

- Every conflicting merge of main goes back to the lane (conductor-holes.md section 4).
  The conductor leaves the merge in progress in the worktree, appends `merge.repair_started` with the main commit and the conflicted files, and starts one fix job (the ticket's fix model) whose prompt is `briefs/merge.md`: the files, keep both sides' behaviour, run the repo's check, commit the merge, never push.
  The job is recorded with the main commit as its commit, so a pass that died while it ran waits on it, and one that died after it finished judges what it left; neither starts a second.
  The newest fix job on the main commit that started after the repair's `after_job` is the one waited on or judged, so an unpark after a failed repair starts a new job even against the same main; when it failed with a refusal whose `job.retried` is recorded, its retry is started instead of judging it.
  A worktree made again (`worktree.rerooted`) after the repair started holds no merge in progress, so before a new job starts there main is merged again: a conflict appends a new `merge.repair_started`, and a clean merge, or a branch that holds main already, appends `wait_ci.merged_main_before_rerun`, which ends the repair (t-1510).
  A clean worktree whose head is a merge commit with parents the head before and the main commit or a descendant of it (even if main was force-pushed), or whose first-parent history from the head reaches such a merge commit through single-parent commits and later merges whose second parent is an ancestor of or equal to the clone's current `refs/remotes/origin/<main>` (t-2567; a later merge of another branch is refused), and no `<<<<<<< ` or `>>>>>>> ` line in the conflicted files (nor more `=======` lines than the two parents have there together, less those in their merge base), is recorded as `merge.repaired` with the main it merged, and check, push and wait-CI run on it as on any new head.
  A repair with multiple merges resets the code and behaviour reviews; its first merge is measured alone, and main's changes in later merges are not counted as the job's text.
  A merge of an older main, or of no main, is refused.
  A model wrote that merge, so before `merge.repaired` is appended the conductor sets the PR's body to the ticket's body plus a note listing each repaired merge of the ticket: the main commit it merged, the conflicted files, the merge commit and any commits after it (`<merge>..<head>`), and whether one review of the resolution read it or the code and behaviour reviews ran again and why; `merge.repaired` goes in with its `merge.resolved`.
  A repair that fails parks with `merge_conflict`, and its `seen` reads `merging main <main> conflicts in <files>, and <way>`, the way one of: the repair job failed, the repair left uncommitted changes, the repair made no merge commit, the repair left conflict markers in <files>, or the repaired merge fails the local check.
  The first four put the worktree back at the head before; a failed local check on the repaired merge gets no check repair and no host ticket, whatever the base does with the failed tests.
  A `merge_conflict` park ends the repair in progress, and the next conflict after its unpark gets a repair of its own.
  Each repair is a job, so it counts toward the spend brake, and `no_progress` still parks three equal records in a row.
  At a ticket's third `merge.repaired`, and every third after, `yardd` posts a `report`, in the transaction that appends the event, to the role that takes `merge_conflict` parks: the number of repairs, `git diff --shortstat` of the branch against main, and the files that conflicted each time.
  It stops nothing.
- A conflict waits for an overlapping ticket ahead (conductor-holes.md section 4, "Overlap waits for the ticket ahead"; t-948).
  Before `merge.repair_started`, the conductor takes the conflicted files no `generated` glob matches.
  When an open ticket of the same repo that is ahead (it has passed every review node and this one has not; otherwise its PR number is lower, and a ticket with no PR is behind) has a PR and a pushed head, and `Git::pushed_paths` of that pushed head, read in this ticket's worktree, lists one of those files (a read that fails is an error, not an absence of overlap), the merge is dropped (`Git::abort_merge`), `merge.overlap_wait` is appended and the pass ends with `Wait::Overlap` at its step, cause `overlap`, detail `waits for t-A (files)`.
  No repair and no rerun start, and the lane is released.
  Of several tickets ahead, one that passed the reviews first, then the lowest PR number.
  A ticket whose chain of open overlap waits reaches this one is never ahead of it, and a parked ticket is never ahead.
  When the waiting ticket has passed every review node, a ticket ahead whose last `wait_ci.failed` is at least 60 minutes old with no subsequent push, check rerun or passed checks is also skipped.
  A later failure starts the clock again; local checks and unpushed commits do not clear it.
  Before each merge of main the open wait is checked, whether or not the merge then conflicts; while it is open a conflict waits again on the same ticket, until that ticket merges, closes (closed, or after its merge or close was recorded), parks, or becomes stale after the waiting ticket's reviews, or `[repos.<name>] overlap_wait_minutes` passed since the wait began: then `merge.overlap_done` records the first applicable reason in order `merged`, `closed`, `parked`, `failed`, `timeout`.
  However the wait ended the conflict is repaired at once, with no other ticket picked; a conflict after that repair started is judged afresh.
  The N-1 repair bound does not hold when a ticket ahead is stale.
- Merge needs a read it can trust: at Merge, a `Wait` read or no read is `Wait`.
  Review runs on a `Wait` read once CI passed on the head.
- `Git::conflicts_with_main` fetches the base and tests a pushed commit with an in-memory merge, without moving the branch or changing the worktree; a failed read is an error, not a clean merge.
  The CI wait uses it before a `ci_missing` park when GitHub still reports unknown mergeability (`docs/design/pipeline.md`).

- A repo that sets `migrations` (repos.md section 2) has yard own its migration versions (t-542).
  Whenever the conductor makes a merge of main, clean or repaired by the merge repair job, and before it records it, it asks `Git::renumber_migrations`: when a migration the branch adds (an entry at the head and not at the newest main merged along the first-parent path) takes a version main's newest has or sorts before it, every migration the branch adds is renamed, in name order, to the versions after the newest at the merge (a minute, a second or one more on, by the format), and each reference to an old name (the entry's name up to its first `.`, standing alone, not inside a longer name) in a tracked file is rewritten.
  The merge commit is amended with it, so the head is still a merge of the same two parents and `worktree.moved` does not see a hand commit.
  When a repair job committed after its merge (t-802), the job's commits are never rewritten: the renumber is one commit of yardd's on top of the head, its message ending in the trailer `Yard-Renumber: migrations`, recorded as `migration.renumbered` the same way, and the follow-up diff is measured before it.
  If yardd stops after that commit and before the record of it, the restart finds it as the head and `Git::undo_renumber` puts the worktree back on its parent, so the job's own head is judged and the renumber made again.
  A migration main has is never renamed.
  Each rename is recorded as `migration.renumbered` with the merge event; its `merge.resolved`, if any, is measured on the merge before the renumber, so the reviews the merge keeps still count.
  Versions compare as numbers, and `files` of a renumber starts with the renamed migration.
  A migration's own text is not rewritten.
  A renumber that cannot be done mechanically (a version a migration adds that is not in the format, a reference in a file that is not text, a mention of the old name in a migration, a reference by version alone of six digits or more, uncommitted changes, or a step that fails, which is rolled back) changes nothing, and the clash takes today's path: the merge check or the local check fails.
  At the merge step, a merge with main for the merge check that renumbers is recorded as `wait_ci.merged_main` and the pass ends: the renumbered head is checked, pushed and merged in its turn, in place of the pushed head.
  With `migrations` unset nothing is renumbered.
- File size never gates (t-1051; pipeline.md section 5, "File size never gates"): no merge of main is clamped and no check failure is answered by a raise of the file-size ceilings.
  `check.file_size_only` and `check.ceilings_raised` are read in old records and never written.
- A repo that sets `generated` (repos.md section 2; t-838) has yard write its generated files again in place of a repair merging them as text.
  Before `merge.repair_started`, every conflicted file a `generated` glob matches is resolved to main's copy (`Git::take_main`), and `merge.repair_started` still lists every conflicted file.
  When no other file conflicted, no fix job starts: the conductor commits the merge as it stands, then for each entry with a matched file, in the order of the config, runs `regenerate` as a check job on the ticket's host (step `merge_main`, the main commit as its commit) and, when it changed the worktree, commits `regenerate <glob> after merging main`, whose body lists each file it changed that differs from main's copy (`Git::differ_from` against the main commit merged; not the branch's copy from before the merge, drawn on an older base), or says none does (t-910, D-910-1); the head is then judged as a repaired merge, from the clean worktree on.
  When other files conflicted too, the fix job gets `briefs/merge.md` with `briefs/merge-generated.md` at its `{{generated}}`, naming per entry its glob, the files taken from main and the command, which it runs before it commits; the files it lists to resolve, and those checked for conflict markers, leave the generated ones out.
  A regenerate command that fails parks `merge_conflict` with the way "the regenerate command `<command>` failed" and puts the worktree back; an environment or denied end of it parks as that check would.
  Unset, nothing here happens.
- A merge of main keeps the reviews only when git's own merge gives its tree (conductor-holes.md section 1).
  Whenever the conductor records a merge commit of main as the head (`build.main_refreshed`, `wait_ci.merged_main`, `wait_ci.merged_main_before_rerun`, `merge.repaired`), it merges the commit's two parents again in memory (`Git::merge_tree`, `git merge-tree --write-tree`, no strategy option).
  When that conflicts, or its tree is not the merge commit's, it appends `merge.resolved` in the same transaction, naming the files that conflicted and every file where the merge commit's tree differs from the tree it gives, conflicted or not.
  A fast-forward and a clean merge git reproduces append nothing and behave as before.
  After the local check, push and CI wait on the merged head, and after the code and behaviour reviews if those are due, one review of the resolution runs before the merge step: kind `review` at the ticket's tier, on a family other than the authors', with `briefs/review-merge.md`.
  Its section names the ticket's title, the merge commit, and per named file the subjects of the base branch's commits since the merge base that touched it; its diff holds only the named files: the merge commit against git's own merge, and, for a file that conflicted, against each parent, so a file resolved as one parent's version shows the other side's change it dropped.
  When the repair job committed after its merge (t-802), the diff of those commits, merge commit to head, follows the resolution section.
  The section also lists, per conflicted file, each line one side added that the resolution lacks (dropped) and each line one side deleted that it holds (restored), found from the merge base, both parents and the merge commit: a change from main under the subject of the main commit that made it (`git blame`, or `git log -S` for a deleted line, over merge base to main), a change from the branch as the ticket's.
  It is recorded as `review.done` with `kind` `merge`; its findings take the usual fix and verify path.
  A worker refuses to start on a git older than 2.40.
- A repaired merge's resolution is new code, and the code and behaviour reviews run again on it in place of the `merge` review, past any one of these measures over `git show --remerge-diff --format=` of the merge commit (conductor-holes.md section 4): a file with no `remerge CONFLICT` header differs (`unconflicted`); its added lines, conflict-marker lines left out, number more than `[repos.<name>] merge_full_review_lines` (default 30, at least 1) (`added`); its removed lines number more than the same limit (`dropped`); a conflicted file is binary (`binary`); or a file matching a `merge_always_full` glob has any added or removed line (`always_full`).
  Lines in files matching a `merge_uncounted` glob are in neither count.
  Both glob lists are per repo and empty by default; a glob that does not parse fails config load.
  Keeping both sides of a conflict adds and removes nothing but markers, whatever the size of the hunks.
  With `[repos.<name>] merge_skip_repeat` (default false), a conflict repair is left to the `merge` review (`merge.resolved` with `full` null and `skipped` the measure) when the latest code and behaviour reviews were themselves a repeat after a conflict repair, neither with a blocking finding, and it adds at most 100 lines, has no binary conflict and changes no `merge_always_full` file; over 100 added lines is full there even when `merge_full_review_lines` is higher (conductor-holes.md section 4).
  The local check and CI still run on every head; a running ticket takes the rule at its next conflict repair, and turning the live setting off undoes it.
  A repair with multiple merges of main is always full.
- A check placement with no recorded head first records the worktree's current head as `worktree.moved`; a placement that starts at a node requiring a recorded commit is refused when none exists, naming a build node to use (t-1895; pipeline.md, "How the position is derived").
- A moved worktree is checked again.
  Before the check step and before the push step, the conductor reads the worktree's head (`Git::current_head`).
  When it differs from the head the record gives, it appends `worktree.moved` with that commit and ends the step; the next position is the local check on it, then the push.
  No review saw a commit by hand, so both reviews run again on it before the merge, unless a fix waits on its verify: that verify's diff, from the fix base to the head, holds the move.
  The check reads the head again when its job ends: when it moved, the check is not recorded, passed or failed, and the step ends the same way.
  A check job records the commit it was started on; a check left unfinished by an earlier pass is adopted only when that commit is the head now checked, and otherwise is stopped, ended as discarded, and a fresh check runs (#56).
  The first step after any unpark reads the head the same way.
  A new head that is a merge of the recorded head with main is recorded as `wait_ci.merged_main` and keeps the reviews, with `merge.resolved` when its tree is not the one `git merge-tree --write-tree` gives (below); any other new head is `worktree.moved`.
  That read comes before the PR read, so a failed or rate-limited PR read does not hold it back, and it is owed until a pass acts: a tier set, settle, answer, stop or close request recorded after the unpark does not cancel it.
- No progress parks.
  When the last three events of a ticket are equal in name and payload, the position is a park with `no_progress`, at the step the record gives, naming the event.
  Every event counts, whether the fold knows its name or not: an intervening `tier.set` breaks a run, and three equal events of a name the fold does not know make one.
  The `parked` and dispatcher bookkeeping `lane.over_cap` records neither join nor break the run, so the park this rule writes does not end the run it reports and repeated admission over a lane cap cannot park a ticket; `unparked` breaks it.
  The rule is in the fold, so it holds across passes and restarts (#56).
  A second rule parks the same way (t-762): when the last `limits.no_progress` results of the check (`check.done` or `check.failed`) ran on one head, with nothing between them but wip saves and job bookkeeping (`job.started`, `check.started`, `job.model_picked`, `job.ended`, `parked`, `lane.over_cap`), the passes ended without moving the head, and the position is a park with `no_progress`, `seen` naming the head.
  Any other event breaks the run, and so does `unparked`.
- A head the record never pushed is `head_moved` when git says it is not in the history of the pushed commit.
  The conductor asks `Git::is_ancestor` (which fetches the branch first) only for a head that is not a pushed commit and that GitHub shows while the PR is open.
  A head that is an ancestor, such as an earlier push or the base, is a `Wait`.
  The park names both commits.
  Yard never force-pushes or adopts the outside commit; a role decides.
  If GitHub later shows the pushed commit again, the next pass derives the position afresh and carries on.
- `yard adopt <ticket> --by <actor> --note <why> [--rewritten]` is how a role takes a head it pushed by hand, after repairing a lane in its worktree.
  It is allowed only when the ticket's last record is a `head_moved` park, the lane's worktree has no uncommitted change (`Git::changed`), the worktree's head (`Git::current_head`) is the PR's head on GitHub (`GitHub::fetch_pr`), and that head descends from the last pushed commit (`Git::is_ancestor`).
  A head pushed from another clone (a role never runs git in a lane's worktree) is not in the worktree (t-914, D-914-1): when the PR's head descends from the worktree's head, or `--rewritten` is given and the worktree's head is in the history of the last pushed commit (it holds nothing unpushed), the clean worktree is moved to the PR's head (fetched by `Git::is_ancestor`) before the adoption is recorded, while the ticket is still parked (D-914-3); otherwise the adoption is refused and the worktree is left as it was.
  The adoption reads the PR's head once and every later step uses that commit, never the branch name.
  The checks only read.
  The move comes after the first check and before `head.adopted` and `unparked` are appended: it reads the head and the worktree again, refuses when the head is not the one checked or the worktree is not clean, then moves with `Git::reset_keep` (`git reset --keep`), which git refuses, changing nothing, when a tracked file has an uncommitted change the move would overwrite; if the head cannot be read after the move, the worktree is put back where it was; if it reads as another commit than the PR's, someone committed since the move, and that head is kept and the refusal says so.
  A failed or interrupted move leaves the ticket parked with its old head, so `yard adopt` can be run again; if the append is then refused, the worktree is put back at its earlier head only while its head is still the one the move made: a commit made since is left in place, and the refusal says so.
  `Git::is_ancestor` uses the two commits without fetching the branch when the clone holds both, and otherwise fetches the branch and, when that does not bring the commit (or fails), the commit by its own name; a failed branch fetch is an error only when a commit is still missing, so a branch rewritten or deleted after GitHub was read does not lose the captured head (t-914, D-914-3).
  A commit or an edit in the instant between that last read and the reset is accepted: adopt runs on a parked ticket, where no lane writes the worktree, and the next pass catches it as on any head.
  The one exception is `--rewritten` (t-639): it permits a head that does not descend, a branch whose history was rewritten (rebased, squashed) after review.
  Such a head is recorded as new and unreviewed (`head.adopted` with `rewritten: true` and the old commit as `abandoned`); the fold clears the reviews as for any adopted head, so the check, the CI wait and both reviews run on it again.
  `--rewritten` permits a rewrite and claims none: a head that descends adopts as without it, with `rewritten: false`, and the command prints one line more saying the head descends, so no rewrite was needed.
  It then appends `head.adopted` and `unparked` in one transaction, which also refuses when anything was appended since the park was read, or when the worktree is no longer clean or its head no longer the one first read (both are read again inside the transaction).
  When a condition does not hold before the record is written, the command fails naming it and writes nothing.
  The head is then one no job made: a failed local check on it parks with no repair.
  A review job left unfinished by a pass that died is adopted only on the commit it started on: a review job records the commit it is started on, and one left on another commit is stopped and ended as discarded, so a review of the old head is never recorded on the adopted one.
  A verify job is bound to its commit the same way.
  Inside the transaction the worktree is read after GitHub and the ancestry fetch, so a change made while those wait refuses the adoption.
  Nothing serializes yard with a role's editor, so a change made after that last read and before the append is not refused: the next pass catches it as on any head, a commit as `worktree.moved` (checked and reviewed again before any push or merge), a commit pushed by hand as a `head_moved` park; an uncommitted change is never pushed, and CI runs on the pushed commit.
  Through `yardd`, the adoption uses the host's git and GitHub for the ticket's repo (`Lanes::adopt`).
