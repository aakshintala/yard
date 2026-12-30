# Open findings

Unsettled findings are open, not claims that an incident occurred. The last
commit containing both retired audits, `simplify-plan.md` and
`restart-audit.md`, is `3168078a6ddbc23d44e57c05b0da38b1ec83c1c6`.
The IDs below refer to those snapshots. The last commit containing the retired
`access-audit.md` is `67cfbe191a36c2f8b3c34be57ce9e398371fd539`; access IDs
below refer to that snapshot. The last commit containing `settings-audit.md`
and `crates-history.md` is `ae3994d66f5ed9c5f0e12ba12aa65a6405936457`.
Preserve the existing permission,
review, spend, recovery and data-loss safeguards when addressing any item.

## Settings and crate replay

- **Settings: saved-work retention.** `limits.saved_work_days` is accepted and
  shown but cleanup still uses 30 days (`yard/src/settings/limits.rs`,
  `yard/src/dispatcher.rs`, `yard/src/dispatcher/upkeep.rs`). Apply the in-force
  value without weakening the raise-only role restriction or losing saved work.
- **Settings: Git and GitHub timeouts.** `limits.git_timeout_secs` and
  `limits.github_timeout_secs` are accepted but the adapters use 600 and 30
  seconds (`yard/src/ports/git/live/plumbing.rs`,
  `yard/src/ports/github/live.rs`). Apply the configured values while preserving
  the review gate's bounded-call guarantees (`yard/docs/design/identities.md`).
- **Settings: repo docs by step.** The config accepts `check`, `activation`,
  `helper` and `summarise` selectors, but the corresponding jobs are not named
  repo docs (`yard/src/config/repo.rs`, `yard/src/conductor/drive/model_pin.rs`,
  `yard/src/activations/`). Decide whether to reject the ineffective selectors
  or deliver the docs where appropriate, without widening permissions.
- **Settings: release check.** The documented `service.release_check` switch
  is part of the not-yet-built release notification design
  (`yard/docs/design/release.md`); implement it with that feature.
- **Crate replay: production pilot.** No candidate passed the historical savings
  preflight; test selection and the crate move remain proposals. Re-measure a
  candidate before a pilot, and retain the approval and coverage gates in
  `yard/docs/design/crates.md`.

## Access: isolation, credentials and outside text

These are unresolved observations or missing evidence, not established live
incidents. Do not widen authority to resolve a discrepancy; use synthetic
fixtures and redacted operator evidence, never live credential dumps.

- **Access F1, F2:** Service-uid and file isolation and the effective enforcement
  mode are not established for the deployment (`yard/src/service/actor.rs`,
  `yard/src/service/server.rs`, `yard/docs/design/identities.md`). Verify the
  existing account, socket, credential and store boundaries and finish the
  enforcement transition only after its prerequisites are met.
- **Access F4:** Effective GitHub App installation scope and main protection
  are not established (`yard/src/ports/github/live/request.rs`, identities
  section 5). Compare redacted operator-supplied permissions and rules with the
  documented minimum; narrow anything excessive.
- **Access F5, remaining deployment evidence:** The review worker is refused
  bearer transport (`yard/src/service/actor.rs`), but deployed credential
  binding, lifetime and socket isolation remain unverified. Check those with
  redacted operator evidence before changing issuance; keep the socket-only rule.
- **Access F9:** Worker-held ticket slot admission remains unbuilt
  (`yard/src/service/authz.rs`, `yard/src/service/slot.rs`,
  `yard/docs/design/identities.md`). Reconcile worker-mediated and job-token
  ownership before implementing it; retain the held-claim and host fences.
- **Access F16, retained older orders:** New activation orders do not persist
  their token, and old recorded tokens are not reused; older order files can
  still contain one (`yard/src/ports/job_runner/live/launch.rs`,
  `yard/src/ports/job_runner/live/tests/tokens.rs`). Verify their retention,
  access and token lifetime with redacted operator evidence; safely remove or
  protect any still-sensitive old records without exposing their contents.
- **Access F12:** Fiber's hub supplies a session environment that Yard neither
  limits nor tests (`yard/docs/design/harness.md`, A job's environment). Check
  the hub boundary with synthetic values and restrict unrelated credentials
  without removing the sign-in needed by the session.
- **Access F13:** Unknown or transformed credentials can survive the redactors
  used by posts, handoffs and GitHub (`yard/src/session_log.rs`,
  `yard/src/ports/github/redact.rs`, `yard/src/store/posts/`). Check the
  effective inventory at each output boundary and avoid placing secrets in
  free text; use synthetic values and preserve structured content.
- **Access F14:** Outside text reaches model context without a deterministic
  instruction boundary (`yard/src/import.rs`, `yard/src/sync.rs`,
  `yard/src/conductor/drive/forms.rs`, `yard/src/activations/brief.rs`). Trace
  provenance through fresh, resumed and repair briefs and summaries, marking
  excerpts as data; retain independent authorization and structural escaping.
- **Access F15:** Activation HTTP reads and caller-scoped logs have different
  policies (`yard/src/service/console/`, `yard/src/store/session_read.rs`,
  `yard/src/store/journal.rs`). Trace which fields are intended to be private
  with two synthetic roles and apply the documented policy without broadening
  access.
- **Access lane unpark:** `yard/src/service/authz.rs` includes `merge_refused`
  among lane-liftable reasons while `yard/docs/design/identities.md` lists five
  others. Reconcile against the merge pipeline and park contract before any
  permission change; prove the chosen boundary with an own-ticket fixture.
- **Access Admin wording:** The broad Admin description and role-only actions
  need reconciliation (`yard/docs/design/identities.md`,
  `yard/src/service/authz.rs`, `yard/src/service/server/checks.rs`). Specify
  the exceptions without weakening owner, role or review safeguards.

## Access: unproved scope and transport traces

The audit recorded admission or partial traces, not complete proofs. Trace the
named callers and existing fixtures; add a focused regression or smallest fix
only where needed, keeping current scope and authority checks.

- **Claim and credential lifetime:** Check claim changes across admission and
  dispatch, job-end token issuance/revocation, workflow-edit bundle ownership,
  approval heads and live uid binding (`yard/src/service/authz.rs`,
  `yard/src/service/server/commands.rs`, `yard/src/store/workflow_edits.rs`).
  Obtain only redacted operator evidence for deployment-dependent properties.
- **Settings, board and files:** Trace dynamic settings ownership/approval,
  board read/resolve/react, channel/topic/shelf ownership and file upload
  begin/chunk/end and cleanup races (`yard/src/settings/`,
  `yard/src/store/posts/`, `yard/src/store/files.rs`).
- **Entries, search and query:** Trace entry history/writes, search result
  redaction and query aliases/resource containment (`yard/src/store/entries.rs`,
  `yard/src/store/search.rs`). Preserve caller filtering and read-only access.
- **Activations, decisions and charter:** Trace activation start/stop/subject
  transitions, stand-up chair derivation, charter replacement and decision
  keep-list lifetime (`yard/src/cli/activation.rs`, `yard/src/store/standup.rs`,
  `yard/src/cli/roles/charter.rs`, `yard/src/store/`). Preserve identity and
  owner/ratifier separation.
- **Local entry points:** Review diagnostic redaction, path checks and the
  worker, runner and internal subprocess protocols, including bench file and
  subprocess flows (`yard/src/cli/doctor.rs`, `yard/src/cli/check_perms.rs`,
  `yard/src/worker/`, `yard/src/main.rs`). OS access is not a token grant.
- **Helper isolation and credential lifecycle:** Verify helper staging and
  filesystem confinement, and GitHub token issuance and receipt lifecycle
  (`yard/src/service/server/commands.rs`, `yard/src/ports/job_runner/live/outputs.rs`,
  `yard/src/ports/github/live/request.rs`). Retain receipt and scope fences.
- **Console write completion:** Admission alone did not settle each write's
  object and state checks (`yard/src/service/console/writes.rs`, `actions.rs`,
  `files.rs`, `settings.rs`, `push.rs`). Trace downstream store checks for
  topics, posts, questions, decisions, shelves, uploads, settings, passkeys,
  push and operational actions; retain the owner and signed-write tiers.
- **External content:** Check imported/polled provenance, harness web-result and
  finder tool boundaries, native link schemes, and console viewer sandbox and
  resource policy (`yard/src/sync.rs`, `yard/src/cli/find.rs`,
  `app/src/ui/links.rs`, `yard/src/service/console/files.rs`). Use inert
  fixtures and redacted deployment settings, not live credential-bearing pages.
- **Secret retention and diagnostics:** Trace synthetic values through CLI
  credential output and Git credential-helper tracing, job-token crash residue,
  imports/find/files/briefs, GitHub error responses, protocol
  Debug diagnostics, native sign-in, push key handling, backups and exports
  (`yard/src/service/tokens.rs`, `yard/src/store/finds.rs`,
  `yard/src/ports/github/live/request.rs`, `yard/src/worker/protocol.rs`,
  `app/src/client.rs`, `yard/src/push.rs`). Verify effective retention, access,
  proxy and platform protections with redacted evidence; scrub unsafe
  diagnostics without claiming arbitrary text is secret-free.

## Pipeline

- **F2 / plan 4:** A close request following other work resets the old
  no-progress runs before close selection (`yard/values/src/values/position/`).
  Check that public-event tests
  cover both counters and no-close controls; add the missing regression if not.
- **F3 / plan 3:** A branch walk capped at 500 commits uses two ancestry checks
  rather than the whole branch (`yard/src/conductor/drive/ci_fix.rs`). Establish
  whether this can park a related failure and, if so, treat exhaustion as
  unknown. Read errors and unread trees are already handled separately.
- **F4 / plan 8:** `yard/src/conductor/drive/overlap.rs` returns false after
  64 links. Prove whether a reachable longer cycle exists; if so, handle an
  exhausted walk conservatively or detect visits, retaining the timeout and
  one-repair escape.
- **F5 / plan 6:** The fallback and configured CI repair paths have distinct
  budgets (`yard/src/conductor/drive/ci_fix.rs` and `fix_ci.rs`). If their
  failure/log observations can be shared, do so without merging the budgets,
  attempt identities or unread-log handling.
- **F6 and F9 / plan 5:** Job failure signals and lost-review recovery are
  interpreted in several places (`yard/src/conductor/drive/run_job.rs`,
  `context_full.rs`, `dispatch_stop.rs`, `lost_hub.rs`). Consider a shared
  immutable observation and accounting, keeping classifier order, separate
  retry budgets, the bounded review retry, verdict fencing and usage maxima.
  The frequency and extra cost of an unconfirmed stop remain unknown.
- **F7 / plan 7:** Queued CI, CI wait and stall use distinct clocks
  (`yard/src/conductor/drive/conditions.rs`). If observations can be shared,
  share them without suppressing notices or changing recipients and lifetimes;
  whether any notice is redundant in practice is unknown.
- **F8:** Slot recovery depends on the recorded job key and transient cause
  (`yard/src/conductor/drive/slot_wait.rs`). Consider sharing that decision
  without treating unrelated environment failures as slot waits.
- **F10 / plan 1:** Local and host-check admission assemble gated runners
  separately (`yard/src/service/pass.rs`). Consider one common constructor,
  with route-specific pools and identity explicit and all admission gates kept.
- **Documentation follow-up:** Check the transient mark-ready retry comment against
  `yard/src/conductor/drive/pr.rs` and reconcile it with the actual policy;
  do not broaden retries merely to match the old comment. Check the superseded
  conductor prose in `yard/docs/spec.md` and the superseded proposal in
  `yard/docs/design/conductor-holes.md` do not mislead a reader. Frequency of
  cross-repo parks, unread history, long overlap chains and repeated notices
  requires authorized operational evidence, not an assumption from this list.

## Pipeline: unproved rule interactions

The audit marked these as suspected, not as demonstrated defects. Before
simplifying any of them, trace the named public caller and fixture, preserving
the stated guard; add a focused regression or repair only if the trace needs
one. Locations below are in `yard/src/` unless prefixed by `yard/`.

- **R22, R24–R26:** Diagnosis saves work before advancing; check repair is
  bounded, waits for an existing repair and saves/resets before another
  (`conductor/drive/steps/build.rs`, `repair.rs`). Trace save failure,
  adoption and relocation.
- **R34:** Unfinished, cut, no-result and resume-refused retry scopes differ
  from quota (`conductor/drive/run_job.rs`). Trace overlapping signals.
- **R47, R65, R66:** Mixed conflicts invalidate the appropriate reviews;
  only eligible small fixes resume a reviewer; reviewer strays are discarded
  to the judged head (`conductor/drive/repair.rs`, `verify_resume.rs`,
  `strays.rs`). Trace review chain and dirty-worktree boundaries.
- **R55, R59, R63:** CI flake filing, failure attribution and Mac-only fix
  placement follow separate policies (`conductor/drive/wait_ci.rs`,
  `ci_verdict.rs`, `mac_only.rs`). Trace sightings, missing reports and no host.
- **R72, R75, R80, R81:** Uncertain merges retain their lock during readback;
  merge-check repair, second approval and host-check receipts remain bounded
  (`conductor/drive/merge_readback.rs`, `merging.rs`, `dispatch.rs`,
  `host_checks.rs`). Trace failed readback, changed head and lost-host cases.
- **R85–R87:** Stall and CI notices are distinct; cancellation selects eligible
  runs and later repays victims (`conductor/drive/conditions.rs`,
  `fix_cancel.rs`). Trace notice lifetimes, fraction and late requeue.
- **R89, R95, R96:** Spend stops launches and unread stop/find results retain
  reservations until absence is confirmed (`service/gate/gated.rs`,
  `service/pass.rs`, `conductor/drive/run_job.rs`). Trace admission and
  remote-disconnect recovery.
- **R100, R102–R104, R107:** Capacity, resource gauges, split-check slots,
  placement and separate grant/command deadlines have distinct fences
  (`service/gate/slots.rs`, `service/gate/gated.rs`, `service/slot.rs`,
  `service/workers/register.rs`). Trace ordering, restore and expiry.
- **R111, R112, R124–R130, R141:** Helper lifetime/completion and failed-stop
  usage, CI-ended and main-green commitment firing, role admission/removal/reload, and deploy
  admission/drain/pick need full caller traces (`activations.rs`,
  `activations/helpers.rs`, `conductor/drive/ci_ended.rs`,
  `service/roles_d.rs`, `service/reload.rs`, `service/deploy/`). Keep the
  current lifetime, authority, capacity and result fences.
- **R14–R16, R29/R98/R99, R42/R57, R60/R61:** Mixed finding priority,
  slot-wait recovery across restart, CI/local failure identity and an owed
  flake rerun have unproved combinations (`yard/values/src/values/position/`,
  `conductor/drive/slot_wait.rs`, `check_repeat.rs`, `ci_repeat.rs`,
  `fix_ci.rs`). Trace the mixed forms and interruption boundaries; preserve
  the separate priorities, clock, retry and round counters.
- **R90–R92, R113/R114, R373/R372, R410–R412/R417:** Queued admission after
  stop/pause, activation completion during downtime, adoption rollback after a
  record race, and reconnect during deployment need their remaining
  interleavings checked (`service/gate/`, `activations.rs`,
  `conductor/adopt.rs`, `service/workers.rs`). Keep the existing fences,
  completion precedence, human head and restored reservations intact.
- **R386/R387, R413/R414, R390/R393, R419–R421:** The audit proposed
  additional proofs for pause after poll lock, revoked review receipts,
  post-migration rollback refusal and stale park/passkey writes
  (`service/mod.rs`, `service/workers.rs`, `service/deploy/rollback.rs`,
  `service/console/`). Check their existing fixtures before adding coverage;
  keep the admission, review, data-preservation and owner-authority fences.
- **R117, R118, R120–R123:** Plan finding routing, atomic question/split
  handling, PR adoption, gave-up retry, pin refusal and lane-session continuation
  need their graph and restart traces (`conductor/drive/plan_steps.rs`,
  `questions.rs`, `dispatch.rs`, `gave_up.rs`, `model_pin.rs`, `pick.rs`).
  Do not silently change authority, graph identity or retry budgets.
## Restart: remote writes and delivery

- **Restart 7, delivery evidence:** The at-least-once policy and thread
  replacement identity are documented (`yard/docs/design/console-api.md`),
  but a provider accepting a send whose reply or local acknowledgment is lost
  still needs a recovery fixture (`yard/src/push/sender.rs`,
  `yard/src/push/tests/restart.rs`). Check that replay follows that policy;
  visible duplicates are not established by a fake alone.
- **Restart 10:** A marked comment can be accepted before its response or
  receipt is saved (`yard/src/ports/github/live/reads.rs`, `port.rs`). A marker
  lookup cannot serialize an invisible in-flight create. Test delayed
  visibility and reconcile uncertain intent; visible duplicates are not
  established.
- **Restart 6, test notification:** Ordinary post and retry progress is durable,
  but a test request is still held in the in-memory hub (`yard/src/push.rs`,
  `yard/src/push/sender.rs`). Decide whether a restart-lost test request needs
  a durable obligation and implement that only if required; a retry after an
  uncertain send can also duplicate it.
- **Restart 5, automatic, selected and fix-debt CI reruns:** The automatic
  and selected-job paths (`yard/src/ports/github/live/port.rs`, `fix_runs.rs`)
  and the fix-debt path (`yard/src/conductor/drive/fix_cancel.rs`) adopt a
  visible advanced attempt, but an accepted rerun still in flight may not yet
  be visible. Exercise delayed attempt advancement and reconcile before a repeat
  if that can start another attempt; the live-attempt checks alone do not prove
  it cannot.
- **Filing issue and milestone:** `yard/src/sync.rs` and
  `yard/src/ports/github/live/reads.rs` look for a marker or title before
  creation. Test an accepted creation still invisible to the next read; if it
  permits duplicates, retain and reconcile uncertain intent.
- **APNs token restart:** `yard/src/push/sender.rs` starts a fresh token cache;
  `yard/src/push/apns.rs` uses a 40-minute in-process renewal clock. Test a
  restart inside the provider's renewal interval; if it causes refusal,
  recover issuance state rather than minting too soon.
- **Backup transfer and pruning:** `yard/src/service/backup_push.rs` sends
  files first, but the integrity of already-present destination files and a
  transfer child surviving daemon death while a later prune runs are not
  settled. Exercise interrupted transfer and pruning; protect publication or
  process-group cleanup if those cases can lose a restorable generation.
- **Installed deploy helper:** `yard/src/service/deploy/run.rs` and
  `yard/src/update_helper.rs` recover request identities, not necessarily each
  installed helper action. Exercise interrupted fetch, install/binary swap,
  keep and rollback in isolated helper directories, and repair any unsafe
  replay. Check continuity across deploy is separately tracked by t-2330.

## Restart: Git and local mutations

These are unproved interruption windows, not a license to discard a worktree.
Use process-death or lost-answer fixtures at the named boundary, then add the
smallest intent, validation or reconciliation needed if recovery fails.

- **Ticket and imported checkout creation:** Partial `git worktree add` or a
  stop between fetch and registration may strand creation
  (`yard/src/ports/git/live/plumbing.rs`, `port.rs`).
- **Relocation and saved-file restore:** Failures outside covered staging and
  index-reset windows, including interruption during individual file writes,
  may leave a save unapplied (`yard/src/ports/git/live/port.rs`, `plumbing.rs`).
- **Job edit and diagnosis commits:** A stop between a commit and its event, or
  during diagnosis-patch recovery, may confuse an existing commit with an
  empty change (`yard/src/ports/git/live/port.rs`,
  `yard/src/conductor/drive/run_job.rs`).
- **WIP snapshot:** Reconnect plus a newer save may race an older forced WIP
  push (`yard/src/ports/git/live/port.rs`, `yard/src/worker/calls.rs`); retain
  fencing and ensure an older replay cannot overwrite newer work.
- **Direct and split branch pushes:** An accepted push with a lost response,
  including an imported leased push or a rebuilt head, needs caller-level
  reconciliation (`yard/src/ports/git/live/plumbing.rs`, `bundle.rs`,
  `yard/src/conductor/drive/pr.rs`). A local branch CAS can also finish before
  its following record; test replay after the update.
- **Merge, generated paths and reset:** Additional git-subprocess kill points,
  interruption partway through generated-path checkout, and hard versus keep
  reset may leave a partial tree (`yard/src/ports/git/live/port.rs`,
  `plumbing.rs`). Verify recovery without discarding owner edits.
- **Approved parked push:** Test replay after an accepted push loses its answer
  (`yard/src/ports/git/live/port.rs`); reconcile against the approved head.
- **Bundles and worker clone:** A killed bundle creation can leave temporary
  artifacts; a partial bare-clone initialization can lack its origin
  (`yard/src/ports/git/live/bundle.rs`). Verify safe cleanup or completion.
- **Build-path cleanup:** Interruption of the delegated clearer needs a
  path-scoped recovery check (`yard/src/ports/git/live/port.rs`).
- **Edit-helper result and gate:** Test interrupted commit/bundle finish and
  gate replay (`yard/src/ports/git/live/jobs.rs`,
  `yard/src/activations/edit.rs`). Reconcile the result and avoid repeating a
  side-effecting gate if recovery cannot establish its outcome. Edit intent is
  now recorded before creating the checkout.
- **Review/verify stray cleanup:** The reset intent precedes reset/clean; a
  stop midway may leave the tree dirty without replaying cleanup
  (`yard/src/conductor/drive/strays.rs`, `yard/src/ports/git/live/strays.rs`).
  Test caller recovery; discard only the authorized review/verify strays.

## Restart: jobs, slots and tools

- **Reviewed launch and stop:** Drop the second-stage release reply and kill
  during descendant cleanup (`yard/src/worker/runner.rs`,
  `yard/src/ports/job_runner/live/launch.rs`). Reconcile the keyed launch and
  finish stops without bypassing receipt, nonce, token or tombstone checks.
- **Split-check archive:** A partially archived child may not recover on replay
  (`yard/src/ports/job_runner/live/launch.rs`). Test interrupted archive and
  finish or adopt the same child key.
- **Slot marker and expiry:** Interrupted process-group marker publication or
  expiry/reuse scheduling may impede orphan cleanup
  (`yard/src/ports/job_runner/slots.rs`). Test kill and reacquisition while
  retaining PID/start identity and ownership checks.
- **Slot source copy and copy-back:** Interrupted preparation or multi-file
  copy-back may leave incomplete work (`yard/src/cli/slot_run/copy.rs`). Test
  both boundaries and make partial results recoverable without overwriting
  unrelated edits.
- **Tool GC after reconnect:** The in-use version set may be incomplete after
  link loss (`yard/src/worker/tools.rs`). Test reconnect and cleanup together;
  retain every version still in use.
