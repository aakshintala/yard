# Outside-action restart audit

Audit, 2026-12-27. A snapshot: it is not kept up to date.

Source commit: `21f588af9d8f98069baec83c7b55745f5952ee27`.
All source citations below are repo-relative and refer to that commit, not to a
future checkout. This is a read-only audit of the owner's installation. No build,
lint, test, build slot, live store, live settings or GitHub access was used.
Tests named here were read, not run. This file proposes no permission bypass.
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
boundary test read: none. Settle with a local bare-remote race test, not live GitHub.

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
or the original tree. Existing boundary test read: none.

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
Existing boundary test read: none.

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
one replacement was requested. Existing boundary test read: none.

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
Existing boundary test read: none. Provider ordering/visibility and retry timing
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
an end-to-end proof. “None” in the test column always means no covering boundary
test was established by this audit, not that the repository has no tests.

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
| Mint/cache installation token, including scoped token (`yard/src/ports/github/live/request.rs:103`) | App credentials/config → memory token and call log; scoped issuance checks log failure | R; **shown** new mint is possible after cache loss; old issued token is not revoked by forgetting it. Expiry limits overlap; no token values audited | none |
| Create PR (`yard/src/ports/github/live/port.rs:70`) | ticket branch/head → open-PR event in caller | O; **shown** finds branch's open PR and handles already-exists response; no branch reuse assumed, contracts rule 12 | none |
| Repair existing PR title/body when opening (`yard/src/ports/github/live/port.rs:8`) | desired opening text → updated remote fields, then returned PR | R; **shown** absolute PATCH, retry repairs partial opening | none |
| Apply opening label (`yard/src/ports/github/live/port.rs:24`) | requested label → remote label, then successful open return | R; **shown** existing PR path labels again after interrupted opening | none |
| Mark draft PR ready (`yard/src/ports/github/live/port.rs:115`) | PR identity → remote ready state/return | O; **shown** reads draft before GraphQL mutation; already ready is adopted | none |
| Set PR body (`yard/src/ports/github/live/port.rs:163`) | desired body → remote body/return | R; **shown** absolute PATCH; overwriting a concurrent manual edit is separate policy, not exactly-once delivery | none |
| Set PR title (`yard/src/ports/github/live/port.rs:176`) | desired title → remote title/return | R; **shown** absolute PATCH | none |
| Post review status (`yard/src/ports/github/live/port.rs:300`) | judged SHA/review gate → remote status and caller progress | A; **shown** pinned SHA/context, duplicate entries not duplicate merges | none |
| Squash merge (`yard/src/ports/github/live/port.rs:324`; `yard/src/conductor/drive/close.rs:319`) | judged head and merge underway → merge outcome event/readback | U; **shown** expected-SHA request and claim fencing do not settle an unanswered in-flight request. **t-1847** owns unresolved-merge barrier; present code can proceed after readback without the proposed barrier | none |
| Post resolution once (`yard/src/ports/github/live/reads.rs:693`; `yard/src/conductor/drive/close.rs:107`) | marker/body → remote comment, then ResolutionNoted | O normally; Y/D **repeated with harm**, **suspected**, only if earlier POST remains invisible/in flight (finding 10). L **safe**, direct yardd HTTP. Settle with delayed visibility fake | none |
| Create marked upsert comment (`yard/src/ports/github/live/port.rs:397`) | desired marker/text → remote comment/return | O with same **suspected** Y/D override as resolution; finding 10; list/create is not one transaction. Settle with delayed visibility fake | none |
| Edit existing marked comment (`yard/src/ports/github/live/port.rs:411`) | matched comment id and desired text → PATCH/return | R; **shown** exact desired body, unchanged body short-circuits | none |
| Add label (`yard/src/ports/github/live/port.rs:426`) | desired label → remote label/return | R; **shown** set-like add | none |
| Remove label (`yard/src/ports/github/live/port.rs:438`) | label name → absent label/return | C; **shown** missing label accepted | none |
| Close PR (`yard/src/ports/github/live/port.rs:460`; `yard/src/conductor/drive/close.rs:63`) | close intention and marked note → closed remote PR/readback | R; **shown** close readback detects merge race before destructive cleanup; note creation has finding 10 caveat | none |
| Close linked issue (`yard/src/ports/github/live/port.rs:477`; `yard/src/conductor/drive/close.rs:115`) | linked issue/close path → remote closed, then IssueClosed | R; **shown** absolute state/reason | none |
| Reopen issue (`yard/src/ports/github/live/port.rs:924`) | issue identity → remote open/return | R; **shown** absolute state PATCH | none |
| Request first automatic failed-CI rerun (`yard/src/ports/github/live/port.rs:508`) | observed run attempts → POST/next observed attempt | O; **shown** attempt-based recovery avoids re-asking after attempt advances; simultaneous acceptance needs provider test | none |
| Rerun selected failed jobs (`yard/src/ports/github/live/port.rs:620`) | run id/asked attempt → rerun response/readback | O; **shown** advanced attempt is adopted, 422 reconciled; in-flight visibility caveat **suspected**, settle by delaying attempt advancement in fake | none |
| Cancel another ticket's CI for a fix (`yard/src/ports/github/live/fix_runs.rs:127`; `yard/src/conductor/drive/fix_cancel.rs:140`) | CI_CANCELLED_FOR_FIX debt → confirmed attempt or CI_REQUEUED | D **safe** debt replay; Y **lost** debt cleared on transport uncertainty; N **safe** refusal means nothing cancelled; L **safe** direct HTTP. **Shown**, finding 4 | none |
| Rerun CI to repay fix debt (`yard/src/conductor/drive/fix_cancel.rs:182`; `yard/src/ports/github/live/fix_runs.rs:170`) | owed debt/current PR head → POST, then CI_REQUEUED | D/Y **repeated with harm**, **suspected** extra accepted attempt; N **safe** retry; L **safe** direct HTTP. Ordering **shown**, finding 5; settle with accepted-lost-answer fake | none |
| Create filing issue (`yard/src/sync.rs:936`; `yard/src/ports/github/live/port.rs:762`) | durable filing marker → remote issue, then link_filed | O; **shown** scans own marked issues on recovery before creating. Still-in-flight invisibility **suspected**; test delayed POST/list before claiming exactly-once | none |
| Create milestone (`yard/src/ports/github/live/reads.rs:399`) | title requested by issue write → remote milestone number/return, no dedicated receipt | O; **suspected** list-then-create may race or need conflict recovery; settle with accepted-lost-answer milestone fake | none |
| Publish issue title/body/milestone (`yard/src/sync.rs:1008`; `yard/src/ports/github/live/port.rs:793`) | published snapshot and replacement preservation → remote fields, then set_published | R; **shown** snapshot is after write, fence/skip checked before publication | none |
| Publish issue added labels (`yard/src/ports/github/live/port.rs:825`) | desired diff → remote labels, then final published snapshot | R; **shown** partial write retried as desired state | none |
| Publish issue removed labels (`yard/src/ports/github/live/port.rs:836`) | desired removals → absent labels, then final published snapshot | C; **shown** 404 accepted | none |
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
| Create/reuse ticket worktree (`yard/src/ports/git/live/plumbing.rs:1128`) | ticket/repo/branch → git worktree and caller event | O; **shown** validates existing symbolic branch, prunes stale registration; partial git add recovery **suspected**, settle by process kill inside worktree add | none |
| Create imported-branch checkout (`yard/src/ports/git/live/port.rs:60`) | named upstream branch → tracking checkout/return | O; **suspected** end-to-end partial creation recovery; settle with kill between fetch and worktree registration | none |
| Make/update scratch host-check checkout (`yard/src/ports/git/live/port.rs:109`) | requested commit → detached clean checkout/return | R; **shown** reset/clean is deliberate for scratch, not author edits | none |
| Relocate checkout through restore staging (`yard/src/ports/git/live/port.rs:156`; `yard/src/ports/git/live/plumbing.rs:1266`) | durable prior location and pending-save note → staging moved and rerooted location | O; **shown** deterministic path/staging cleanup; partial move across filesystem failure **suspected**, settle with restore fault injection | none |
| Lay saved dirty work over checkout (`yard/src/ports/git/live/port.rs:325`) | pending save note/tree → files/index, note removed | O; **shown** detects already-laid snapshot; interrupted individual file writes **suspected**, settle with restore process kill | none |
| Stage and commit job edits (`yard/src/ports/git/live/port.rs:399`) | job result/worktree → git commit, then conductor event | O; **suspected** caller must distinguish already-committed from nothing-to-commit; settle with end-to-end kill after commit before event | none |
| Commit diagnosis test patch (`yard/src/ports/git/live/port.rs:412`; `yard/src/conductor/drive/run_job.rs:137`) | diagnosis patch/baseline → patch commit and saved WIP before job | O; **suspected** interruption proof needs patch caller/recovery test; contracts rule 11 requires no duplicate patch | none |
| Snapshot/push WIP (`yard/src/ports/git/live/port.rs:425`; `yard/src/worker/calls.rs:750`) | job/worktree and snapshot head → forced WIP ref, then saved event | R; **shown** same snapshot can be pushed again; concurrent newer save overwrite is **suspected**, settle under reconnect + ticket fencing fault | none |
| Direct ticket/imported branch push (`yard/src/ports/git/live/plumbing.rs:638`) | local head/tracking SHA → remote ref and returned rebuilt head; conductor records afterward | O; **suspected** accepted-lost-reply plus rebuilt-head reconciliation must be tested through conductor; lease protects imported overwrite, not receipt atomicity | none |
| Split normal branch push (`yard/src/ports/git/live/bundle.rs:376`) | verified ticket bundle/head → FF remote branch, returned commit, then conductor event | R; **shown** no forced normal-branch overwrite; interrupted remote answer needs observed head reconciliation, **suspected**, settle by dropped push response | none |
| Split imported branch push (`yard/src/ports/git/live/bundle.rs:481`; `yard/src/worker/calls.rs:640`) | approved imported target and fetched SHA → leased remote ref/return | O; **shown** target checked and lease protects against intervening head; unanswered acceptance recovery **suspected**, local remote test needed | none |
| Move local branch after recording rebuilt push (`yard/src/ports/git/live/plumbing.rs:789`; `yard/src/conductor/drive/pr.rs:805`) | pushed/rebuilt head recorded → CAS update local branch | O; **suspected** caller must skip completed CAS on replay; settle by kill after update-ref before next event | none |
| Fetch/merge main (`yard/src/ports/git/live/port.rs:453`; `yard/src/ports/git/live/plumbing.rs:802`) | prior branch head → merge commit or MERGE_HEAD/conflicts, then saved/event | O; **shown** merge-in-progress is observable; partial git subprocess effects **suspected**, settle with merge restart test | none |
| Take generated paths from main during repair (`yard/src/ports/git/live/port.rs:470`) | merge conflict + configured paths → checkout/rm staged paths | R; **shown** desired paths repeat; interrupted mixed path set **suspected**, settle by kill midway | none |
| Renumber migrations/rewrite references (`yard/src/ports/git/live/port.rs:510`) | clean head/merge, no durable plan → edits/moves/commit, then renumber events | F; **shown** no crash rollback, finding 3; N **safe**, retry clean plan; actual downstream outcome needs kill/reopen test | none |
| Undo completed renumber (`yard/src/ports/git/live/port.rs:662`; `yard/src/conductor/drive/repair.rs:421`) | recognizable renumber commit → reset to parent before repair | O; **shown** recognizes completed special commit; does not establish recovery for finding 3's uncommitted partial edits | none |
| Abort in-progress merge (`yard/src/ports/git/live/port.rs:653`) | MERGE_HEAD → abort result/return | C; **shown** absent MERGE_HEAD short-circuits | none |
| Reset checkout hard / reset keep (`yard/src/ports/git/live/port.rs:682`) | explicit target head → ref/index/files reset/return | R; **suspected** interruption and dirty-file preservation differ between modes; settle with mode-specific restart fixtures, never treat hard reset as permission to discard owner edits | none |
| Delete ticket branch and WIP ref (`yard/src/ports/git/live/port.rs:1706`; `yard/src/conductor/drive/close.rs:145`) | closed-work save/unused-WIP event → remote deletion, then BranchDeleted | C normally; Y/D **repeated with harm**, **suspected**, if a ref advanced before an unleased deletion, finding 1. N **safe** retry; L same race after reconnect | none |
| Snapshot/push closed work (`yard/src/ports/git/live/port.rs:1759`; `yard/src/conductor/drive/close.rs:215`) | close intent + workflow check → closed ref then CloseSaved | R; **shown** failed save parks rather than deletes work; newer concurrent save caveat as WIP | none |
| Delete closed saved ref (`yard/src/ports/git/live/port.rs:1799`) | explicit saved-ref cleanup → absent ref/return | C with finding 1 lease caveat (**suspected** D/Y/L harm if ref advances); settle by same remote race test | none |
| Push saved/approved parked work (`yard/src/ports/git/live/port.rs:1815`) | saved commit/approval → remote branch then caller progress | O; **suspected** end-to-end replay of all outcomes; settle with accepted-lost-answer approval fixture | none |
| Create temporary bundle refs/file (`yard/src/ports/git/live/bundle.rs:310`) | named commit under clone lock → bundle bytes, temp ref/file removed | R; **shown** deterministic temporary artifacts recreated; orphan cleanup completeness **suspected**, kill during bundle creation | none |
| Receive bundle and keep parked ref (`yard/src/ports/git/live/bundle.rs:522`) | approved ticket/commit bundle → verified parked ref | R; **shown** identity checked before update; repeated same object harmless | none |
| Drop parked ref (`yard/src/ports/git/live/bundle.rs:601`) | optional expected SHA → local ref absent | C; **shown** expected SHA can refuse stale removal | none |
| Initialize worker bare clone (`yard/src/ports/git/live/bundle.rs:647`) | configured repo path/origin → bare git metadata | O; **suspected** partial init recovery; settle by kill between init and origin config | none |
| Remove ticket worktree (`yard/src/worker/runner/git.rs:22`; `yard/src/ports/git/live/port.rs:1651`) | runner REMOVED tombstone; close/save records → filesystem removal/prune then WorktreeRemoved | C; **shown** tombstone before mutation, repeats removal and checks fallback path containment; caller saves before removal | none |
| Remove scratch checkout (`yard/src/ports/git/live/port.rs:1686`) | finished host check/close → scratch absent/return | C; **shown** disposable checkout; partial removal converges | none |
| Clear build paths/cache (`yard/src/ports/git/live/port.rs:1693`) | explicit configured paths → cleared paths/return | C; **suspected** crash guarantees of delegated clearer; settle by path-scoped interrupted cleanup test | none |
| Create edit-helper worktree (`yard/src/ports/git/live/jobs.rs:23`; `yard/src/activations/edit.rs:62`) | helper row → checkout, then edit metadata | F; **suspected** unadopted checkout, finding 8; N **safe** create if still absent | none |
| Commit/bundle edit-helper result (`yard/src/ports/git/live/jobs.rs:90`, `:149`) | helper result/worktree → staged commit and bundle bytes | O; **shown** commits only if staged changes; interrupted bundle recreated; wider caller replay **suspected**, settle by finish restart fixture | none |
| Push edit-helper branch (`yard/src/ports/git/live/jobs.rs:193`; `yard/src/activations/edit.rs:109`) | helper id/recorded base → empty-lease new branch or same-head adoption, then finish_edit | O; **shown** identical remote head adopted, unrelated existing branch refused | none |
| Remove edit-helper checkout (`yard/src/activations/edit.rs:171`; `yard/src/ports/git/live/jobs.rs:264`) | durable finish_edit result with unremoved flag → removal then set_edit_removal | C; **shown** result precedes deletion and failed removal is retryable | none |
| Run edit gate command (`yard/src/activations/edit.rs:198`) | helper/edit gate config → command output/exit then recorded result | D/Y **repeated with harm**, **suspected** if gate has side effects; N **safe** execute; L **safe** local or remote command recovery needs gate restart fixture. Gate commands must not be assumed pure | none |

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
| Launch fresh model/check/helper job (`yard/src/ports/job_runner/live/launch.rs:306`; `yard/src/worker/runner.rs:735`) | job row/key/placement, runner order file → supervisor, handle, eventual result | J; **shown** find-before-spawn and saved immutable order; exact spawn/death scheduling **suspected**, settle with runner restart fixture | none |
| Resume job/session (`yard/src/ports/job_runner/live/launch.rs:306`) | same keyed order and resume inputs → launched/reused supervisor and handle | J; **shown** existing key found first, missing-dir resume validated; harness session's own remote effects are not made idempotent by this | none |
| Hold launch pending review receipt (`yard/src/worker/runner.rs:871`) | held order file → recorded hold/answer | R; **shown** repeat same hold is recoverable, not permission to launch | none |
| Unhold/release reviewed launch (`yard/src/worker/runner.rs:735`, `:871`) | held order + verified receipt/nonce/token → launched key/held file cleared | J; **suspected** full lost-answer handshake; settle by dropping second-stage reply in review-worker fixture | none |
| Stop keyed job and descendants (`yard/src/ports/job_runner/live/launch.rs:447`, `:483`) | STOPPED tombstone → process stop/end record and child stops | C; **shown** stop-before-start prevents late launch; interrupted signal/group cleanup **suspected**, settle by kill during stop then retry | none |
| Timeout a job (`yard/src/ports/job_runner/live/launch.rs:577`) | TIMED_OUT marker → end/cleanup | C; **shown** marker before ending means repeat timeout recognizes intended outcome | none |
| Retry/archive split check job (`yard/src/ports/job_runner/live/launch.rs:600`) | fixed base/child keys and order → child supervisor/result | J; **shown** child keys reused; partial archive directory behavior **suspected**, settle with split-check restart fixture | none |
| Renew running-job lease (`yard/src/conductor/drive/run_job.rs:358`; `yard/src/worker/runner.rs:735`) | claim/job key → runner lease; store claim renewed separately | R; **suspected** complete supervisor expiry timing requires lease-disconnect test; conservative next action is stop/lost recovery, not parallel launch | none |
| Transfer job result after link recovery (`yard/src/worker/runner.rs:735`; `yard/src/conductor/drive/run_job.rs:306`) | supervisor/order/result files → recovered handle/result, then step event | J; **suspected** complete watcher/reconnect proof; settle by finish-while-disconnected runner fixture | none |
| Take build slot (`yard/src/service/slot.rs:105`; `yard/src/service/gate/slots.rs:417`) | validated live job/key → durable SlotHold before useful grant, then guard claim | S; **shown** durable holds restored before admission; restart test below exercises cap, not all remote races | `a_live_hold_at_the_cap_is_never_given_to_a_second_build_after_a_restart` (`yard/tests/restarts.rs:109`) |
| Claim granted slot with guard PID (`yard/src/service/slot.rs:367`) | reserved key with claim deadline → guard identity/start in hold ledger | S; **shown** absent/freed key cannot be claimed; unanswered claim inspected/reaped rather than another build admitted blindly | none |
| Release slot (`yard/src/service/slot.rs:395`; `yard/src/service/gate/slots.rs:448`) | held key → freed ledger/pool; measurement afterward | C; **shown** duplicate free converges; measurement loss not extra capacity | `a_build_that_ends_while_yardd_is_down_frees_its_slot_after_the_restart` (`yard/tests/restarts.rs:380`) |
| Expire/reap dead guard hold (`yard/src/service/gate/slots.rs:480`) | persisted deadline/PID and observed guard state → expired/dropped hold, capacity returned | S; **shown** ledger checked and dead/expired holds reclaimed; worker-specific race **suspected**, settle with worker guard-loss fixture | `a_build_whose_caller_dies_while_yardd_is_down_frees_its_slot_after_the_restart` (`yard/tests/restarts.rs:400`); `a_build_past_its_timeout_while_yardd_is_down_frees_its_slot_after_the_restart` (`:418`) |
| Lock physical slot (`yard/src/ports/job_runner/slots.rs:196`) | slot directory/number → OS flock, released on process exit | O; **shown** descriptor lock serializes access; daemon restart alone does not release live guard's lock | none |
| Mark command process group in slot (`yard/src/ports/job_runner/slots.rs:299`) | guard/command identity → group marker file | F; **suspected** interrupted marker write can impair orphan identification; settle by kill during mark and reacquire same slot | none |
| Stop copying guard on slot expiry (`yard/src/ports/job_runner/slots.rs:229`) | marker/PID/start identity + still-owned check → signal and observed exit | C; **shown** PID identity and ownership checked before signal; stop/reuse scheduling **suspected**, settle with expiry fixture | none |
| Prepare source copy in build slot (`yard/src/cli/slot_run/copy.rs:64`) | worktree/source slot → pointer/files and in-memory before stamps | R; **suspected** crash halfway is repaired by next prepare; settle with killed preparation fixture | none |
| Copy command edits back (`yard/src/cli/slot_run/copy.rs:125`) | before stamps in guard memory → removals/copies into worktree, then exit result | F; **shown** multi-file mutation is not transactional; suspected mixed-tree recovery requires guard-kill test; not proof of a bad merge | none |
| Install immutable tools version (`yard/src/worker/tools.rs:193`) | repo/commit/forbid metadata → staging renamed to version directory | O; **shown** existing installed version not rewritten and staging used; no power-loss durability claim | none |
| Advance tools current link (`yard/src/worker/tools.rs:282`) | deploy number/version → deploy link and atomic current-link rename | R; **shown** older deploy cannot move current backward; same deploy is a no-op | none |
| Remove tool staging/unused versions (`yard/src/worker/tools.rs:298`, `:329`) | current + in-use set/newest retention → removed directories/links | C; **suspected** completeness of in-use set through link loss needs reconnect/GC fixture; local selection code preserves named versions | none |

## Notifications, backups and deploy steps

| Action and pinned evidence | Records: before → after | Cases; evidence and settlement | Boundary test read |
|---|---|---|---|
| Send ordinary Web Push notification (`yard/src/push.rs:809`, `:1006`) | persisted board/pending source, memory cursor/retry → provider response then device sent/failure stamp | P; **shown** missing durable outbox, finding 6; visible duplication from Y **suspected**, finding 7 | `another_failure_is_retried_three_times_and_marks_the_device_failing` (`yard/src/push/tests.rs:655`), live retries only |
| Send owner-requested test notification (`yard/src/push.rs:628`, `:809`) | memory Hub test request → sends/device stamps | D/N **lost** on restart; Y **repeated with harm**, **suspected** duplicate if retried after uncertainty; L **safe**, no worker dependency. Memory-only request **shown**, part of finding 6 | none |
| Retry failed notification (`yard/src/push.rs:708`, `:1006`) | memory retry/due time + device failure stamp → response/stamp, retry removed or rescheduled | P; **shown** queue not restored; provider retry deadline governs live process only | `a_429_waits_for_its_retry_after` (`yard/src/push/tests.rs:697`) |
| Create initial notification key (`yard/src/push.rs:146`) | absent key file → created/write/synced bytes | F; **suspected** invalid initial file strands pusher, finding 9; N **safe** create if absent | none |
| Rotate notification key / expire stale device bindings (`yard/src/push.rs:136`, `:267`) | old key and device bindings → staged rename plus device cleanup transaction | O; **suspected** complete crash sequence between rename and SQL commit; settle by kill at both sides, verify next stale cleanup reconciles bindings | none |
| Make destination backup directories (`yard/src/service/backup_push.rs:190`) | due destination, no intent receipt → remote directories | R; **shown** mkdir repeated with transfer; no job-worker dependency | none |
| Upload daily database via partial then rename (`yard/src/service/backup_push.rs:237`) | local copy/due destination → remote daily file; success event after entire sequence | B; **shown** partial publication protocol, whole-generation completeness **suspected**, finding 2 | none |
| Upload weekly database copy (`yard/src/service/backup_push.rs:190`) | Sunday backup/daily copy → remote weekly file then final event | B; **shown** same partial-rename operation; same completeness caveat | none |
| Transfer referenced attachment files (`yard/src/service/backup_push.rs:270`) | files root/content-addressed names → ignore-existing remote files | B; **shown** replay does not rewrite existing objects; assumptions about destination file integrity **suspected**, settle with isolated interrupted rsync/rclone fixture | none |
| Prune remote backup generations/partials (`yard/src/service/backup_push.rs:294`) | retention listing/current filename → deletions then final success event | C; **suspected** hard-death transfer child could overlap later pruning; timeout kills group (`:379`), daemon SIGKILL behavior needs isolated process test | none |
| Deploy fetch on hosts (`yard/src/service/deploy/run.rs:165`) | durable request id → helper fetch answer; seen-host cache is memory only | H; **shown** restart asks with same identity; actual helper execution crash recovery **suspected**, settle with helper interrupted-fetch fixture | none |
| Apply drain/capacity limit (`yard/src/service/deploy/run.rs:248`) | persisted deploy drain/caps → in-memory host caps and wakeups | R; **shown** later turns reapply caps; no reliance on one lost notification | none |
| Install yardd build (`yard/src/service/deploy/run.rs:305`; `yard/src/update_helper.rs:274`) | durable step/request, atomic request file → helper answer and running-build check before Workers | H; **shown** engine does not reinstall an already-restored old request; stuck helper answer needs inspection, not a fabricated success. Actual binary-swap atomicity **suspected**, see limits below | none |
| Install worker build (`yard/src/service/deploy/run.rs:350`; `yard/src/worker/update.rs:33`) | durable deploy request/order → helper answer plus next worker register | H; **shown** same order resumes from last helper answer; **t-2330** owns checks surviving deploy, excluded from ten | none |
| Confirm/keep deploy (`yard/src/service/deploy/run.rs:350`, `:397`) | durable Keep choice → helper confirmation, atomic deploy end + alert | H; **shown** keep/undo choice persists before own helper request; helper interior **suspected**, settle with confirm-lost-answer restart fixture | none |
| Undo deploy / install previous (`yard/src/service/deploy/run.rs:305`, `:350`; `yard/src/update_helper.rs:255`) | durable Undo/Previous intent and saved-build identity → helper answer then deploy end | H; **suspected** complete rollback crash safety beyond request protocol; settle with interrupted previous/install helper fixture | none |
| Publish helper request / withdraw untaken request (`yard/src/update_helper.rs:274`, `:309`) | stable request id → synced staged JSON renamed whole; timeout removes matching pending request | H; **shown** ask does not reissue an answered/working id; no general guarantee that the installed helper's external actions are atomic | none |
| Publish deploy result alert (`yard/src/service/deploy/run.rs:444`) | helper result/deploy state → end_and_tell transaction, then wake | O; **shown** end and board alert atomic; any push generated from that board item has profile P, not exactly-once delivery | none |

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
| `yard/docs/design/worker.md:159`, restored holds before new capacity | **Shown match in inspected admission path:** `yard/src/service/slot.rs:251`; ledger at `yard/src/service/gate/slots.rs:417`. Restart tests at `yard/tests/restarts.rs:109`, `:380`, `:400`, `:418` prove the covered local cap/free scenarios. Remote guard/reconnect timing remains **suspected**, not a declared violation. |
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
  git worktree registration, saved-work restoration, bundle/ref cleanup,
  renumbering, edit-helper intent, slot group markers and copy-back. A yardd
  restart alone may leave a worker-side operation running; separately test
  killing the process that actually performs the mutation.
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
