# Outside-action restart audit

Audit, 2026-12-27. A snapshot: it is not kept up to date.

Source commit: `21f588af9d8f98069baec83c7b55745f5952ee27`.
All source citations below are repo-relative and refer to that commit, not to a
future checkout. This is a read-only audit of the owner's installation. No build,
lint, test, build slot, live store, live settings or GitHub access was used.
Tests named here were read, not run, including the recovery suites added during
review. Their source bytes are unchanged from the pinned commit. This file
proposes no permission bypass.
The yard role files fixes after reading the merged audit; this audit files none.

## Ten findings, worst potential harm first

This section is also the ten-point PR summary. Ordering is by potential harm,
not confidence or frequency. **Shown** means the cited code path establishes the
claim; **suspected** means the consequence still needs the stated evidence.
A suspected failure is not a demonstrated incident in the owner's installation.
The four in-flight tickets listed later are deliberately outside this ten.

### 1. Closing a branch can delete work pushed after the last inspection

**Suspected — potential loss of the only remote reference to new work.**
`yard/src/ports/git/live/port.rs:1706` reads the branch and then uses
`push --delete`, without a lease on the inspected SHA. The split worker reaches
that deletion through `yard/src/ports/git/live/bundle.rs:619` and
`yard/src/worker/calls.rs:750`. Sequence: closure saves the inspected work;
another push advances the branch; deletion removes the new head; the close
record says the branch is gone. A dropped answer can make the same inspection
and deletion happen again. The missing lease is **shown**; loss depends on the
new commit having no other retained ref. Smallest fix: delete with an expected
old SHA and retain/park on movement, for the ticket branch and saved refs.
Proving test: interpose a remote advance between inspection and deletion;
the new ref must survive and closure must not report it deleted. Existing
adjacent test: `deleting_the_remote_branch_removes_it_and_one_already_gone_is_success`
(`yard/src/ports/git/live/tests/branches.rs:368`) proves repeated deletion, not
concurrent advancement. Settle with a local bare-remote race test, not live GitHub.

### 2. A published backup can lack the files its database references

**Suspected — the newest off-host copy may not yet be a usable restore.**
`yard/src/service/backup_push.rs:190` publishes the database through `put`
(`:237`) before `add_files` (`:270`), and records the result only afterward
(`:149`). Sequence: rename the daily database into place; stop yardd before
attachment copying finishes; attempt restore before the next successful push.
Publication order is **shown**; whether a particular copy is incomplete depends
on which referenced files the destination already has. Smallest fix: copy the
referenced files first and publish a completion manifest/database last, or keep
the previous complete generation explicitly available. Proving test: interrupt
a backup containing a new attachment immediately after database publication;
only a complete generation may be advertised as restorable. Existing boundary
test read: none. Settle with an isolated destination and restore validation.

### 3. A half-finished migration renumber can be mistaken for ordinary dirty work

**Shown — the adapter does not roll back a process death during its edits.**
`yard/src/ports/git/live/port.rs:510` refuses mechanical renumbering when dirty;
`:623` writes references and moves migration files before committing; rollback
runs only when `apply` returns an error. Sequence: rewrite one reference; kill
the executing process before the remaining moves/commit; retry sees dirty files
and returns `None`. The conductor treats `None` as no mechanical renumber
(`yard/src/conductor/drive/merging.rs:117`). The resulting wrong/stalled build is
**suspected**, not proof that a bad migration reaches main. Smallest fix: record
a renumber intent with original head and a recoverable plan before applying;
resume or restore only that plan, preserving unrelated edits. Proving test:
kill between rewrite and move, reopen, and require either the complete renumber
or the original tree. Existing adjacent tests:
`a_renumber_that_fails_part_way_is_rolled_back`
(`yard/src/ports/git/live/tests/renumber.rs:351`) proves returned-error rollback;
`yards_renumber_commit_is_undone_and_a_job_commit_is_not` (`:380`) proves
completed-commit recovery. Neither proves process-death rollback mid-edit.

### 4. An uncertain CI cancellation can erase the promise to restart that CI

**Shown — cancellation debt is cleared for an ordinary transport error.**
`yard/src/conductor/drive/fix_cancel.rs:140` records debt before cancelling.
`yard/src/ports/github/live/fix_runs.rs:127` gives a special unconfirmed error
only after a successful POST followed by failed readback. Sequence: GitHub
accepts cancel; the POST answer is lost; the ordinary error reaches
`fix_cancel.rs:143`; the error arm records `CI_REQUEUED` as “cancel refused”.
There is then no debt for `requeue_for_fix` (`:182`) to repay. Smallest fix:
clear debt only on a definitive refusal or confirmed replacement; preserve it
on an unknown POST outcome. Proving test: fake cancellation changes remote
state then loses its answer; debt survives restart and the victim gets CI back.
Existing adjacent tests: `a_cancel_answers_the_attempt_the_run_reports_after_it`
(`yard/src/ports/github/live/tests/reruns.rs:690`) and
`a_cancel_whose_attempt_cannot_be_read_back_is_unconfirmed` (`:706`) prove
readback behavior after a received POST response, not the lost-POST-response
debt-clearing window.

### 5. Repaying CI debt can start more than one new attempt

**Shown — replay is not guarded by the attempt already created.**
`yard/src/conductor/drive/fix_cancel.rs:242` reruns before appending
`CI_REQUEUED`. `yard/src/ports/github/live/fix_runs.rs:170` posts by run id,
not an expected attempt. Sequence: rerun succeeds; lose its answer or stop
before the event; the next pass sees the old debt and posts another rerun.
Whether GitHub accepts another attempt at that instant is **suspected**;
the missing reconciliation is shown. Smallest fix: preserve the owed attempt
and reconcile the live attempt before repeating a rerun. Proving test: accept
one rerun, drop the answer, restart after that attempt ends, and assert only
one replacement was requested. Existing adjacent tests:
`rerun_failed_jobs_sends_nothing_for_a_run_past_the_attempt_asked_of`
(`yard/src/ports/github/live/tests/reruns.rs:823`) and
`a_422_on_a_run_already_in_progress_counts_as_landed` (`:845`) prove selected-job
rerun reconciliation; they do not exercise fix-debt repayment replay.

### 6. Restart drops pending notifications and retries

**Shown — delivery state is not a durable outbox.**
`yard/src/push.rs:743` starts at the latest board post and existing pending
records, with an empty retry queue. Sequence: queue a failed send, or write a
post while the pusher is down; restart; the new cursor treats that work as
already seen and has no retry to send. `:1006` records device failure, not a
recoverable per-notice delivery obligation. The board item remains; its push
can be lost. Smallest fix: persist notice/device obligations and acknowledge
them independently of the newest board id. Proving test: replace the pusher
with one constructed from the same store while a retry is owed and while a
new unseen post exists; both must be delivered. Existing adjacent test:
`another_failure_is_retried_three_times_and_marks_the_device_failing`
(`yard/src/push/tests.rs:655`) covers one live pusher, not restart.

### 7. Losing delivery acknowledgements can repeat a notification

**Shown — sends precede durable acknowledgement; visible duplication is suspected.**
`yard/src/push.rs:1006` sends first, then records device success. Notification
fan-out completes before its in-memory progress advances (`:809`). Sequence:
a device accepts the notification; lose the response or fail the store write;
retry sends again without a per-notice/device receipt. A provider may coalesce
the messages, so two visible alerts are not established by the code alone.
Smallest fix: durable delivery identity plus a stable provider replacement/id
where supported; otherwise document at-least-once delivery explicitly.
Proving test: a fake accepts then loses the response, and a second case fails
the success record; replay must obey the chosen duplicate policy. Existing
boundary test read: none. Do not claim network exactly-once delivery.

### 8. An edit-helper worktree can exist without its recovery metadata

**Suspected — a helper may be stranded before it starts.**
`yard/src/activations/edit.rs:62` creates the helper row, calls `job_worktree`,
then writes `set_job_edit` before launch. `yard/src/ports/git/live/jobs.rs:23`
refuses an existing path instead of adopting it. Sequence: create the worktree;
stop before `set_job_edit`; recovery finds a helper without the metadata that
names its checkout; recreating the checkout is refused. The ordering and
refusal are **shown**; whether unfinished-helper sweeping repairs this exact
window needs a caller-level restart test. Smallest fix: record the deterministic
edit-worktree intent before creation and validate/adopt the existing checkout.
Proving test: restart after worktree creation but before metadata recording;
the same helper must resume or cleanly end without an orphan. Existing boundary
test read: none; do not delete the checkout merely because it is unrecorded.

### 9. First-time push-key creation can leave an unreadable permanent file

**Suspected — notifications may need operator repair after interrupted setup.**
`yard/src/push.rs:136` stages rotation, but `:146` creates the initial file
in place, then writes and syncs it; `:170` rejects malformed bytes. Sequence:
create the empty file; kill the writer before it finishes; next open sees an
existing invalid file rather than the missing-file creation path. This is a
file-publication issue, not a claim about the key's cryptographic strength.
Smallest fix: stage the initial file and atomically publish without overwriting
an existing valid key; quarantine an incomplete initial file with explicit
recovery. Proving test: kill just after create, reopen, and require recoverable
initialization without replacing a previously published valid key. Existing
boundary test read: none. Actual startup impact needs that fault-injection test.

### 10. A marker lookup cannot prevent two still-in-flight comment creations

**Suspected — duplicate resolution or status notes can appear.**
`yard/src/ports/github/live/reads.rs:693` checks for a marker, then POSTs.
`yard/src/ports/github/live/port.rs:397` similarly reads before creating an
upserted comment. Sequence: send POST; lose its answer while it remains in
flight; recovery lists comments before it becomes visible; send a second POST;
both finish. Sequential recovery after the first comment is visible is safe.
Smallest fix: retain uncertain comment intent and reconcile before creating
again; acknowledge that a client marker alone is not a server idempotency key.
Proving test: hold the first accepted creation invisible during readback,
restart, then expose it; check the defined one-note/convergence policy.
Existing visible-marker tests: `a_resolution_already_posted_on_a_later_page_is_not_posted_again`
(`yard/src/ports/github/live/tests/prs.rs:412`) and
`a_resolution_the_agents_app_already_posted_is_not_posted_again`
(`yard/src/ports/github/live/tests/replay.rs:569`). Neither hides an accepted
creation during recovery. Provider ordering/visibility and retry timing
must be established before calling this a demonstrated duplicate.

## How to read the inventory

Each row is one externally meaningful action, not each invocation or each
individual git argument. Separate semantic writes have separate rows even when
one port method batches them. Repeated invocations of the same fetch, filesystem
operation or HTTP route share a row. Database-only changes and pure reads are
not outside actions; a read that fetches/moves a git ref is included. Arbitrary
commands run by a job are an execution boundary, not a promise that the command's
own effects are idempotent. The inventory includes edit helpers, backup transfer,
slot-copy effects and tool/deploy publication as well as conductor actions.

**Records** gives the durable precondition/intention before the external call
and durable receipt afterward. “None” means no dedicated durable receipt, not
that the external object has no state. Local git state and runner files are
records too; neither is an atomic transaction with the store.

Each row's **cases** selects a profile below, in this exact order:
**D** yardd stops between the before/after records; **Y** answer lost but action
happened; **N** answer lost and action did not happen; **L** worker link drops
and returns. Profiles supply both grade and next action for **all four cases**.
An explicit row override replaces that case. “Safe” includes an inapplicable
worker link for an action performed directly by yardd. Safety is about this
boundary, not a guarantee of availability while a host stays offline.

| Profile | D | Y | N | L |
|---|---|---|---|---|
| R: desired-state write | **repeated harmlessly**: next pass reapplies desired state | **repeated harmlessly**: reapply same state | **safe**: retry applies missing state | **repeated harmlessly**: retry on recovered connection; direct yardd writes are **safe**, independent of link |
| O: inspect then adopt | **safe**: inspect object/key and adopt or create | **safe**: adopt visible result | **safe**: create after confirming absence | **safe**: reconnect, inspect same identity before continuing |
| U: unresolved external write | **stuck until a person acts**: no atomic receipt; reconcile uncertainty before further work | **stuck until a person acts**: accepted result needs reconciliation | **stuck until a person acts**: absence cannot be inferred from silence | **stuck until a person acts**: link return alone does not resolve external state |
| F: multi-step local mutation | **stuck until a person acts**: partial state may need repair | **stuck until a person acts**: inspect tree/files before repeating | **safe**: retry when unchanged | **stuck until a person acts**: reconnect does not roll back partial files |
| J: keyed job | **safe**: find recorded key and adopt supervisor/result | **safe**: find same key, no second launch | **safe**: launch same key if absent and not stopped | **safe**: registration/find recover it; lease may stop it, then lost-job policy applies |
| S: slot hold | **safe**: restore durable hold before admitting another build | **safe**: reuse key/hold; claim deadline reclaims an unclaimed grant | **safe**: retry acquisition; no grant exists | **safe**: recover guard listing before capacity is available; sweep dead holds |
| A: append-only status | **repeated harmlessly**: next pass posts another status for same SHA/context | **repeated harmlessly**: another status entry, same verdict | **safe**: retry publishes verdict | **safe**: direct yardd write; reconnect does not supply a receipt |
| C: converging cleanup | **repeated harmlessly**: repeat removal; absence succeeds | **repeated harmlessly**: inspect absence and finish receipt | **safe**: retry removal | **repeated harmlessly**: tombstone/identity still applies after reconnect |
| P: push delivery | **lost**: new pusher starts past current notices, no durable retry | **repeated with harm**: uncertain sends can be retried to the same device | **lost**: restart drops retry, though live pusher retries | **safe**: worker link is not the notification transport |
| B: backup sequence | **lost**: partial generation has no completion receipt; next due pass retries | **repeated harmlessly**: repeat same destination transfer before recording success | **safe**: retry when due | **safe**: worker link is not the backup transport |
| H: helper request | **safe**: durable deploy step/request id is polled/reissued | **safe**: helper answer for same id is adopted | **safe**: republish same request id | **safe**: worker registers helper's last answer, same order is resumed |

Grades on **suspected** rows are hypotheses, not established outcomes. For those
rows the settlement column is mandatory. U is a conservative unresolved grade:
it does not assert the current implementation always parks rather than retries.
Where current code actually continues despite uncertainty, the row says so.
For F, automatic repair by a wider caller is possible but not credited without
an end-to-end proof. The test column names existing tests and their scope,
including partial coverage: a named test does not establish all four cases.
“None” means no covering test was established for that row or the explicitly
named remaining gap, not that the repository has no tests. Existing tested
boundaries are not requests for new fixtures; only the stated gaps remain.

## GitHub writes

The request adapter checks its write gate before sending; it cannot recall an
HTTP request already sent. It sends before logging the call and generally
returns transport errors rather than blindly retrying them
(`yard/src/ports/github/live/request.rs:226`). A 401 refresh/retry and bounded
rate-limit retries are separate from semantic reconciliation. Refused writes
are **t-2412 / t-2413**, excluded from the ten; do not weaken their gates to
make a retry succeed.

| Action and pinned evidence | Records: before → after | Cases; evidence and settlement | Boundary test read |
|---|---|---|---|
| Mint/cache installation token, including scoped token (`yard/src/ports/github/live/request.rs:103`) | App credentials/config → memory token and call log; scoped issuance checks log failure | R; **shown** new mint is possible after cache loss; old issued token is not revoked by forgetting it. Expiry limits overlap; no token values audited | `a_scoped_token_names_its_one_repo_and_permissions_and_is_logged_with_the_actor` (`yard/src/ports/github/live/tests/tokens.rs:6`), scoped issuance; not cache-loss timing |
| Create PR (`yard/src/ports/github/live/port.rs:70`) | ticket branch/head → open-PR event in caller | O; **shown** finds branch's open PR and handles already-exists response; no branch reuse assumed, contracts rule 12 | `open_pr_that_github_says_already_exists_returns_the_existing_one` (`yard/src/ports/github/live/tests/replay.rs:157`) |
| Repair existing PR title/body when opening (`yard/src/ports/github/live/port.rs:8`) | desired opening text → updated remote fields, then returned PR | R; **shown** absolute PATCH, retry repairs partial opening | `open_pr_returns_the_branch_s_open_pr_and_sets_its_body` (`yard/src/ports/github/live/tests/prs.rs:7`) |
| Apply opening label (`yard/src/ports/github/live/port.rs:24`) | requested label → remote label, then successful open return | R; **shown** existing PR path labels again after interrupted opening | none |
| Mark draft PR ready (`yard/src/ports/github/live/port.rs:115`) | PR identity → remote ready state/return | O; **shown** reads draft before GraphQL mutation; already ready is adopted | `a_graphql_rate_limit_answered_with_200_is_waited_out_and_retried` (`yard/src/ports/github/live/tests/limits.rs:148`), rate-limit retry; none for accepted-lost response |
| Set PR body (`yard/src/ports/github/live/port.rs:163`) | desired body → remote body/return | R; **shown** absolute PATCH; overwriting a concurrent manual edit is separate policy, not exactly-once delivery | none |
| Set PR title (`yard/src/ports/github/live/port.rs:176`) | desired title → remote title/return | R; **shown** absolute PATCH | none |
| Post review status (`yard/src/ports/github/live/port.rs:300`) | judged SHA/review gate → remote status and caller progress | A; **shown** pinned SHA/context, duplicate entries not duplicate merges | `the_review_status_is_posted` (`yard/src/ports/github/live/tests/replay.rs:536`), payload, not lost reply |
| Squash merge (`yard/src/ports/github/live/port.rs:324`; `yard/src/conductor/drive/close.rs:319`) | judged head and merge underway → merge outcome event/readback | U; **shown** expected-SHA request and claim fencing do not settle an unanswered in-flight request. **t-1847** owns unresolved-merge barrier; present code can proceed after readback without the proposed barrier | `a_merge_whose_lock_is_lost_during_a_rate_limit_sleep_is_not_sent_again` (`yard/src/ports/github/live/tests/merges.rs:146`); `a_merge_request_pending_when_the_lock_is_lost_is_waited_for` (`yard/src/ports/github/live/tests/merges.rs:177`), not unanswered-request recovery |
| Post resolution once (`yard/src/ports/github/live/reads.rs:693`; `yard/src/conductor/drive/close.rs:107`) | marker/body → remote comment, then ResolutionNoted | O normally; Y/D **repeated with harm**, **suspected**, only if earlier POST remains invisible/in flight (finding 10). L **safe**, direct yardd HTTP. Settle with delayed visibility fake | `a_resolution_already_posted_on_a_later_page_is_not_posted_again` (`yard/src/ports/github/live/tests/prs.rs:412`); `a_resolution_the_agents_app_already_posted_is_not_posted_again` (`yard/src/ports/github/live/tests/replay.rs:569`), visible marker only |
| Create marked upsert comment (`yard/src/ports/github/live/port.rs:397`) | desired marker/text → remote comment/return | O with same **suspected** Y/D override as resolution; finding 10; list/create is not one transaction. Settle with delayed visibility fake | `an_export_comment_is_edited_in_place_or_left_alone` (`yard/src/ports/github/live/tests/issues.rs:158`), existing-comment branch; none for invisible first creation |
| Edit existing marked comment (`yard/src/ports/github/live/port.rs:411`) | matched comment id and desired text → PATCH/return | R; **shown** exact desired body, unchanged body short-circuits | `an_export_comment_is_edited_in_place_or_left_alone` (`yard/src/ports/github/live/tests/issues.rs:158`) |
| Add label (`yard/src/ports/github/live/port.rs:426`) | desired label → remote label/return | R; **shown** set-like add | `a_process_label_is_added_and_a_missing_one_removed_quietly` (`yard/src/ports/github/live/tests/issues.rs:190`) |
| Remove label (`yard/src/ports/github/live/port.rs:438`) | label name → absent label/return | C; **shown** missing label accepted | `a_process_label_is_added_and_a_missing_one_removed_quietly` (`yard/src/ports/github/live/tests/issues.rs:190`) |
| Close PR (`yard/src/ports/github/live/port.rs:460`; `yard/src/conductor/drive/close.rs:63`) | close intention and marked note → closed remote PR/readback | R; **shown** close readback detects merge race before destructive cleanup; note creation has finding 10 caveat | `close_pr_comments_with_its_marker_then_closes_the_pr` (`yard/src/ports/github/live/tests/prs.rs:472`) |
| Close linked issue (`yard/src/ports/github/live/port.rs:477`; `yard/src/conductor/drive/close.rs:115`) | linked issue/close path → remote closed, then IssueClosed | R; **shown** absolute state/reason | `close_issue_patches_the_state_and_its_reason` (`yard/src/ports/github/live/tests/prs.rs:511`) |
| Reopen issue (`yard/src/ports/github/live/port.rs:924`) | issue identity → remote open/return | R; **shown** absolute state PATCH | none |
| Request first automatic failed-CI rerun (`yard/src/ports/github/live/port.rs:508`) | observed run attempts → POST/next observed attempt | O; **shown** attempt-based recovery avoids re-asking after attempt advances; simultaneous acceptance needs provider test | none |
| Rerun selected failed jobs (`yard/src/ports/github/live/port.rs:620`) | run id/asked attempt → rerun response/readback | O; **shown** advanced attempt is adopted, 422 reconciled; in-flight visibility caveat **suspected**, settle by delaying attempt advancement in fake | `rerun_failed_jobs_sends_nothing_for_a_run_past_the_attempt_asked_of` (`yard/src/ports/github/live/tests/reruns.rs:823`); `a_422_on_a_run_already_in_progress_counts_as_landed` (`yard/src/ports/github/live/tests/reruns.rs:845`) |
| Cancel another ticket's CI for a fix (`yard/src/ports/github/live/fix_runs.rs:127`; `yard/src/conductor/drive/fix_cancel.rs:140`) | CI_CANCELLED_FOR_FIX debt → confirmed attempt or CI_REQUEUED | D **safe** debt replay; Y **lost** debt cleared on transport uncertainty; N **safe** refusal means nothing cancelled; L **safe** direct HTTP. **Shown**, finding 4 | `a_cancel_answers_the_attempt_the_run_reports_after_it` (`yard/src/ports/github/live/tests/reruns.rs:690`); `a_cancel_whose_attempt_cannot_be_read_back_is_unconfirmed` (`yard/src/ports/github/live/tests/reruns.rs:706`), none for lost POST answer clearing debt |
| Rerun CI to repay fix debt (`yard/src/conductor/drive/fix_cancel.rs:182`; `yard/src/ports/github/live/fix_runs.rs:170`) | owed debt/current PR head → POST, then CI_REQUEUED | D/Y **repeated with harm**, **suspected** extra accepted attempt; N **safe** retry; L **safe** direct HTTP. Ordering **shown**, finding 5; settle with accepted-lost-answer fake | none |
| Create filing issue (`yard/src/sync.rs:936`; `yard/src/ports/github/live/port.rs:762`) | durable filing marker → remote issue, then link_filed | O; **shown** scans own marked issues on recovery before creating. Still-in-flight invisibility **suspected**; test delayed POST/list before claiming exactly-once | `an_issue_yard_filed_and_did_not_record_is_linked_not_imported` (`yard/src/sync/tests.rs:606`); `a_retry_after_a_lost_filing_finds_the_issue_and_files_no_second` (`:620`), accepted write before receipt with visible recovery |
| Create milestone (`yard/src/ports/github/live/reads.rs:399`) | title requested by issue write → remote milestone number/return, no dedicated receipt | O; **suspected** list-then-create may race or need conflict recovery; settle with accepted-lost-answer milestone fake | `create_and_write_issue_find_the_milestone_and_send_each_change` (`yard/src/ports/github/live/tests/issues.rs:84`), normal lookup/create, not lost reply |
| Publish issue title/body/milestone (`yard/src/sync.rs:1008`; `yard/src/ports/github/live/port.rs:793`) | published snapshot and replacement preservation → remote fields, then set_published | R; **shown** snapshot is after write, fence/skip checked before publication | `create_and_write_issue_find_the_milestone_and_send_each_change` (`yard/src/ports/github/live/tests/issues.rs:84`) |
| Publish issue added labels (`yard/src/ports/github/live/port.rs:825`) | desired diff → remote labels, then final published snapshot | R; **shown** partial write retried as desired state | `create_and_write_issue_find_the_milestone_and_send_each_change` (`yard/src/ports/github/live/tests/issues.rs:84`) |
| Publish issue removed labels (`yard/src/ports/github/live/port.rs:836`) | desired removals → absent labels, then final published snapshot | C; **shown** 404 accepted | `create_and_write_issue_find_the_milestone_and_send_each_change` (`yard/src/ports/github/live/tests/issues.rs:84`), includes missing-label 404 |
| Post CI verdict (`yard/src/ports/github/live/artifact.rs:195`) | SHA/state/description → remote yard CI context | A; **shown** absolute verdict meaning, append-only status history. **t-2330** owns check/deploy continuity, not counted here | none |

## Git refs, checkouts and local mutations

The current split worker path is important: runner bundles validated objects;
the worker, holding credentials, pushes from its locked bare clone
(`yard/src/worker/calls.rs:640`; `yard/src/ports/git/live/bundle.rs:376`).
Do not assume every split push uses direct `LiveGit::push_commit`'s rebuild
path. A ticket lock serializes runner mutations; a clone lock serializes bare
pushes, but neither is a durable remote transaction. Git subprocess death and
power-loss/fsync guarantees were not experimentally tested.

| Action and pinned evidence | Records: before → after | Cases; evidence and settlement | Boundary test read |
|---|---|---|---|
| Fetch heads/prune tracking refs (`yard/src/ports/git/live/bundle.rs:376`, `:584`; `yard/src/ports/git/live/plumbing.rs:1128`) | remote/checkout intent → tracking refs/FETCH_HEAD; no store receipt for fetch alone | R; **shown** next operation fetches again; snapshot can advance, not a claim to freeze main | none |
| Fetch WIP/closed/specific branch for restore (`yard/src/ports/git/live/port.rs:156`; `yard/src/ports/git/live/plumbing.rs:1219`) | recorded location/saved identity → fetched ref and restored location event | O; **shown** restore validates ancestry and uses deterministic path; completed fetch is reusable | none |
| Create/reuse ticket worktree (`yard/src/ports/git/live/plumbing.rs:1128`) | ticket/repo/branch → git worktree and caller event | O; **shown** validates existing symbolic branch, prunes stale registration; partial git add recovery **suspected**, settle by process kill inside worktree add | `the_worktree_is_reused_and_keeps_its_commits` (`yard/src/ports/git/live/tests/worktree.rs:178`); `a_worktree_lost_in_a_crash_comes_back_with_its_branch` (`yard/src/ports/git/live/tests/worktree.rs:203`); `a_git_call_held_on_the_ticket_lock_across_a_reconnect_does_nothing` (`yard/src/worker/tests/git_calls.rs:256`) |
| Create imported-branch checkout (`yard/src/ports/git/live/port.rs:60`) | named upstream branch → tracking checkout/return | O; **suspected** end-to-end partial creation recovery; settle with kill between fetch and worktree registration | none |
| Make/update scratch host-check checkout (`yard/src/ports/git/live/port.rs:109`) | requested commit → detached clean checkout/return | R; **shown** reset/clean is deliberate for scratch, not author edits | none |
| Relocate checkout through restore staging (`yard/src/ports/git/live/port.rs:156`; `yard/src/ports/git/live/plumbing.rs:1266`) | durable prior location and pending-save note → staging moved and rerooted location | O; **shown** recovery from staging-before-move and worktree-add failure preserves the save (named tests); arbitrary filesystem failure outside those windows remains **suspected**, settle with targeted fault injection | `a_reroot_that_stopped_before_it_was_in_place_is_made_again_with_its_save` (`yard/src/ports/git/live/tests/kept.rs:180`); `a_reroot_that_stopped_inside_worktree_add_never_leaves_its_path_usable_without_its_save` (`yard/src/ports/git/live/tests/kept.rs:210`) |
| Lay saved dirty work over checkout (`yard/src/ports/git/live/port.rs:325`) | pending save note/tree → files/index, note removed | O; **shown** detects already-laid snapshot and finishes a stop after index reset with the save note still present; interrupted individual file writes remain **suspected**, settle with a kill during file publication | `a_restore_stopped_after_the_index_reset_is_finished_by_the_next_one` (`yard/src/ports/git/live/tests/kept.rs:306`), reset/note window, not every individual file write |
| Stage and commit job edits (`yard/src/ports/git/live/port.rs:399`) | job result/worktree → git commit, then conductor event | O; **suspected** caller must distinguish already-committed from nothing-to-commit; settle with end-to-end kill after commit before event | `the_current_head_is_a_commit_made_before_this_call` (`yard/src/ports/git/live/tests/worktree.rs:189`), adapter adoption; none for conductor event window |
| Commit diagnosis test patch (`yard/src/ports/git/live/port.rs:412`; `yard/src/conductor/drive/run_job.rs:137`) | diagnosis patch/baseline → patch commit and saved WIP before job | O; **suspected** interruption proof needs patch caller/recovery test; contracts rule 11 requires no duplicate patch | none |
| Snapshot/push WIP (`yard/src/ports/git/live/port.rs:425`; `yard/src/worker/calls.rs:750`) | job/worktree and snapshot head → forced WIP ref, then saved event | R; **shown** same snapshot can be pushed again; concurrent newer save overwrite is **suspected**, settle under reconnect + ticket fencing fault | none |
| Direct ticket/imported branch push (`yard/src/ports/git/live/plumbing.rs:638`) | local head/tracking SHA → remote ref and returned rebuilt head; conductor records afterward | O; **suspected** accepted-lost-reply plus rebuilt-head reconciliation must be tested through conductor; lease protects imported overwrite, not receipt atomicity | none |
| Split normal branch push (`yard/src/ports/git/live/bundle.rs:376`) | verified ticket bundle/head → FF remote branch, returned commit, then conductor event | R; **shown** no forced normal-branch overwrite; interrupted remote answer needs observed head reconciliation, **suspected**, settle by dropped push response | `a_push_that_waited_for_the_repository_lock_goes_nowhere_after_its_connection_dropped` (`yard/src/worker/tests/git_calls.rs:611`), stale queued call fencing; none for accepted-lost response |
| Split imported branch push (`yard/src/ports/git/live/bundle.rs:481`; `yard/src/worker/calls.rs:640`) | approved imported target and fetched SHA → leased remote ref/return | O; **shown** target checked and lease protects against intervening head; unanswered acceptance recovery **suspected**, local remote test needed | none |
| Move local branch after recording rebuilt push (`yard/src/ports/git/live/plumbing.rs:789`; `yard/src/conductor/drive/pr.rs:805`) | pushed/rebuilt head recorded → CAS update local branch | O; **suspected** caller must skip completed CAS on replay; settle by kill after update-ref before next event | none |
| Fetch/merge main (`yard/src/ports/git/live/port.rs:453`; `yard/src/ports/git/live/plumbing.rs:802`) | prior branch head → merge commit or MERGE_HEAD/conflicts, then saved/event | O; **shown** recovery after main merged and between reset/clean preserves saved work in the named tests; other git-subprocess kill points remain **suspected**, not a request to repeat these fixtures | `a_stop_after_main_merged_still_ends_in_the_conflict` (`yard/src/ports/git/live/tests/merge.rs:82`); `a_stop_between_reset_and_clean_finishes_the_merge_over_the_work` (`yard/src/ports/git/live/tests/merge.rs:95`) |
| Take generated paths from main during repair (`yard/src/ports/git/live/port.rs:470`) | merge conflict + configured paths → checkout/rm staged paths | R; **shown** desired paths repeat; interrupted mixed path set **suspected**, settle by kill midway | none |
| Renumber migrations/rewrite references (`yard/src/ports/git/live/port.rs:510`) | clean head/merge, no durable plan → edits/moves/commit, then renumber events | F; **shown** no crash rollback, finding 3; N **safe**, retry clean plan; actual downstream outcome needs kill/reopen test | `a_renumber_that_fails_part_way_is_rolled_back` (`yard/src/ports/git/live/tests/renumber.rs:351`), returned error only; none for process death |
| Undo completed renumber (`yard/src/ports/git/live/port.rs:662`; `yard/src/conductor/drive/repair.rs:421`) | recognizable renumber commit → reset to parent before repair | O; **shown** recognizes completed special commit; does not establish recovery for finding 3's uncommitted partial edits | `yards_renumber_commit_is_undone_and_a_job_commit_is_not` (`yard/src/ports/git/live/tests/renumber.rs:380`) |
| Abort in-progress merge (`yard/src/ports/git/live/port.rs:653`) | MERGE_HEAD → abort result/return | C; **shown** absent MERGE_HEAD short-circuits | none |
| Reset checkout hard / reset keep (`yard/src/ports/git/live/port.rs:682`) | explicit target head → ref/index/files reset/return | R; **suspected** interruption and dirty-file preservation differ between modes; settle with mode-specific restart fixtures, never treat hard reset as permission to discard owner edits | none |
| Delete ticket branch and WIP ref (`yard/src/ports/git/live/port.rs:1706`; `yard/src/conductor/drive/close.rs:145`) | closed-work save/unused-WIP event → remote deletion, then BranchDeleted | C normally; Y/D **repeated with harm**, **suspected**, if a ref advanced before an unleased deletion, finding 1. N **safe** retry; L same race after reconnect | `deleting_the_remote_branch_removes_it_and_one_already_gone_is_success` (`yard/src/ports/git/live/tests/branches.rs:368`), repeat deletion; none for concurrent advance |
| Snapshot/push closed work (`yard/src/ports/git/live/port.rs:1759`; `yard/src/conductor/drive/close.rs:215`) | close intent + workflow check → closed ref then CloseSaved | R; **shown** failed save parks rather than deletes work; newer concurrent save caveat as WIP | none |
| Delete closed saved ref (`yard/src/ports/git/live/port.rs:1799`) | explicit saved-ref cleanup → absent ref/return | C with finding 1 lease caveat (**suspected** D/Y/L harm if ref advances); settle by same remote race test | none |
| Push saved/approved parked work (`yard/src/ports/git/live/port.rs:1815`) | saved commit/approval → remote branch then caller progress | O; **suspected** end-to-end replay of all outcomes; settle with accepted-lost-answer approval fixture | none |
| Create temporary bundle refs/file (`yard/src/ports/git/live/bundle.rs:310`) | named commit under clone lock → bundle bytes, temp ref/file removed | R; **shown** deterministic temporary artifacts recreated; orphan cleanup completeness **suspected**, kill during bundle creation | none |
| Receive bundle and keep parked ref (`yard/src/ports/git/live/bundle.rs:522`) | approved ticket/commit bundle → verified parked ref | R; **shown** identity checked before update; repeated same object harmless | none |
| Drop parked ref (`yard/src/ports/git/live/bundle.rs:601`) | optional expected SHA → local ref absent | C; **shown** expected SHA can refuse stale removal | none |
| Initialize worker bare clone (`yard/src/ports/git/live/bundle.rs:647`) | configured repo path/origin → bare git metadata | O; **suspected** partial init recovery; settle by kill between init and origin config | none |
| Remove ticket worktree (`yard/src/worker/runner/git.rs:22`; `yard/src/ports/git/live/port.rs:1651`) | runner REMOVED tombstone; close/save records → filesystem removal/prune then WorktreeRemoved | C; **shown** tombstone before mutation, repeats removal and checks fallback path containment; caller saves before removal | `removing_a_worktree_deletes_it_and_its_build_output_and_keeps_the_branch` (`yard/src/ports/git/live/tests/branches.rs:347`); `a_failed_removal_of_a_forgotten_worktree_ends_the_registration_and_the_next_one_tries_again` (`yard/src/worker/tests/leases.rs:634`); `a_forgotten_worker_that_connects_again_runs_nothing_and_loses_the_worktree` (`yard/src/worker/tests/restarts.rs:538`) |
| Remove scratch checkout (`yard/src/ports/git/live/port.rs:1686`) | finished host check/close → scratch absent/return | C; **shown** disposable checkout; partial removal converges | `a_registration_removes_the_check_worktree_of_a_closed_ticket_checked_on_the_host` (`yard/src/worker/tests/leases.rs:671`) |
| Clear build paths/cache (`yard/src/ports/git/live/port.rs:1693`) | explicit configured paths → cleared paths/return | C; **suspected** crash guarantees of delegated clearer; settle by path-scoped interrupted cleanup test | none |
| Create edit-helper worktree (`yard/src/ports/git/live/jobs.rs:23`; `yard/src/activations/edit.rs:62`) | helper row → checkout, then edit metadata | F; **suspected** unadopted checkout, finding 8; N **safe** create if still absent | none |
| Commit/bundle edit-helper result (`yard/src/ports/git/live/jobs.rs:90`, `:149`) | helper result/worktree → staged commit and bundle bytes | O; **shown** commits only if staged changes; interrupted bundle recreated; wider caller replay **suspected**, settle by finish restart fixture | none |
| Push edit-helper branch (`yard/src/ports/git/live/jobs.rs:193`; `yard/src/activations/edit.rs:109`) | helper id/recorded base → empty-lease new branch or same-head adoption, then finish_edit | O; **shown** identical remote head adopted, unrelated existing branch refused | `an_edit_job_pushed_before_a_restart_is_pushed_again_without_error` (`yard/src/ports/git/live/tests/jobs.rs:139`) |
| Remove edit-helper checkout (`yard/src/activations/edit.rs:171`; `yard/src/ports/git/live/jobs.rs:264`) | durable finish_edit result with unremoved flag → removal then set_edit_removal | C; **shown** result precedes deletion and failed removal is retryable | none |
| Run edit gate command (`yard/src/activations/edit.rs:198`) | helper/edit gate config → command output/exit then recorded result | D/Y **repeated with harm**, **suspected** if gate has side effects; N **safe** execute; L **safe** local or remote command recovery needs gate restart fixture. Gate commands must not be assumed pure | none |
| Discard review/verify stray edits (`yard/src/ports/git/live/strays.rs:74`; `yard/src/conductor/drive/strays.rs:53`) | job/judged head and `worktree.reset` appended **before** discard → tracked tree reset hard and nonignored untracked paths cleaned with `-ff -d`; no completion receipt | D **stuck until a person acts**, **suspected**: event can precede incomplete cleanup; next step may park dirty, and automatic caller replay of this window needs a restart fixture. Y **safe** if reset/clean completed: next step sees judged clean tree. N **stuck until a person acts**, **suspected**: intent alone does not prove cleanup; caller may park dirty. L **stuck until a person acts**, **suspected** if interrupted mid-reset/clean; returning link supplies no rollback. A repeated discard converges, but automatic replay is not established. Only review/verify strays are authorized for discard | `strays_are_named_and_discarded_and_ignored_files_stay` (`yard/src/ports/git/live/strays.rs:111`), reset/clean and ignored-file preservation; none for caller restart after intent |

## Worker jobs, slots and host publication

Job identity is not an RPC id. `yard/src/conductor/drive/run_job.rs:211` reserves
the job before launch; `:306` finds a missing handle by the saved key; `:358`
records the handle. `yard/src/worker/runner.rs:735` checks connection, lease,
start deadline and tombstones while holding the ticket lock. A runner link
closing fails pending calls (`yard/src/worker/link.rs:80`, `:119`), not an
undo of calls that already began. `yard/src/service/workers.rs:497` records
worker loss. Reconnection is recovery of keys, jobs and holds, not arbitrary
replay of every old RPC. Review-held launches do not get credit for bypassing
their receipt/token handshake.

| Action and pinned evidence | Records: before → after | Cases; evidence and settlement | Boundary test read |
|---|---|---|---|
| Launch fresh model/check/helper job (`yard/src/ports/job_runner/live/launch.rs:306`; `yard/src/worker/runner.rs:735`) | job row/key/placement, runner order file → supervisor, handle, eventual result | J; **shown** find-before-spawn and immutable order; named tests recover a running build after worker or yardd restart exactly once. They do not establish arbitrary supervisor spawn/write kill points | `a_worker_killed_mid_build_and_restarted_leaves_the_build_recorded_once` (`yard/src/worker/tests/restarts.rs:107`); `a_yardd_restarted_mid_build_leaves_the_build_recorded_once` (`yard/src/worker/tests/restarts.rs:154`); `a_worker_restarted_mid_job_finds_the_running_job_through_the_runner` (`yard/src/worker/tests/confined.rs:77`) |
| Resume job/session (`yard/src/ports/job_runner/live/launch.rs:306`) | same keyed order and resume inputs → launched/reused supervisor and handle | J; **shown** existing key found first, missing-dir resume validated; harness session's own remote effects are not made idempotent by this | `a_fix_running_when_yardd_dies_outlives_the_restart` (`yard/tests/restarts/passes.rs:122`), fix-pass recovery; none for every harness resume effect |
| Hold launch pending review receipt (`yard/src/worker/runner.rs:871`) | held order file → recorded hold/answer | R; **shown** repeat same hold is recoverable, not permission to launch | none |
| Unhold/release reviewed launch (`yard/src/worker/runner.rs:735`, `:871`) | held order + verified receipt/nonce/token → launched key/held file cleared | J; **suspected** full lost-answer handshake; settle by dropping second-stage reply in review-worker fixture | none |
| Stop keyed job and descendants (`yard/src/ports/job_runner/live/launch.rs:447`, `:483`) | STOPPED tombstone → process stop/end record and child stops | C; **shown** stop-before-start prevents late launch; interrupted signal/group cleanup **suspected**, settle by kill during stop then retry | `a_cancel_before_launch_tombstones_the_key_and_one_after_stops_the_job` (`yard/src/worker/tests/connect.rs:708`); `a_pending_launch_named_in_registered_stop_leaves_a_tombstone_and_never_starts` (`yard/src/worker/tests/leases.rs:532`); `a_check_s_base_run_named_in_registered_stop_is_stopped_with_its_check` (`yard/src/worker/tests/leases.rs:900`); `a_stop_that_fails_ends_the_connection_before_any_call_is_served` (`yard/src/worker/tests/leases.rs:954`) |
| Timeout a job (`yard/src/ports/job_runner/live/launch.rs:577`) | TIMED_OUT marker → end/cleanup | C; **shown** marker before ending means repeat timeout recognizes intended outcome | none |
| Retry/archive split check job (`yard/src/ports/job_runner/live/launch.rs:600`) | fixed base/child keys and order → child supervisor/result | J; **shown** child keys reused; partial archive directory behavior **suspected**, settle with split-check restart fixture | `a_restarted_runner_finishes_a_split_checks_leftover_test_wait` (`yard/src/worker/tests/test_hand_off.rs:157`), leftover child wait; none for every archive rename window |
| Renew running-job lease (`yard/src/conductor/drive/run_job.rs:358`; `yard/src/worker/runner.rs:735`) | claim/job key → runner lease; store claim renewed separately | R; **shown** heartbeat ACK renews from send time; silent yardd triggers reconnect, expired lease stops the job, and a queued expired launch never starts (named tests). Next action is stop/lost recovery, not parallel launch | `heartbeats_carry_seq_and_each_ack_renews_the_lease_from_when_its_heartbeat_went` (`yard/src/worker/tests/leases.rs:382`); `a_worker_drops_a_yardd_silent_past_its_limit_and_reconnects` (`yard/src/worker/tests/leases.rs:426`); `a_worker_cut_off_past_its_lease_has_stopped_its_job` (`yard/src/worker/tests/leases.rs:444`); `a_launch_held_on_the_ticket_lock_across_a_partition_past_the_lease_never_starts` (`yard/src/worker/tests/leases.rs:492`) |
| Transfer job result after link recovery (`yard/src/worker/runner.rs:735`; `yard/src/conductor/drive/run_job.rs:306`) | supervisor/order/result files → recovered handle/result, then step event | J; **shown** done/stopped results while yardd is down are recovered once; failed check wait also ends after reconnect. Lost files do not justify replaying the same supervisor; conductor lost-job policy is separate | `a_job_that_ends_done_while_yardd_is_down_is_found_ended_once` (`yard/tests/restarts/worker_cases.rs:123`); `a_job_stopped_while_yardd_is_down_ends_stopped_once_on_registration` (`yard/tests/restarts/worker_cases.rs:147`); `a_check_that_fails_its_wait_while_yardd_is_away_still_ends_after_reconnect` (`yard/src/worker/tests/lost_jobs.rs:660`) |
| Take build slot (`yard/src/service/slot.rs:105`; `yard/src/service/gate/slots.rs:417`) | validated live job/key → durable SlotHold before useful grant, then guard claim | S; **shown** durable holds restored before admission; restart test below exercises cap, not all remote races | `a_live_hold_at_the_cap_is_never_given_to_a_second_build_after_a_restart` (`yard/tests/restarts.rs:98`) |
| Claim granted slot with guard PID (`yard/src/service/slot.rs:367`) | reserved key with claim deadline → guard identity/start in hold ledger | S; **shown** absent/freed key cannot be claimed; unanswered claim inspected/reaped rather than another build admitted blindly | `a_guard_keeps_its_recorded_hosts_slot_across_both_restarts_before_the_command` (`yard/tests/slot_restart_window.rs:9`) |
| Release slot (`yard/src/service/slot.rs:395`; `yard/src/service/gate/slots.rs:448`) | held key → freed ledger/pool; measurement afterward | C; **shown** duplicate free converges; measurement loss not extra capacity | `a_build_that_ends_while_yardd_is_down_frees_its_slot_after_the_restart` (`yard/tests/restarts.rs:387`) |
| Expire/reap dead guard hold (`yard/src/service/gate/slots.rs:480`) | persisted deadline/PID and observed guard state → expired/dropped hold, capacity returned | S; **shown** unknown guard listings retain holds, later registration/heartbeat frees proved-dead holds, and restart asks the worker about a newly claimed hold (named tests); no speculative worker-race fixture is needed for those windows | `a_later_register_frees_a_hold_kept_while_the_guards_were_unknown` (`yard/src/service/workers/tests/dead_holds.rs:12`); `a_heartbeat_frees_an_unended_hold_whose_guard_was_seen_then_gone` (`yard/src/service/workers/tests/dead_holds.rs:268`); `a_hold_claimed_just_before_a_restart_is_freed_by_asking_the_worker` (`yard/src/service/workers/tests/dead_holds.rs:378`) |
| Lock physical slot (`yard/src/ports/job_runner/slots.rs:196`) | slot directory/number → OS flock, released on process exit | O; **shown** descriptor lock serializes access; daemon restart alone does not release live guard's lock | `a_guard_keeps_its_recorded_hosts_slot_across_both_restarts_before_the_command` (`yard/tests/slot_restart_window.rs:9`), claim then wait on physical lock |
| Mark command process group in slot (`yard/src/ports/job_runner/slots.rs:299`) | guard/command identity → group marker file | F; **suspected** interrupted marker write can impair orphan identification; settle by kill during mark and reacquire same slot | none |
| Stop copying guard on slot expiry (`yard/src/ports/job_runner/slots.rs:229`) | marker/PID/start identity + still-owned check → signal and observed exit | C; **shown** PID identity and ownership checked before signal; stop/reuse scheduling **suspected**, settle with expiry fixture | none |
| Prepare source copy in build slot (`yard/src/cli/slot_run/copy.rs:64`) | worktree/source slot → pointer/files and in-memory before stamps | R; **suspected** crash halfway is repaired by next prepare; settle with killed preparation fixture | none |
| Copy command edits back (`yard/src/cli/slot_run/copy.rs:125`) | before stamps in guard memory → removals/copies into worktree, then exit result | F; **shown** multi-file mutation is not transactional; suspected mixed-tree recovery requires guard-kill test; not proof of a bad merge | none |
| Install immutable tools version (`yard/src/worker/tools.rs:193`) | repo/commit/forbid metadata → staging renamed to version directory | O; **shown** existing installed version not rewritten and staging used; no power-loss durability claim | `a_version_is_never_rewritten` (`yard/src/worker/tools.rs:866`); `a_killed_install_leaves_no_version_dir` (`yard/src/worker/tools.rs:919`) |
| Advance tools current link (`yard/src/worker/tools.rs:282`) | deploy number/version → deploy link and atomic current-link rename | R; **shown** older deploy cannot move current backward; same deploy is a no-op | `deploys_answered_out_of_order_leave_current_at_the_later` (`yard/src/worker/tools.rs:1104`) |
| Remove tool staging/unused versions (`yard/src/worker/tools.rs:298`, `:329`) | current + in-use set/newest retention → removed directories/links | C; **suspected** completeness of in-use set through link loss needs reconnect/GC fixture; local selection code preserves named versions | `a_killed_install_leaves_no_version_dir` (`yard/src/worker/tools.rs:919`); `gc_keeps_current_the_newest_and_any_in_use` (`yard/src/worker/tools.rs:1212`), selection only; none for in-use set completeness across reconnect |
| Rotate worker token file (`yard/src/worker/rotate.rs:76`; `yard/src/worker/serve.rs:476`, `:515`, `:615`) | old token remains usable until next registers; staged `.next` token synced before reconnect → accepted registration, rename over installed file and parent sync before serving, then memory adopts token | O; **shown** D/Y: registration retries `.next`, including death before registration or rename; failed rename/sync prevents serving and retries on later registration. N **safe**: failed staging leaves installed token; retry rotation without publishing partial credentials. L **safe**: reconnect uses staged token first and finishes adoption before serving. Grade is for tested protocol/file phases, not arbitrary storage power loss | `a_worker_that_died_before_registering_with_next_recovers` (`yard/src/worker/tests/rotation.rs:369`); `a_worker_that_died_before_the_rename_recovers` (`:378`); `a_rename_that_fails_is_done_at_a_later_register` (`:388`); `a_sync_that_fails_is_done_at_a_later_register` (`:407`); `a_rotate_that_fails_after_next_was_made_is_tried_again_on_the_installed_layout` (`:425`) |
| Retool a job link (`yard/src/worker/runner/tools.rs:156`; `yard/src/worker/calls.rs:65`) | keyed job/version and ticket lock → pinned job tool link/answer; not the host current link | R; **shown** a queued retool from an old connection never moves the link after reconnect. D/Y **repeated harmlessly** for reapplying the same version; N **safe** retry on current connection; L **safe** stale queued work is fenced. Missing-version resume has separate resolution/failure, not silent repinning | `a_retool_held_on_the_ticket_lock_across_a_reconnect_never_moves_the_link` (`yard/src/worker/tests/pinned_tools.rs:84`) |

### Additional recovery-test scope

These tests also cover the job rows above; names are given to distinguish
job recovery from the later conductor decision to rerun a lost pass. All are
**shown** for the assertions read, not claims that their binaries were run here.

- Launch/adopt: `a_worker_killed_mid_job_leaves_the_job_and_registers_again`
  (`yard/tests/restarts/worker_cases.rs:63`) and
  `yardd_killed_while_a_worker_holds_a_job_keeps_the_job_when_the_worker_registers_again`
  (`:91`) keep the keyed job through process restarts.
- Pass recovery: `a_question_pass_running_when_yardd_and_its_worker_die_outlives_them`
  (`yard/tests/restarts/passes.rs:102`),
  `a_check_running_when_yardd_dies_outlives_the_restart` (`:107`),
  `a_check_running_when_its_worker_dies_outlives_the_restart_or_reruns` (`:112`),
  `a_check_running_when_yardd_and_its_worker_die_outlives_them_or_reruns` (`:117`),
  and the fix cases at `:122`, `:127`, `:132` recover or rerun as the test
  names say; check recovery is not a promise never to rerun a lost check.
- Lost result: `a_job_lost_with_its_files_while_yardd_is_down_is_not_run_again`
  (`yard/tests/restarts/worker_cases.rs:178`) and
  `a_job_lost_with_no_files_while_yardd_is_down_ends_once_and_is_not_run_again`
  (`:200`) terminate the old job once rather than relaunching its identity.
- Conductor policy: `a_build_lost_while_its_worker_is_down_ends_lost_and_runs_again`
  (`yard/tests/restarts/pass_ends.rs:52`),
  `a_build_done_with_its_files_while_yardd_is_down_is_collected_once` (`:154`),
  and `a_build_stopped_with_its_files_while_yardd_is_down_ends_stopped_and_parks`
  (`:182`) prove rerun, collect-once and park are different outcomes.
- Lease/start fencing: `a_supervisor_whose_lease_is_past_starts_nothing_and_exits_lost`
  (`yard/src/worker/tests/confined.rs:6`) and
  `a_launch_held_on_the_ticket_lock_across_a_reconnect_never_starts`
  (`yard/src/worker/tests/connect.rs:856`) cover expired and stale queued launches.

## Notifications, backups and deploy steps

| Action and pinned evidence | Records: before → after | Cases; evidence and settlement | Boundary test read |
|---|---|---|---|
| Send ordinary Web Push notification (`yard/src/push.rs:809`, `:1006`) | persisted board/pending source, memory cursor/retry → provider response then device sent/failure stamp | P; **shown** missing durable outbox, finding 6; visible duplication from Y **suspected**, finding 7 | `another_failure_is_retried_three_times_and_marks_the_device_failing` (`yard/src/push/tests.rs:655`), live retries only |
| Send APNs notification over HTTP/2 (`yard/src/push.rs:946`, `:1005`; `yard/src/push/apns.rs:458`; `yard/src/push/h2.rs:12`, `:35`) | persisted board/pending source plus memory cursor/retry → APNs status/retry-after, then device sent/failure stamp; no durable per-notice receipt | P; **shown** separate TLS/HTTP2 exchange sends before awaiting status, with no transport receipt recovery; same lost-outbox D/N as Web Push. Y **repeated with harm**, **suspected** visible duplicates: thread collapse id can coalesce, nonthread alerts lack it. L **safe**, no worker dependency. Settle with accepted-but-lost HTTP2 response and pusher reconstruction fixture | `the_app_is_sent_the_role_a_fixed_line_the_thread_and_the_badge_and_nothing_else` (`yard/src/push/tests/apns.rs:273`); `the_environment_picks_the_host` (`:367`); `a_send_reaches_an_http2_server_over_tls_and_its_status_comes_back` (`yard/src/push/tests/h2_live.rs:96`); `an_error_status_and_its_retry_after_come_back` (`:107`), not lost accepted reply |
| Reconstruct APNs provider-token cache (`yard/src/push.rs:739`; `yard/src/push/apns.rs:328`, `:342`) | settings/signing identity, no durable issuance time/token → memory cached token, reused for 40 minutes in-process; restart forgets it | D **repeated with harm**, **suspected**: new pusher mints again; Apple minimum renewal interval is 20 minutes, so early reissuance may reject delivery. Y **repeated with harm**, **suspected** after restart/remint if prior send used a token; live pusher otherwise reuses it. N **safe** mint if no earlier issuance, otherwise same **suspected** early-renewal harm even if delivery did not happen. L **safe**, independent of worker link. Remint on restart is **shown**; provider refusal requires a provider fake enforcing renewal age across pusher replacement | `a_token_is_renewed_inside_20_to_60_minutes` (`yard/src/push/tests/apns.rs:395`), same pusher at 20/39/41 minutes; none for restart within 20 minutes. Future focused command: `cargo test push::tests::apns`, through prescribed slot wrapper, not run here |
| Send owner-requested test notification (`yard/src/push.rs:628`, `:809`) | memory Hub test request → sends/device stamps | D/N **lost** on restart; Y **repeated with harm**, **suspected** duplicate if retried after uncertainty; L **safe**, no worker dependency. Memory-only request **shown**, part of finding 6 | `the_app_is_sent_the_role_a_fixed_line_the_thread_and_the_badge_and_nothing_else` (`yard/src/push/tests/apns.rs:273`), includes test-notification payload; none for restart of memory request |
| Retry failed notification (`yard/src/push.rs:708`, `:1006`) | memory retry/due time + device failure stamp → response/stamp, retry removed or rescheduled | P; **shown** queue not restored; provider retry deadline governs live process only | `a_429_waits_for_its_retry_after` (`yard/src/push/tests.rs:697`) |
| Create initial notification key (`yard/src/push.rs:146`) | absent key file → created/write/synced bytes | F; **suspected** invalid initial file strands pusher, finding 9; N **safe** create if absent | none |
| Rotate notification key / expire stale device bindings (`yard/src/push.rs:136`, `:267`) | old key and device bindings → staged rename plus device cleanup transaction | O; **shown** next pusher construction finishes stale-device cleanup after key publication while retaining a new-key subscription (named test); no claim of power-loss durability at every write | `an_interrupted_rotate_is_finished_and_a_new_subscription_survives_it` (`yard/src/push/tests.rs:1134`) |
| Make destination backup directories (`yard/src/service/backup_push.rs:190`) | due destination, no intent receipt → remote directories | R; **shown** mkdir repeated with transfer; no job-worker dependency | none |
| Upload daily database via partial then rename (`yard/src/service/backup_push.rs:237`) | local copy/due destination → remote daily file; success event after entire sequence | B; **shown** partial publication protocol, whole-generation completeness **suspected**, finding 2 | none |
| Upload weekly database copy (`yard/src/service/backup_push.rs:190`) | Sunday backup/daily copy → remote weekly file then final event | B; **shown** same partial-rename operation; same completeness caveat | none |
| Transfer referenced attachment files (`yard/src/service/backup_push.rs:270`) | files root/content-addressed names → ignore-existing remote files | B; **shown** replay does not rewrite existing objects; assumptions about destination file integrity **suspected**, settle with isolated interrupted rsync/rclone fixture | none |
| Prune remote backup generations/partials (`yard/src/service/backup_push.rs:294`) | retention listing/current filename → deletions then final success event | C; **suspected** hard-death transfer child could overlap later pruning; timeout kills group (`:379`), daemon SIGKILL behavior needs isolated process test | none |
| Deploy fetch on hosts (`yard/src/service/deploy/run.rs:165`) | durable request id → helper fetch answer; seen-host cache is memory only | H; **shown** restart asks with same identity; actual helper execution crash recovery **suspected**, settle with helper interrupted-fetch fixture | `a_deploy_fetches_from_the_own_repo_it_began_with_after_a_reload_and_a_restart` (`yard/src/worker/tests/deploys.rs:353`); `both_hosts_fetch_when_asked_and_install_when_yardd_refuses_their_old_build` (`yard/src/worker/tests/update_helper.rs:251`) |
| Apply drain/capacity limit (`yard/src/service/deploy/run.rs:248`) | persisted deploy drain/caps → in-memory host caps and wakeups | R; **shown** later turns reapply caps; no reliance on one lost notification | `a_deploy_changes_every_host_with_a_yardd_restart_in_each_step` (`yard/src/worker/tests/deploys.rs:373`) |
| Install yardd build (`yard/src/service/deploy/run.rs:305`; `yard/src/update_helper.rs:274`) | durable step/request, atomic request file → helper answer and running-build check before Workers | H; **shown** engine does not reinstall an already-restored old request; stuck helper answer needs inspection, not a fabricated success. Actual binary-swap atomicity **suspected**, see limits below | `a_deploy_changes_every_host_with_a_yardd_restart_in_each_step` (`yard/src/worker/tests/deploys.rs:373`); `a_new_yardd_that_never_started_lost_nothing` (`yard/src/service/deploy/tests.rs:174`), helper result recovery, not actual binary swap |
| Install worker build (`yard/src/service/deploy/run.rs:350`; `yard/src/worker/update.rs:33`) | durable deploy request/order → helper answer plus next worker register | H; **shown** same order resumes from last helper answer; **t-2330** owns checks surviving deploy, excluded from ten | `a_deploy_changes_every_host_with_a_yardd_restart_in_each_step` (`yard/src/worker/tests/deploys.rs:373`); `both_hosts_fetch_when_asked_and_install_when_yardd_refuses_their_old_build` (`yard/src/worker/tests/update_helper.rs:251`) |
| Confirm/keep deploy (`yard/src/service/deploy/run.rs:350`, `:397`) | durable Keep choice → helper confirmation, atomic deploy end + alert | H; **shown** keep/undo choice persists before own helper request; named deploy-step restart tests cover protocol replay and confirmation identity. Installed helper interior remains **suspected**, needing a helper-level interrupted confirmation fixture | `only_an_installed_answer_to_the_deploys_own_request_confirms_it` (`yard/src/service/deploy/tests.rs:125`); `a_deploy_changes_every_host_with_a_yardd_restart_in_each_step` (`yard/src/worker/tests/deploys.rs:373`) |
| Undo deploy / install previous (`yard/src/service/deploy/run.rs:305`, `:350`; `yard/src/update_helper.rs:255`) | durable Undo/Previous intent and saved-build identity → helper answer then deploy end | H; **shown** rollback protocol survives yardd restart at each step and restores all hosts without fetching in the named test; actual installed helper swap/crash behavior remains **suspected**, needing interrupted previous/install evidence | `a_rollback_puts_the_build_before_back_on_every_host_and_fetches_nothing` (`yard/src/worker/tests/deploys.rs:655`) |
| Publish helper request / withdraw untaken request (`yard/src/update_helper.rs:274`, `:309`) | stable request id → synced staged JSON renamed whole; timeout removes matching pending request | H; **shown** ask does not reissue an answered/working id; no general guarantee that the installed helper's external actions are atomic | `both_hosts_fetch_when_asked_and_install_when_yardd_refuses_their_old_build` (`yard/src/worker/tests/update_helper.rs:251`), repeat request id; none for every publication/withdrawal kill point |
| Publish deploy result alert (`yard/src/service/deploy/run.rs:444`) | helper result/deploy state → end_and_tell transaction, then wake | O; **shown** end and board alert atomic; any push generated from that board item has profile P, not exactly-once delivery | `a_restored_store_ends_the_deploy_with_the_caps_back_and_one_post` (`yard/src/service/deploy/tests.rs:149`) |

## Contract comparison: differences, matches and unproved promises

Do not edit the owning documents to make these gaps disappear. Proposed
code-host guarantees are not silently treated as already implemented.

| Owning promise | Compared source and conclusion |
|---|---|
| `yard/docs/contracts.md:431`, rule 7: claim checked with ticket writes | **Shown match at the boundary:** `yard/src/ports/github/live/request.rs:226` checks its watch before send; DB writes remain claim-checked. **Shown limitation, not a new permission:** a request already sent is not retracted by losing the claim. Refused-write handling belongs to **t-2412 / t-2413**. |
| `yard/docs/contracts.md:435`, rule 11: record job before launch, recover by key, no two jobs in one worktree | **Shown match for conductor job identity:** `yard/src/conductor/drive/run_job.rs:211`, `:306`; runner find-before-launch at `yard/src/ports/job_runner/live/launch.rs:306`. **Suspected uncovered edge:** edit-helper checkout metadata follows creation (finding 8); that is not evidence of two launched conductor jobs. |
| `yard/docs/contracts.md:436`, rule 12: open PR idempotent by repo/branch | **Shown match:** `yard/src/ports/github/live/port.rs:70` finds existing open PR and recovers create conflict. Title/body/label repair is necessary before returning it. No new mismatch established. |
| `yard/docs/contracts.md:437`, rule 13: resolution idempotent by own first-line marker | **Shown match for visible existing marker:** `yard/src/ports/github/live/reads.rs:693`. **Suspected mismatch with an unconditional exactly-once reading:** lookup does not serialize two pending creations (finding 10). Need delayed visibility test before asserting violation; do not count quoted or foreign markers as receipts. |
| `yard/docs/design/worker.md:128`, recovery by durable keys/supervisors, placements and tombstones | **Shown match for keyed launch/stop:** runner order, STOPPED and start fencing at `yard/src/worker/runner.rs:735`; stop at `yard/src/ports/job_runner/live/launch.rs:447`. **Suspected implementation gap:** arbitrary mid-git/file mutations are not undone merely by link closure (`yard/src/worker/link.rs:119`), including finding 3. The doc's recovery claim must not be read as a transactional guarantee for every tool action. |
| `yard/docs/design/worker.md:159`, restored holds before new capacity | **Shown match in inspected admission path:** `yard/src/service/slot.rs:251`; ledger at `yard/src/service/gate/slots.rs:417`. Restart tests at `yard/tests/restarts.rs:98`, `:387`, `:405`, `:422` prove the covered local cap/free scenarios. Remote guard recovery is also **shown** for unknown listings, seen-then-gone guards and restart-before-observation in `yard/src/service/workers/tests/dead_holds.rs:12`, `:268`, `:378`; untested timing is not a declared violation. |
| `yard/docs/design/worker.md`, deploy steps/request recovery | **Shown protocol match:** durable steps at `yard/src/service/deploy/run.rs:117`, stable helper ids at `yard/src/worker/update.rs:33`, atomic request publication at `yard/src/update_helper.rs:274`. **Unproved, suspected:** installed helper's binary swap/restart and checks across it. **t-2330** owns check continuity. Do not infer full deploy atomicity from atomic JSON alone. |
| `yard/docs/design/code-hosts.md:1`, section 1: only judged head; unanswered merge barrier before further branch work | **Shown mismatch explicitly acknowledged as not built in that document:** expected-SHA merge exists (`yard/src/ports/github/live/port.rs:324`), but a request may land after readback/timeout. Durable merge-sent resolution/barrier is **t-1847**, not a new finding in the ten. |
| `yard/docs/design/code-hosts.md:1`, section 1: CI observations belong to run and attempt | **Shown relevant gap:** fix-cancel debt can be cleared on uncertain cancellation; debt repayment POST is not attempt-conditional (`yard/src/conductor/drive/fix_cancel.rs:140`, `:242`). Findings 4–5 need attempt-aware reconciliation; whether another rerun is actually accepted is **suspected**. |
| `yard/docs/design/conductor-holes.md:1`, merge-main recovery and interrupted repair records | **Shown partial coverage:** completed special renumber can be undone (`yard/src/ports/git/live/port.rs:662`; `yard/src/conductor/drive/repair.rs:421`). **Suspected gap beyond completed-commit recovery:** kill during uncommitted renumber bypasses rollback, finding 3. End-to-end fixture must establish whether broader repair prevents harm. |

No unconditional promise of exactly-once notifications or atomic off-host backup
publication was found in these four owning documents. Findings 2, 6 and 7 are
recovery gaps, not invented violations of those contracts. The audit does not
change the documented permission, review or merge requirements.

## Evidence still needed, without stopping the audit

- **Suspected / provider evidence:** Can a comment creation remain in flight and
  invisible through the next marker lookup? Can a second rerun be accepted after
  the unanswered first rerun ends? The isolated fakes described in findings 5
  and 10 should establish the client's behavior; GitHub behavior needs an
  authorized observation by the yard role, not a lane's live request.
- **Suspected / live installation evidence:** Which backup destinations are in
  use, which have referenced files already, and do service-manager policies
  kill backup-transfer process groups on daemon death? These affect finding 2
  and prune overlap, not the shown publication order. Read live settings and
  service policy only in an authorized role session; no private values belong
  in the follow-up ticket.
- **Suspected / installed helper evidence:** `yard/src` publishes requests and
  consumes answers, but the installed updater's process/binary swap and service
  restart are outside that source boundary. Which helper revision is installed
  on each of the owner's three machines? Verify stable-id recovery through
  fetch, install, keep and previous on isolated helper directories before
  grading the whole deploy safe. The profile H grades the inspected protocol,
  not uninspected shell or service-manager effects.
- **Suspected / process-death evidence:** Kill-point fixtures are needed for
  git creation windows outside the covered crash/reuse and reroot tests,
  individual saved-file writes outside the covered index-reset window,
  bundle/ref cleanup, renumbering, edit-helper intent, slot group markers
  and copy-back. Existing merge reset/clean recovery is already covered. A yardd
  restart alone may leave a worker-side operation running; separately test
  killing the process that actually performs the mutation.
- **Suspected / APNs restart evidence:** Reconstruct the pusher inside 20 minutes
  with the same signing identity and a fake enforcing the provider renewal
  interval. The existing 20/39/41-minute test keeps one pusher alive, so it
  does not settle early token reissuance after restart or actual provider refusal.
- **Suspected / delivery evidence:** Does the provider/device coalesce a replay
  into one visible alert? A fake can prove repeat requests, not two visible
  alerts. The minute throttle and pending retries live in the pusher; restarting
  it is a different test from advancing its clock.

No commands below were run. After adding the proposed isolated fixtures, use
focused commands, from `yard/`, through the job's prescribed slot wrapper:
`cargo test ports::github::live::tests` for HTTP uncertainty fixtures;
`cargo test conductor::drive` for debt/replay fixtures;
`cargo test push::tests` for pusher reconstruction and delivery fixtures;
`cargo test ports::git::live` for local-remote/renumber fixtures;
`cargo test update_helper::tests` for helper request protocol fixtures;
`cargo test --test suite restarts::` for daemon restart fixtures.
New kill-point tests must fail without the corresponding recovery fix. These
commands are future validation suggestions, not evidence of passing tests here.

## Scope and handoff

The inventory covers the identified action families in `yard/src`, including
writes reached indirectly through the git, GitHub and job-runner ports. Routine
in-process database writes, pure host gauges, log reads and downloads that do
not move refs are not separate outside actions. Model/check/gate execution is
listed at its launch boundary; the arbitrary program's own remote actions
cannot be enumerated from yard's source. No claims are made about additional
users, hosts other than the owner's installation, or other code hosts.

**Shown** strengths are keyed job adoption, stop tombstones, durable slot holds,
read-before-retry for several GitHub operations, leased imported pushes and
save-before-close cleanup. They are not evidence that every interruption is
safe. **Suspected** rows deliberately retain their settlement work rather than
promote an unrun crash scenario to fact. The PR should repeat findings 1–10,
retain the source hash, and leave the four in-flight tickets on their rows.
Undo is deletion of this one snapshot file; no product behavior changed.
