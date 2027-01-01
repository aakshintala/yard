# One current state per ticket

Design for t-2648, answering P-17069.
Steps 1 to 3 and the history boundary are built, and step 5 but for the crate split (t-3390, t-3391, t-3392); the chief ratified the store migration of steps 1 to 3 (D-2657-1).
The rest is a proposal.
"As built" in section 3 says what the store keeps now.

Source read: `8555e63cb6f6b0f0725e91ee0f70f8cf89af541a`.

The local cost exception ledger is `yard/src/testing/history_cost.rs`.
No t-2607 timings or D-2435-1/D-2435-2 records are present in this checkout; their numeric measurements remain UNVERIFIED here.
D-2435-2's shared raw-history cache is compared below as the ticket describes it.
Do not claim a measured speedup from this design.

## 1. The kept value and its reader

The event log remains the durable record.
One store-owned projection is the only implementation of its interpretation.
Call it `TicketState` here (not the existing open/closed `TicketState` enum).
Names below describe a proposed API, not functions already implemented.

`Store::ticket_state(id)` reads a snapshot containing:

- A projection version and the last applied event sequence, including when the last event occurred and the maximum event time (these differ if clocks move).
- All event-derived `Facts`, preserving the semantics in `ticket_state/position/facts.rs`, `fold.rs` and `ticket_state/supersede.rs`: graph progress, heads and checks, diagnosis/proof, questions, review and verify progress, findings, placements, repairs, no-progress counters, approvals and closing intent.
  Extract the existing fold; do not write a second interpretation.
- The last meaningful record, latest closing record, open stop and its event sequence, reason, report, taker, topic, start and release condition; round, acknowledged/admitted round, limits reached and round-alert inputs.
  This replaces the event interpretation behind `parks` in t-2088, not its unrelated board writes or other work.
- Per-node run totals, completed/failed counts, active/latest run references, and the latest result and phase inputs used on ticket pages.
  All-time counts include earlier incarnations of a reopened ticket; graph-local progress resets exactly where the existing fold resets it.
  Keep both where required.
- Page summary inputs: latest head/PR references, effective event-derived tier, review/fix counts, close time and reason, park and phase summary, and event references needed to link to reports.
  Large reports and log text stay in their existing tables/files and are fetched only when requested.

Do not serialize the current `Facts` struct blindly into one ever-growing blob.
`pushed_all`, captures, findings, placements, commands and similar collections can grow with the record.
Keep scalar continuation state in one row per ticket and growing keyed members in projection child tables, indexed by ticket and their lookup/order key.
A single event changes only the affected members and counters.
Return scalar summaries separately from explicitly paged collections; the reducer may query a member by key, never load every member to apply an unrelated event, except the short collections named below.
Exact full `Facts` can be assembled for compatibility during migration, but is not the list-page API or the long-term fast path.
Refactoring such collections into incremental continuation state must preserve full-fold equivalence; it is part of implementation, not an assumption that today's collections are already bounded.
The preparatory transition in t-2662 provides `EventState::advance(&Event)`; `Facts::fold` applies it from empty and returns the contained facts, preserving their equality.
`EventState` retains those facts plus the park continuation.
The repeat event/count and same-head check/count are retained facts; the last park reason, its step and whether it was the close's own park are explicit continuation fields.
No event history is retained to resume.
Existing review supersede, fix and verify records remain continuation too.
The transition leaves the externally supplied review epoch unchanged, including on reopen.
Decoding still rejects malformed known events before transition; unknown names and legacy optional fields keep their existing interpretation.
That step stored nothing; t-2973 stores the state.

The persistence preparation in t-2971 adds `ticket_state::members`: point insert-once, replacement, removal and counter operations, plus ordinal-keyed append for collections where repeated values are meaningful.
Keyed members retain first-insertion order on replacement; removal and reinsertion append a new position.
Ordinals are explicit continuation, survive clearing and are validated on restore (duplicate keys/ordinals and an ordinal at or beyond the next ordinal are rejected).
Restoring generates no writes.
The in-memory keyed backend emits ordered child-row edits; a replacement contains only its key and new value, not the collection.
Materializing all members is an explicit read, not part of a point edit.
Vector adapters use the same finding-cause, evidence and first-raising-node operations in the existing fold.
Prefix tests compare growing keyed findings, duplicate pushes, captures, command passes and node totals with the full fold, in addition to the all-event transition corpus.
The stored state (t-2973) keeps its child rows through `ticket_state::position::kept`: it loads only the members an event can touch into `EventState`, advances that, and writes back the rows that changed.

Collections that would grow with every head are kept bounded or read by key.
A commit is published, and a role approves a head, once.
A command keeps one member a node and commit, with its count of passes.
A node keeps its newest placement, which is owed every review an older one is.
Plan verdicts are kept as runs of one verdict.
A read of where the ticket stands (schedulers, pages, the round alert) takes the commands and approvals keyed by the head and the pushed head alone and no published commit; the conductor's steps, which ask about older heads, read every member.
Plan verdicts, parks, retries, captures, repairs, reruns, check results and finding records are read whole.
Each gains a member only when a job, check or stop ends, never per event, and the walk of the graph uses them.
If one grows into the hundreds on a real ticket, key it then: the rows are derived, so that is a version raise and a rebuild.

The watch's rules read events, not this state: of each name they use the newest alone, plus what churn counts since the last green head, which is the merges of main, the CI and check failures and, once there are three, the heads between them.
A push or a PR observation before that costs a pass nothing.

### Standing is not all event state

A ticket's standing also depends on ticket fields, claims and their expiry, dependencies, holds, settings, current time and the PR observed at a boundary.
`Facts::review_epoch` explicitly comes from outside the fold.
Never persist it as evidence that a review gate still holds.
`ticket_state` reads authoritative non-event inputs in the same database read snapshot and the common domain selector derives standing, next step and rounds from those inputs and the projection.
Time-sensitive holds are evaluated at the supplied clock time; external PR state is an explicit input and is not fabricated from history.
Console standing remains the pre-PR-read standing it shows today.

Changes to labels, pipeline, tier or other shape inputs refresh any persisted round-alert/index fields in the same transaction.
Claims, blockers and holds are joined or evaluated, not copied into stale event facts.
Recheck review trust, authority, claim and merge guards in the existing write transaction.
This is one interpretation of events, not permission to cache away a guard.

### Reader inventory and destination

Paths in this table are under `yard/src/`.
A family includes its helper files; this is a migration inventory by consumer, not a count of text matches (many `events` methods in the tree are worker streams or board records).

| Current reader / family | What it actually needs | Destination |
|---|---|---|
| `dispatcher/{admits,builds,fit,fix_first,gone_close,hosts,launch,main_read,moves,passes,reserve,watch}.rs` | Standing, readiness, head/check/repair state, tier and round/stop inputs | State summary plus authoritative admission inputs; no event rows |
| `conductor/position.rs`, `drive.rs`, `pipeline_load.rs`, `supersede.rs` | Complete event facts and graph continuation | Shared projection/domain selector, not another fold |
| `conductor/drive/{steps,pick,pr,questions,repair,run_job,strays,verify_resume,checks,conditions,dispatch,dispatch_stop,close,merging,host_checks,overlap,amend,ci_ended,ci_excepted,ci_verdict,fix_cancel,fix_ci,gave_up,mac_only,model_pin,notes,context_full,diagnosis_test}.rs`, `conductor/adopt.rs` | Latest/active job, graph node, evidence, repair and review state; occasionally a specific past result | Built (t-3390, t-3391, t-3392): state or lookup by node/job/head/finding/sequence; report text by reference |
| `store/round_alerts.rs` | Round alert after every append and shape edit | Incremental state plus common round selector; no store-to-conductor fold |
| `store/{parks,stale_parks,stop_notice,park_until,park_offers}.rs`, `stale_parks/backup.rs` | Current stop and its lifetime, actor, topic and release | Open-stop projection; paged stop lifetimes for reports |
| `service/{live_lanes,hosts,pass,hold,tools,workers,authz}.rs`, `service/gate/gated.rs`, `service/server/commands.rs` | Standing and guarded command preconditions | Same state reader inside existing guard snapshot |
| `service/console/tickets.rs` summary/list and phase rendering; console topic ticket references | Facts, close time, last record, counts over node runs, stop and phase | Summary projection and paged node/phase members; never fold detail history to make a summary |
| `service/console.rs`, `console/topics.rs`, `console/topics/{show,recent,direct}.rs` | Ticket references and standing, or board/thread records | Ticket state for references; existing bounded board reads for board data |
| `cli/{tickets,park,stop,board}.rs`, `brief.rs`, `brief/{prompts,reminders,sweeps}.rs`, `store/brief_facts.rs` | Current state, stop, recent handoff/evidence and selected report text | State and typed evidence lookups; do not move folding to CLI or brief construction |
| `store/{claims,tickets,tickets/close,tickets/holds,merge_holds,merge_holds/until,review_trust,model_pins,overrides,tokens,workflow_edits,asked,owner_said,decision_life,decisions,verdicts,sends,split,filings,issue_sync,activations/wake}.rs` | Current preconditions or latest event of a named kind | State for preconditions; indexed typed latest/existence query for a named record |
| `store/{runs,reviews,handoffs,finding_causes,failure_groups,flakes,experiment,factory,commitments}.rs` | One run/review/result, keyed evidence, event-trigger matches | Typed keyed or name-filtered query; State only for current facts |
| `store/status_notes/{prep,failures,done}.rs`, `store/{rounds,pipeline_stats}.rs` | Selected historical outcomes, stop intervals and rates | SQL-filtered historical records; see section 7, not a current-state refold |
| `activations.rs`, `cli.rs` | Stop/activation context and command summaries | State for current facts; typed close/result record lookup for publication |
| `sync.rs` | Issue close/resolution publication | Built: name-filtered or latest-event queries; only records after the latest reopen decide whether closure is under way |
| `store/quota.rs` | Historical job/model usage evidence | Typed time/name-filtered historical query; no current-state fold |
| `store/slots.rs`, `sends.rs` | Event calls found in embedded test fixtures, not production history consumers | Keep test/reference access; do not invent a production migration |
| `worker/runner.rs` | Worker job event stream, not a ticket fold | Existing bounded worker stream, unchanged |
| `store/events.rs` including `append_held_at_start` | Atomic start preconditions and event persistence | Built (t-3391): the start callback gets the current ticket and that job's own start rows, never the history; private replay/append machinery is left |
| Ticket detail timeline in `service/console/tickets/detail.rs`, CLI event display, `export.rs` | History itself | Explicit sequence-cursor pages; streaming full export is allowed |
| `import.rs`, repair/rebuild tooling and fold-equivalence tests | History itself for reconstruction | Private validated replay/stream API, never a state-reader escape hatch |

### Readers intentionally retained by t-3083

Paths here are under `yard/store/src/store/`.
These remain full-history reads; moving them without changing their answers requires the state or callback changes stated below, which this ticket does not add.
The fallback in `lenient` and `kept_stop` is retained for an unreadable or not-yet-rebuilt projection, including direct commands against an older store.

- `workflow_edits.rs::workflow_snapshot`: the snapshot and its later race check compare the record and remote heads, and callers' guards still accept the full record; replacing that contract needs state for those checks.
- `owner_said.rs::record_owner_answer`: its caller-supplied transactional guard accepts the full record and question selection uses historical context; narrowing the callback changes its contract.
- `decisions.rs::record_answer`: its transactional callback and workflow snapshot check accept the full record; narrowing either changes the guard contract.
- `decisions.rs::place_ticket_ending_checks`: the legacy transactional callback is explicitly passed the full record; the kept-state variant is available to migrated callers.
- `decisions.rs::unpark_moving`: workflow snapshot, retry, ruling and round guards share the transaction's full record; replacing them needs their missing guard state and must not weaken the race check.
- `decisions.rs::unpark_with_ruling_rechecking`: the workflow snapshot and ruling, retry and round guards share the transaction's full record; replacing them needs their missing guard state and must not weaken the race check.
- `parks/moves.rs::move_ticket`: its atomic move combines placement and stop guards with work-save and reviewer ordering; the current projection does not retain the complete save continuation needed to preserve those choices.
- `stale_parks/backup.rs::last_by`: the taker's last record can have any event name and its caller supplies a predicate; replacing the full decode with a filtered query would change which malformed records cause an error and needs a different reader contract.
- `status_notes/failures.rs::running_section`: it finds the beginning of the current step by checking prior prefixes and reports failed rounds; current state does not retain that step-transition time or the full historical reasons.

The service lane, host, worker, pass, gate and command readers use the kept open stop and indexed placement or named-event queries; the authorization reader keeps the last meaningful record and checks named merge receipts.
CLI ticket summaries and guards use kept facts, kept stops and indexed evidence; the guards still run inside their write transactions.
Brief step and reminder summaries use kept facts or stops, and brief excerpts read only the requested sequence range or newest capped events.
A malformed or not-yet-rebuilt state retains the prior lenient fallback for summaries and settling.
`yard ticket show` uses the storage strict-facts reader, which falls back to a strict history fold only when kept state is not ready, so a direct command beside another version can still show the ticket; a malformed history remains an error.
The console's close request uses the same strict reader rather than folding the full history when kept state is ready.
The service's `hold.rs` and `tools.rs` history calls are test assertions, not readers.
The machine-deletion warning seeks only the newest save and failure records, preserving their sequence ordering without reading unrelated history.
The dispatcher still keeps its per-tick history cache: storage replay fallbacks such as `event_read::lenient_facts`, counted-state recovery, settling and adoption can still use it.
Both arbitrary `Store::history` and `Store::events` are now storage-private; reference tests use a test-support extension trait.
The conductor's event-reader re-export and whole-history wrapper are gone; callers use the storage readers directly.
The activation's unseen-event check seeks the latest sequence rather than loading a ticket's history.
The export's saved-head and open-stop lookups use indexed or kept records rather than unrelated ticket events.
The full `Facts::fold` and `position` conveniences compile only in the values crate's tests; other reference tests opt into storage test fixtures, and production replay is storage-owned.
The exact-file source guard and its allowed readers are listed below.
The separate write-history scope also retains histories inside transactions and must keep its existing guards.

The answer command's transaction still passes history to its store-level owner-answer machinery, which has its own guards and is in the named-event store migration; the command's own recheck uses the kept stop.
Placement's legacy public callback also remains available for other callers, while the CLI uses its transactional kept-state guard.
The explicit `yard events` history command and brief history excerpts show history rather than interpret current state.
Worker registration cleanup remains governed by worker.md and t-2092.

During implementation, classify every remaining production call of `Store::events`, `Store::history`, conductor `events`, `Facts::fold`, `Event::from_row`, and direct SQL over ticket events against these destinations.
A named-event lookup is not a license to replay those events into state; if its answer is current state, add that fact to the projection instead.
The past-stop interval and park-move reports read sequence-ordered, SQL-filtered pages of stop and move records, including records before the reporting window where needed to preserve repeat and reason attribution.
Split, whole and question-node checks use named-record lookups, ticket text revisions and hold-pass guards read only their named evidence, and stop triggers seek or page the named events after their recorded baseline.
Workflow held-push question reuse, withdrawal and approval read only the named push and release records, within their existing guards.
Plan-review, model-pin, override and manual-split park checks seek the latest park and release by name without replaying stops.
Decision question text uses the immediate next event and the named park or release at its decision boundary.
Flake evidence, close evidence and model-move reports use indexed named records, while pipeline figures, ruling-round figures and round-model reports read SQL-filtered pages.
Finding-cause correction and owner retraction read kept facts, with the existing lenient fallback for unreadable state.
These reports do not load unrelated ticket events; their output and treatment of repeated stops, closes and spend stops remain unchanged.
Retain non-ticket event streams unchanged.
The table sets the destination even where a helper mixes several categories today.

## 2. Storage decision

Recommend a durable projection row per ticket plus keyed child rows, written in the **same SQLite transaction** as each event.
The store owns the reducer invocation.
Both append entry points and indirect events from commitments, parks, merges and imports must pass through it.
Apply the inserted, normalized payload exactly once before after-append consumers read the state.
Nested appends see the previous append's projected state in that transaction.
A failure rolls back events, projection, alerts and other side effects together.
An outer rollback or savepoint rollback cannot leave an in-memory newer state.

| Choice | Restart / rebuild | Rollback | Direct-store commands and several stores | Memory and recurring cost |
|---|---|---|---|---|
| Durable projection (recommended) | Normal start reads rows; version change performs validated replay | SQLite atomicity, including caller transactions | All connections see their own transaction's consistent state; no invalidation bus | Bounded requested summaries in memory; child rows on disk; incremental writes |
| `yardd` memory filled at start | Must replay every ticket at every restart; startup grows with history | Must stage updates and undo/avoid publishing on every rollback | Direct-store readers need RPC or a second fold; several connections need commit notification and snapshot coordination | All loaded state remains resident or eviction causes replay; duplicates between processes |
| D-2435-2 shared cache of raw histories | Cold start still replays; cache must fill again | Uncommitted tails must never escape; current cache already avoids retaining transaction reads | Cache needs database identity, connection snapshot and invalidation rules; CLI remains cold | Holds full payloads and still refolds them; eviction makes expensive work recur |

`Store::history` already reads only tails while histories are kept, but only the dispatcher's store enables it and drops it each tick.
Sharing that cache is a fallback if implementation is delayed, not completion of this design: it does not fix append-time round-alert folds, full-fold CPU, memory growth or direct-store reads.
Do not build both a new global history cache and this projection.
Keep event indexes for actual history queries.

## 3. Correctness, malformed records and upgrades

Define `P(v, prefix)` as the projected event state at reducer version `v`.
For every event prefix, its scalar facts and keyed members must equal the existing full fold's event-derived facts, and stop/round/page fields must equal their reference readers.
`review_epoch` and other live inputs are compared separately, never mistaken for folded state.
Factor one pure transition out of the old fold, retaining its preparatory/finalization rules as explicit continuation fields.
Merely calling `Facts::fold([new_event])` is incorrect.

Implementation proof, at the fastest layer:

1. Extend existing fold fixtures with prefix-by-prefix projection comparisons for every event variant, unknown names, old optional payloads, reopen, placement, superseded review, fix/verify, stop/release, close and time moving backwards.
   Mixed generated sequences supplement known literal cases.
2. Public store tests compare state after each append and multi-event append; test nested appends, failed guards, outer/savepoint rollback, reopen, two connections and close/reopen of the database.
   These prevent lost state, false readiness and jobs proceeding past a stop.
3. Keep independent known-good expectations for rounds, page counts and safety guards: using the same transition in replay and append alone cannot detect a shared semantic error.
   Retain existing full-history reference readers only in test/rebuild modules.
4. Retain dispatcher and every-GET history-axis cost tests.
   Ten times one ticket's events with the same returned state/page adds no event rows and stays within their existing SQL bounds.
   Also measure append at both sizes to catch a hidden full fold, whole-blob rewrite or collection copy.
   Test growing node-run counts specifically: a larger index alone cannot fix a count computed by loading all runs.

The event log is still validated strictly for state and brakes.
Preserve the current `BadEvent` diagnostic naming ticket, sequence and event name; a recognized old malformed payload must not become `Other`, be skipped, or be hidden by a valid-looking projection.
Unknown names retain the parser's existing forward-compatible semantics.
The current round-alert and console readers tolerate some bad payloads; that is not permission to weaken strict state reads.
Timeline/export can show raw records for diagnosis without presenting an invalid ticket as ready.

A rebuild records a ticket with a malformed known event as unreadable, naming the offending ticket, sequence and event name.
Every state read of that ticket returns today's `BadEvent`; it must not look ready.
This does not abort the rebuild or prevent `yardd` from starting and serving other tickets.

Use an explicit reducer/schema version, bumped for any semantic fold change, including stop and page-summary interpretation.
When the kept version differs from the build's, newer or older, `yardd` rebuilds at start under the `migrating` marker (worker.md section 9a).
Under an exclusive migration/rebuild write transaction, stream all tickets' events in sequence (including closed tickets), build replacement projection rows and indexes, mark unreadable tickets, then switch the version and commit.
A direct command never rebuilds: on either version mismatch it refuses state access and says to start `yardd`.
Normal reads never repair or write state.
This lets an older build rebuild derived state when going back a build.
A same-version restart does not replay histories.
Version 2 rebuilds version 1's kept last records after `notice.sent` became an annotation, so a notice cannot hide an open park (t-3203).
Version 3 adds the head a merge repair started from and the jobs of first and second reviews (t-3392).
The migration only adds tables and indexes; the event log is never changed.
Document and test restore/downgrade before shipping the migration.

### As built (t-2973)

- Tables, the savepoint around each update, the version, direct commands and the `yard state` commands: contracts.md, Migrations.
  The deploy's check of a filled state: worker.md, section 9a.
- `Store::kept` and `Store::facts` are the strict reads: they give `BadEvent` for an unreadable ticket, and refuse a state that is of another version, marked for rebuild or behind the events.
  `Store::lenient` never fails on a ticket: it falls back to the events it can read.
  Claims, holds, dependencies, settings and `review_epoch` are read live, never kept.
- The dispatcher, the console's ticket, thread and phase readers, parks, round alerts and the conductor's drive read it.
  Section 1's readers of step 4 still load the history.
- The conductor chooses work from the kept state (t-3390): its position, the pipeline load check, the job picks, retry chains, build baselines, overlap waits and the checks for missing CI.
  A fact the state does not hold is a read of the few event names it turns on, or of the newest row of each; such rows are never folded.
  It reads `Store::counted_state`: the kept state without the reviews and verifies that review trust leaves out.
- A guarded write of the conductor checks what is true now, inside the transaction that writes (t-3391).
  Its callback is handed no history: it reads the kept state, a live table, or the rows of one key there.
  - A job start reads the ticket, the dispatch stops and that job's own starts (`Store::job_starts`), under the claim.
  - A park reads the kept state again, under the claim.
  - The review post and the merge read the review trust counter again beside their record.
    `ReviewGate` orders them against a `trust-on` in the same process; this read also stops them for one written by another process.
    The pass then records `review.pass_fenced` and waits.
  - The merge also reads the claim, blockers, holds and placement there, as before.
    The post asks for no claim, as before: a pass that lost its claim ends at its merge lock or its merge.
  - An adoption is refused when the ticket has any event newer than the state it was checked against.
  The kept state holds those too, so a ticket with one left out has a second state, in `ticket_counted_state` and `ticket_counted_members`; a ticket without that row has none left out.
  The append that writes a review that does not count starts the second state as a copy, and each later append brings both forward.
  The history is folded again, in the write and not in a read, when an earlier review stops or starts to count: at a `review.asked_again`, a receipt that comes after its review, and `yard review trust-on`.
  Fill, rebuild and `yard state check` cover the second state with the first.
  So a choice of work reads no review row, however many the ticket has.
  Only a ticket whose state awaits a rebuild or holds an event that does not parse still folds its counted history.
- The conductor finds past evidence by its key (t-3392): a verdict or flake by its head, a fix, stop or saved copy by its job, a review by its id, a verify by a finding it kept open.
  `Store::events_keyed` and `Store::newest_keyed` return the rows of one key; where only "is there one" matters, the store answers it and returns no row.
  Each key (`EventKey`: job, after-job, head, commit, review) has its own index on that field of the payload, so a lookup is one seek for each event name and steps over none of the ticket's other events; a new key needs its own index, in a migration.
  Whether a test failed before on a head, or its build did, is asked over that head's verdicts inside the store, so repeated CI attempts on one head add no row to a pass; SQLite steps over that head's attempts only.
  The earlier CI fix rounds are read as their handoffs (`Store::fix_ci_handoffs`), not as the events that ended them.
  What turns on the order or the whole set of one kind of event is still read by its name, and those rows grow with that kind: the retries since an unpark, the review sessions a verify resumes, the second review's job before a merge, the host checks lost or failed, the overlap and queue clocks, and the CI runs cancelled for a fix.
  Which verifies kept a finding open is asked with the review trust rule inside the query (`Store::verifies_keeping`).
  When retained state is unavailable or unreadable, the compatibility readers in `store/event_read.rs` replay the record in storage; `store/ticket_state.rs` also has a lenient recovery fallback.
  Historical storage decisions and status notes use the same storage replay transition, without moving their reads outside their existing transactions.
- The open stop is kept apart (t-3081), in `ticket_stops`: its event, reason, and the stop that began its run of that reason.
  Insert triggers on the events keep it, so every append and rollback covers it, an unreadable ticket has it too, direct commands read the same rows, and it has no version to raise.
  `Store::kept_stop` reads it.
  The stopped-ticket list, `yard status prep`'s waits, `--until`, park bundles, the imported and owner-stop checks and the factory's parked lines use it, or a name-filtered read where they need a record beside the stop.
- To time a fill, from `yard/`, on a copy of a store file with `yardd` not using that copy.
  The test migrates and fills the copy, and prints the fill's time, the process's peak memory and the time of a check:

  ```sh
  YARD_FILL_STORE=<copy of the store file> cargo test --release --lib -- \
    --ignored --nocapture --exact store::ticket_state::tests::time_a_fill
  ```

  `seed_a_store_of_live_size`, in the same module, writes a new store to time.
  On its 190,578 events, 2,624 tickets and 36 MB of payload, a release build on the box filled in 1.3 s with a peak of 46 MB, and checked in 1.4 s.

## 4. Boundary and enforcement

Public store reads are `ticket_state`, small batch summaries, typed keyed lookups and `event_page(ticket, after/before, limit, names)`.
Filters and limits run in SQL.
History export streams cursor pages.
Arbitrary `events(id)` and `history(id)` become private to replay/storage; delete conductor wrappers.
`Facts::fold` becomes test/rebuild-only.
Append APIs remain guarded as today; no public caller may write projection rows independently.

Add a repo check with a closed, reviewed allowlist for event-table SQL, full-history access and fold/parser imports.
Permit only storage append, validated rebuild, typed event query implementation, paged timeline/export and reference tests.
Ban those APIs/imports and direct event SQL elsewhere; a new reader must use the store query surface.
Test the check with forbidden examples (including renamed imports and direct SQL), and keep runtime history-cost checks to catch indirect reads the source check cannot prove.
The allowlist gives exact files and purposes, not whole service or conductor directories.
Narrow Rust visibility and the crate dependency graph are the primary boundary; a text scan alone is not an architectural proof.

## 5. The split and who owns interpretation

The ticket names `crates.md` and t-2632, but `yard/docs/design/crates.md` is absent at the source commit above.
Thus exact crate names and t-2632's agreed dependency graph are OPEN; do not invent a claim that the split has landed.
Required placement, whatever its final names:

- A lower-level ticket-domain piece owns typed events, event-derived facts, transition/replay, graph/round selection and stop interpretation.
  It uses domain values, not `Store`, service, dispatcher or conductor job execution.
- The persistence piece depends on that domain piece, supplies transactional queries and persists the projection.
  Move shared enums such as review kinds and causes down if needed; do not leave a reverse domain-to-store edge.
- The conductor, dispatcher, console and CLI depend on the state query port and domain selector.
  The conductor executes work; it no longer owns facts.

t-2661 extracts the existing full-history interpretation into the internal `src/ticket_state/` module, below both store and conductor.
It owns typed events, shared values, facts, supersede rules and the pure pipeline/round selector.
The conductor re-exports its existing interfaces; the store's round-alert reader imports the lower module directly.
The ticket-to-shape adapter remains in the store.
No transition, stored state or migration is introduced by this slice.
Align names and update `crates.md` in the split PR once its owning design exists; do not depend on a speculative crate name.

## 6. Cost-first moves and gates

First, land the event interpretation extraction (t-2661) in its own PR, then the one-event transition and prefix-equivalence proof (t-2662) in its own PR, also ahead of migration.
t-2662 retains the prior full fold only in tests; unit-test folds compare every prefix of a history's first 200 events, then only the whole history, because the reference replays it all each time.
The all-event corpus and the legacy rows whose clocks move backwards must stay within 200 events, so every prefix of them is compared.
Preserve independent round and guard literals, strict malformed-event errors and the outside `review_epoch` input.
These preparatory changes add no tables or stored values, and callers still load the history.

The ledger shows per-ticket event growth for dispatcher ticks and `/api/system`, `/api/status`, `/api/tickets`, `/api/tickets/{id}` and `/api/topics/{id}`.
Those are the first cutover, not a CLI-only pilot.
The first migration PR must deliver the transactionally maintained summary, node-run totals, round-alert update and these reader cutovers together with bounded detail history.
It fixes the measured t-2435/t-2613 work and the per-pass repeated-state problem absorbed from t-2338, rather than adding an unused projection.

The migration must carry all four safeguards from section 3: malformed tickets are kept as unreadable with the offending event and every state read returns `BadEvent`, without aborting the rebuild or startup; either direction of version mismatch causes a `yardd` startup rebuild, while direct commands refuse and say to start `yardd`; rebuild runs under worker.md section 9a's `migrating` marker; and the migration adds only tables and indexes, never changes the event log.
Move stops, commands and briefs before the remaining conductor passes.

No local t-2607 numeric ranking was found.
Before implementation, read its figures if available and put baseline SQL steps, loaded event rows, append cost and memory in the PR; use them to order the remaining readers.
The known repeated full-history paths above take priority without waiting for missing figures.
The chief's agreement to the migration is D-2657-1.
Extraction and cutovers can all be internal modules before t-2632; the physical split follows its separately agreed plan.

## 7. Across-ticket work is separate

A projection removes a refold of one ticket; it does not make a scan of all tickets or jobs bounded.
t-2434 (closed-ticket scheduling scans), t-2436 (ended-job scans), t-2614 (activity name filtering) and t-2616 (other history scans) keep their own scopes and cost exceptions.

System lane/running/merging rows use these per-ticket summaries, but global System totals still need their own maintained totals or bounded SQL under those tickets.
Reports over periods, rates, percentile park durations and model/cause breakdowns need historical intervals/results and time indexes; today's state cannot replace them.
Keep their existing behaviour until their own fixes, using typed SQL-filtered queries instead of public full-history reads when the boundary closes.
No global total is added here.
Per-ticket node-run totals are explicitly included because t-2613's page returns them; future global totals may aggregate those only where the metric's definition matches, with separate equivalence and cost proof.
Do not conflate making a scan's input smaller with eliminating that scan.

## Tickets to file, in order

Steps 1 to 3 are built, and step 5 but for the crate split.
The others are proposed tickets, not filed ids.

1. **Extract existing ticket event interpretation (t-2661).**
   Move the full fold, event-derived facts, shared values, supersede and round selection below store and conductor.
   Keep callers and independent expectations working without changing behavior or storing new state.
2. **Fold one event at a time (t-2662).**
   `EventState::advance` retains explicit continuation fields, with each unit-test history prefix checked against the prior test-only full fold and an all-event/legacy/backwards-clock corpus.
   Full-history callers remain; no migration or stored state is added.
   This is its own PR before migration.
3. **Keep ticket state atomically; fix the measured dispatcher and console event-history costs (t-2973).**
   Version and rebuild the projection with section 3's four safeguards, maintain stop/round/page/node-run summary, migrate the cost-ledger routes and dispatcher consumers above, page detail history, retarget then remove the absorbed ledger exceptions, and prove rollback, restart, multi-connection and history-cost behaviour.
   Precedes the crate split.
4. **Move stops, commands, briefs and remaining named-event readers.**
   Finish t-2088's stop interpretation only; migrate the inventory's remaining current-state and typed-evidence readers, keeping report semantics and direct-store compatibility.
   Comes before remaining conductor passes and can precede the physical split.
5. **Move remaining conductor passes and guarded writes to the state port.**
   Include atomic job start, review/merge trust rechecks, repair/evidence and graph-member lookups; preserve all safety guards.
   Complete the domain/store dependency cut with t-2632.
   Can start internally before the physical split.
   Built (t-3390): the readers that choose work, as section 3 says.
   Built (t-3391): atomic job start (`append_held_at_start`), the guarded writes in `drive/{conditions,close,mac_only,repair,pr,amend,dispatch}.rs`, and `conductor/adopt.rs`.
   Built (t-3392): the job recovery, check, review, CI fix, diagnosis and note readers in `drive/`, including the head an interrupted merge repair started from (`drive/repair.rs`).
   Left: the domain/store dependency cut.
6. **Close the history boundary (t-2660).**
   Built: full-history/fold APIs are private or test-only, the exact-file source guard and allowed sites are listed below, and compatibility recovery keeps the pass history cache.
   Across-ticket defects keep their existing tickets; physical crate visibility can strengthen the boundary when t-2632 lands.


## Current exact history-access allowances

The source guard reads this closed list; each row grants only the named kind to the exact file.
SQL entries retain existing indexed queries and across-ticket work, which has its own tickets; reference-test entries are not production reader APIs.
History fixtures and the reference fold are for tests, while storage recovery and transactional guards keep their compatibility replay.
The dispatcher cache remains because storage recovery can replay histories during a tick, and write-history scopes preserve transactional guards.
The check is a source guard, not a parser or a replacement for Rust visibility.

<!-- ticket-history-allowlist -->
sql | yard/src/pages/fill_tests.rs | Seed a merge event for live-page figure assertions
sql | yard/store/src/store/host_hours.rs | Indexed close and placement times for host capacity estimates
sql | yard/store/src/store/report_figures/tests.rs | Seed merge events for report figure assertions
sql | yard/store/src/store/search/figures.rs | Across-ticket first-merge figure query
history | yard/src/cli/execute.rs | Explicit ticket event history command
history | yard/src/brief/prompts.rs | Park history excerpt after the session cursor
sql | yard/store/src/store/migrations/0000_baseline.sql | Baseline schema and historical projection triggers
sql | yard/store/src/store/migrations/202612301300_ticket_stops.sql | Open stop projection migration
sql | yard/store/src/store/migrations/202612302000_closed_order.sql | Closed ticket order migration
sql | yard/store/src/store/migrations/202612312100_counted_state.sql | Counted ticket state migration
sql | yard/store/src/store/migrations/202701010340_tick_candidates.sql | Check worktrees left and sync marks projection migration
sql | yard/store/src/store/testdata/pre_squash_schema.sql | Historical schema fixture
history | yard/store/src/store/parks/moves.rs | Transactional placement and stop guards
history | yard/store/src/store/stale_parks/backup.rs | Historical taker predicate
history | yard/store/src/store/status_notes/failures.rs | Historical failure and step timing reports
history | yard/store/src/store/ticket_state.rs | Lenient projection recovery
history | yard/store/src/store/workflow_edits.rs | Transactional workflow snapshot guards
history | yard/tests/restarts/pass.rs | Reference history assertions in tests
fixture | yard/src/activations/tests/mod.rs | Reference history or fold fixture in tests
history | yard/src/activations/tests/starts.rs | Reference history assertions in tests
history | yard/src/brief/tests/mod.rs | Reference history assertions in tests
fixture | yard/src/brief/tests/mod.rs | Reference history or fold fixture in tests
history | yard/src/cli/tests/cards.rs | Reference history assertions in tests
sql | yard/src/cli/tests/environment_evidence.rs | Reference test SQL
history | yard/src/cli/tests/environment_evidence.rs | Reference history assertions in tests
history | yard/src/cli/tests/external.rs | Reference history assertions in tests
history | yard/src/cli/tests/finding_cause.rs | Reference history assertions in tests
history | yard/src/cli/tests/model_move.rs | Reference history assertions in tests
history | yard/src/cli/tests/parks.rs | Reference history assertions in tests
history | yard/src/cli/tests/plan.rs | Reference history assertions in tests
history | yard/src/cli/tests/plan_review.rs | Reference history assertions in tests
history | yard/src/cli/tests/red_main_verify.rs | Reference history assertions in tests
history | yard/src/cli/tests/ruling_reason.rs | Reference history assertions in tests
fixture | yard/src/cli/tests/ruling_reason.rs | Reference history or fold fixture in tests
history | yard/src/cli/tests/spec_gap_ruling.rs | Reference history assertions in tests
history | yard/src/cli/tests/split_answer.rs | Reference history assertions in tests
history | yard/src/cli/tests/tickets.rs | Reference history assertions in tests
history | yard/src/cli/tests.rs | Reference history assertions in tests
fixture | yard/src/cli/tests.rs | Reference history or fold fixture in tests
history | yard/src/conductor/drive/tests.rs | Reference history assertions in tests
fixture | yard/src/conductor/drive/tests.rs | Reference history or fold fixture in tests
fixture | yard/src/conductor/pipeline_load/yard.rs | Reference history or fold fixture in tests
history | yard/src/conductor/pipeline_load.rs | Reference history assertions in tests
fixture | yard/src/conductor/pipeline_load.rs | Reference history or fold fixture in tests
history | yard/src/dispatcher/tests/bad_events.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/builds.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/check_sweep.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/ci_released.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/error_counts.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/fix_first.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/gone_close.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/history_cost.rs | Reference history assertions in tests
fixture | yard/src/dispatcher/tests/history_cost.rs | Reference history or fold fixture in tests
history | yard/src/dispatcher/tests/host_fit.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/lane_wait_moves.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/limits.rs | Reference history assertions in tests
sql | yard/src/dispatcher/tests/live_size.rs | Reference test SQL
sql | yard/src/dispatcher/tests/tick_measure.rs | Seed a live-size store for the manual tick measurement
history | yard/src/dispatcher/tests/live_size.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/main_read.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/open_prs.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/own_work.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/panics.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/quota.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests/tick_timing.rs | Reference history assertions in tests
history | yard/src/dispatcher/tests.rs | Reference history assertions in tests
fixture | yard/src/dispatcher/tests.rs | Reference history or fold fixture in tests
history | yard/src/export/tests.rs | Reference history assertions in tests
fixture | yard/src/export/tests.rs | Reference history or fold fixture in tests
history | yard/src/import.rs | Reference history assertions in tests
fixture | yard/src/import.rs | Reference history or fold fixture in tests
history | yard/src/ports/job_runner/live/tests/stale_lock.rs | Reference history assertions in tests
fixture | yard/src/ports/job_runner/live/tests/stale_lock.rs | Reference history or fold fixture in tests
history | yard/src/sends.rs | Reference history assertions in tests
fixture | yard/src/sends.rs | Reference history or fold fixture in tests
history | yard/src/service/check_machines/tests.rs | Reference history assertions in tests
fixture | yard/src/service/check_machines/tests.rs | Reference history or fold fixture in tests
history | yard/src/service/console/tests/close.rs | Reference history assertions in tests
history | yard/src/service/console/tests/command.rs | Reference history assertions in tests
history | yard/src/service/console/tests/comments.rs | Reference history assertions in tests
fixture | yard/src/service/console/tests/cost.rs | Reference history or fold fixture in tests
history | yard/src/service/console/tests/parks.rs | Reference history assertions in tests
history | yard/src/service/console/tests/refs.rs | Reference history assertions in tests
sql | yard/src/service/console/tests/reports.rs | Reference test SQL
history | yard/src/service/console/tests/system.rs | Reference history assertions in tests
history | yard/src/service/console/tests/ticket_edit.rs | Reference history assertions in tests
history | yard/src/service/console/tests/tickets.rs | Reference history assertions in tests
history | yard/src/service/console/tests/writes.rs | Reference history assertions in tests
fixture | yard/src/service/console/tests.rs | Reference history or fold fixture in tests
fixture | yard/src/service/console/tickets/words.rs | Reference history or fold fixture in tests
sql | yard/src/service/console/topics/history_cost_tests.rs | Reference test SQL
history | yard/src/service/console/topics/tests.rs | Reference history assertions in tests
fixture | yard/src/service/console/topics/tests.rs | Reference history or fold fixture in tests
history | yard/src/service/gate/tests/jobs.rs | Reference history assertions in tests
fixture | yard/src/service/gate/tests.rs | Reference history or fold fixture in tests
history | yard/src/service/hold.rs | Reference history assertions in tests
fixture | yard/src/service/hold.rs | Reference history or fold fixture in tests
fixture | yard/src/service/roles_d.rs | Reference history or fold fixture in tests
sql | yard/src/service/server/deploy_start_tests.rs | Reference test SQL
history | yard/src/service/server/deploy_tests.rs | Reference history assertions in tests
history | yard/src/service/server/merge_hold_until_tests.rs | Reference history assertions in tests
history | yard/src/service/server/own_stop_tests.rs | Reference history assertions in tests
history | yard/src/service/server/park_until_tests.rs | Reference history assertions in tests
history | yard/src/service/server/stop_slot_tests.rs | Reference history assertions in tests
history | yard/src/service/server/tests.rs | Reference history assertions in tests
fixture | yard/src/service/server.rs | Reference history or fold fixture in tests
history | yard/src/service/slot/tests/expire.rs | Reference history assertions in tests
fixture | yard/src/service/slot/tests/mod.rs | Reference history or fold fixture in tests
history | yard/src/service/slot/tests/restart.rs | Reference history assertions in tests
history | yard/src/service/tools.rs | Reference history assertions in tests
fixture | yard/src/service/tools.rs | Reference history or fold fixture in tests
history | yard/src/service/workers/tests.rs | Reference history assertions in tests
fixture | yard/src/service/workers/tests.rs | Reference history or fold fixture in tests
history | yard/src/store_integration/commitments.rs | Reference history assertions in tests
fixture | yard/src/store_integration/commitments.rs | Reference history or fold fixture in tests
history | yard/src/store_integration/configured_opening.rs | Reference history assertions in tests
fixture | yard/src/store_integration/configured_opening.rs | Reference history or fold fixture in tests
history | yard/src/store_integration/merge_holds.rs | Reference history assertions in tests
fixture | yard/src/store_integration/merge_holds.rs | Reference history or fold fixture in tests
history | yard/src/store_integration/park_until.rs | Reference history assertions in tests
fixture | yard/src/store_integration/park_until.rs | Reference history or fold fixture in tests
history | yard/src/store_integration/sends.rs | Reference history assertions in tests
fixture | yard/src/store_integration/sends.rs | Reference history or fold fixture in tests
history | yard/src/store_integration/tokens.rs | Reference history assertions in tests
fixture | yard/src/store_integration/tokens.rs | Reference history or fold fixture in tests
history | yard/src/sync/close_issue_tests.rs | Reference history assertions in tests
fixture | yard/src/sync/close_issue_tests.rs | Reference history or fold fixture in tests
history | yard/src/sync/tests.rs | Reference history assertions in tests
fixture | yard/src/sync/tests.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/check_repair.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/ci_merge.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/diagnose.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/empty_surveyor.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/failed_first.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/fix_cancel.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/fix_ci.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/gap_ruling.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/group.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/orders.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/pipeline.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/placed_fix.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/plan_placed.rs | Reference history or fold fixture in tests
history | yard/src/ticket_state/position/tests/rounds.rs | Reference history assertions in tests
fixture | yard/src/ticket_state/position/tests/rounds.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests/surveyor.rs | Reference history or fold fixture in tests
fixture | yard/src/ticket_state/position/tests.rs | Reference history or fold fixture in tests
history | yard/src/worker/tests/park_bundle.rs | Reference history assertions in tests
history | yard/src/worker/tests.rs | Reference history assertions in tests
fixture | yard/src/worker/tests.rs | Reference history or fold fixture in tests
sql | yard/store/src/store/activations/end.rs | Existing end storage query or its reference tests
sql | yard/store/src/store/activations/wake.rs | Existing wake storage query or its reference tests
history | yard/store/src/store/alerts/current/tests.rs | Reference history assertions in tests
sql | yard/store/src/store/alerts/current.rs | Existing current storage query or its reference tests
sql | yard/store/src/store/alerts/presence.rs | Existing presence storage query or its reference tests
sql | yard/store/src/store/asked.rs | Existing asked storage query or its reference tests
sql | yard/store/src/store/board_search.rs | Existing board_search storage query or its reference tests
sql | yard/store/src/store/brief_facts.rs | Existing brief_facts storage query or its reference tests
sql | yard/store/src/store/builds/cache.rs | Existing cache storage query or its reference tests
sql | yard/store/src/store/builds/tests.rs | Reference test SQL
sql | yard/store/src/store/builds.rs | Existing builds storage query or its reference tests
history | yard/store/src/store/check_machines/tests.rs | Reference history assertions in tests
sql | yard/store/src/store/check_machines.rs | Existing check_machines storage query or its reference tests
sql | yard/store/src/store/claims.rs | Existing claims storage query or its reference tests
sql | yard/store/src/store/close_now.rs | Existing close_now storage query or its reference tests
sql | yard/store/src/store/commitments/count.rs | Existing count storage query or its reference tests
sql | yard/store/src/store/commitments/shipped.rs | Existing shipped storage query or its reference tests
history | yard/store/src/store/decision_life.rs | Reference history assertions in tests
sql | yard/store/src/store/decisions.rs | Existing decisions storage query or its reference tests
history | yard/store/src/store/decisions.rs | Transactional decision guards and reference tests
sql | yard/store/src/store/descriptions.rs | Existing descriptions storage query or its reference tests
history | yard/store/src/store/event_read.rs | Storage replay and compatibility recovery
sql | yard/store/src/store/events.rs | Existing events storage query or its reference tests
history | yard/store/src/store/events.rs | Storage history implementation and its tests
sql | yard/store/src/store/experiment.rs | Existing experiment storage query or its reference tests
history | yard/store/src/store/experiment.rs | Reference history assertions in tests
sql | yard/store/src/store/fact_triggers.rs | Existing fact_triggers storage query or its reference tests
sql | yard/store/src/store/factory.rs | Existing factory storage query or its reference tests
sql | yard/store/src/store/failure_groups.rs | Existing failure_groups storage query or its reference tests
history | yard/store/src/store/failure_groups.rs | Reference history assertions in tests
sql | yard/store/src/store/filings.rs | Existing filings storage query or its reference tests
history | yard/store/src/store/filings.rs | Reference history assertions in tests
history | yard/store/src/store/finding_causes.rs | Reference history assertions in tests
sql | yard/store/src/store/flakes.rs | Existing flakes storage query or its reference tests
sql | yard/store/src/store/handoffs.rs | Existing handoffs storage query or its reference tests
history | yard/store/src/store/handoffs.rs | Reference history assertions in tests
sql | yard/store/src/store/host_placement.rs | Existing host_placement storage query or its reference tests
sql | yard/store/src/store/improve.rs | Existing improve storage query or its reference tests
sql | yard/store/src/store/journal.rs | Existing journal storage query or its reference tests
sql | yard/store/src/store/lessons.rs | Existing lessons storage query or its reference tests
sql | yard/store/src/store/main_fixes.rs | Existing main_fixes storage query or its reference tests
sql | yard/store/src/store/merge_holds/until.rs | Existing until storage query or its reference tests
history | yard/store/src/store/merge_holds/until.rs | Reference history assertions in tests
sql | yard/store/src/store/merge_holds.rs | Existing merge_holds storage query or its reference tests
history | yard/store/src/store/merge_holds.rs | Reference history assertions in tests
sql | yard/store/src/store/model_pins.rs | Existing model_pins storage query or its reference tests
history | yard/store/src/store/overrides.rs | Reference history assertions in tests
sql | yard/store/src/store/owner_said.rs | Existing owner_said storage query or its reference tests
history | yard/store/src/store/owner_said.rs | Transactional answer guard and reference tests
history | yard/store/src/store/park_until/tests.rs | Reference history assertions in tests
sql | yard/store/src/store/park_until.rs | Existing park_until storage query or its reference tests
sql | yard/store/src/store/park_waits.rs | Existing park_waits storage query or its reference tests
sql | yard/store/src/store/parks/moves.rs | Existing moves storage query or its reference tests
history | yard/store/src/store/parks/tests.rs | Reference history assertions in tests
fixture | yard/store/src/store/parks/tests.rs | Reference history or fold fixture in tests
sql | yard/store/src/store/parks.rs | Existing parks storage query or its reference tests
sql | yard/store/src/store/pipeline_stats.rs | Existing pipeline_stats storage query or its reference tests
history | yard/store/src/store/posts/thread_tests.rs | Reference history assertions in tests
sql | yard/store/src/store/posts/topics.rs | Existing topics storage query or its reference tests
sql | yard/store/src/store/quota.rs | Existing quota storage query or its reference tests
sql | yard/store/src/store/reach.rs | Existing reach storage query or its reference tests
sql | yard/store/src/store/receipts.rs | Existing receipts storage query or its reference tests
sql | yard/store/src/store/report_figures.rs | Existing report_figures storage query or its reference tests
sql | yard/store/src/store/review_trust.rs | Existing review_trust storage query or its reference tests
history | yard/store/src/store/review_trust.rs | Reference history assertions in tests
history | yard/store/src/store/reviews.rs | Reference history assertions in tests
sql | yard/store/src/store/role_sweeps/timing.rs | Existing timing storage query or its reference tests
sql | yard/store/src/store/role_sweeps.rs | Existing role_sweeps storage query or its reference tests
sql | yard/store/src/store/round_alerts.rs | Existing round_alerts storage query or its reference tests
sql | yard/store/src/store/rounds.rs | Existing rounds storage query or its reference tests
sql | yard/store/src/store/runs.rs | Existing runs storage query or its reference tests
history | yard/store/src/store/runs.rs | Reference history assertions in tests
sql | yard/store/src/store/search.rs | Existing search storage query or its reference tests
sql | yard/store/src/store/sends.rs | Existing sends storage query or its reference tests
sql | yard/store/src/store/service.rs | Existing service storage query or its reference tests
sql | yard/store/src/store/session_log.rs | Existing session_log storage query or its reference tests
history | yard/store/src/store/slots.rs | Reference history assertions in tests
sql | yard/store/src/store/split.rs | Existing split storage query or its reference tests
history | yard/store/src/store/stale_parks/reminder/tests.rs | Reference history assertions in tests
sql | yard/store/src/store/stale_parks.rs | Existing stale_parks storage query or its reference tests
history | yard/store/src/store/stale_parks.rs | Reference history assertions in tests
sql | yard/store/src/store/standup.rs | Existing standup storage query or its reference tests
sql | yard/store/src/store/status_notes/cost.rs | Existing cost storage query or its reference tests
sql | yard/store/src/store/status_notes/done.rs | Existing done storage query or its reference tests
sql | yard/store/src/store/status_notes/failures.rs | Existing failures storage query or its reference tests
sql | yard/store/src/store/status_notes/prep_tests.rs | Reference test SQL
sql | yard/store/src/store/status_notes.rs | Existing status_notes storage query or its reference tests
history | yard/store/src/store/stop_notice/tests.rs | Reference history assertions in tests
fixture | yard/store/src/store/testing/history_cost.rs | Reference history or fold fixture in tests
history | yard/store/src/store/testing.rs | Test fixture implementation
fixture | yard/store/src/store/testing.rs | Reference history or fold fixture in tests
sql | yard/store/src/store/ticket_state/tests.rs | Reference test SQL
history | yard/store/src/store/ticket_state/tests.rs | Reference history assertions in tests
sql | yard/store/src/store/ticket_state.rs | Existing ticket_state storage query or its reference tests
sql | yard/store/src/store/tickets/close.rs | Existing close storage query or its reference tests
sql | yard/store/src/store/tickets/closed_order_tests.rs | Reference test SQL
sql | yard/store/src/store/tickets/order.rs | Existing order storage query or its reference tests
sql | yard/store/src/store/tickets/tests.rs | Reference test SQL
history | yard/store/src/store/tickets/tests.rs | Reference history assertions in tests
sql | yard/store/src/store/tickets.rs | Existing tickets storage query or its reference tests
sql | yard/store/src/store/verdicts.rs | Existing verdicts storage query or its reference tests
sql | yard/store/src/store/work/tests.rs | Reference test SQL
history | yard/store/src/store/workflow_edits/tests.rs | Reference history assertions in tests
fixture | yard/values/src/values/members/tests.rs | Reference history or fold fixture in tests
fixture | yard/values/src/values/position/fold/tests.rs | Reference history or fold fixture in tests
fixture | yard/values/src/values/position.rs | Reference history or fold fixture in tests
fixture | yard/values/src/values/supersede.rs | Reference history or fold fixture in tests
history | yard/tests/end_to_end/adoption_and_notes.rs | Reference history assertions in tests
history | yard/tests/end_to_end/already_on_main.rs | Reference history assertions in tests
history | yard/tests/end_to_end/branch_findings.rs | Reference history assertions in tests
history | yard/tests/end_to_end/cache_suspect.rs | Reference history assertions in tests
history | yard/tests/end_to_end/check_failures.rs | Reference history assertions in tests
history | yard/tests/end_to_end/check_machines.rs | Reference history assertions in tests
history | yard/tests/end_to_end/check_repeat.rs | Reference history assertions in tests
history | yard/tests/end_to_end/ci_fix.rs | Reference history assertions in tests
history | yard/tests/end_to_end/ci_mac.rs | Reference history assertions in tests
history | yard/tests/end_to_end/ci_merge_save.rs | Reference history assertions in tests
history | yard/tests/end_to_end/ci_verdict.rs | Reference history assertions in tests
history | yard/tests/end_to_end/ci_wait.rs | Reference history assertions in tests
history | yard/tests/end_to_end/close_and_reruns.rs | Reference history assertions in tests
history | yard/tests/end_to_end/diagnose_hosts.rs | Reference history assertions in tests
history | yard/tests/end_to_end/fix_cancel.rs | Reference history assertions in tests
history | yard/tests/end_to_end/fix_ci.rs | Reference history assertions in tests
fixture | yard/tests/end_to_end/fix_ci.rs | Reference history or fold fixture in tests
history | yard/tests/end_to_end/fix_first.rs | Reference history assertions in tests
history | yard/tests/end_to_end/flake_policy.rs | Reference history assertions in tests
history | yard/tests/end_to_end/gave_up.rs | Reference history assertions in tests
history | yard/tests/end_to_end/group_checks.rs | Reference history assertions in tests
history | yard/tests/end_to_end/group_parallel.rs | Reference history assertions in tests
fixture | yard/tests/end_to_end/group_parallel.rs | Reference history or fold fixture in tests
history | yard/tests/end_to_end/host_checks.rs | Reference history assertions in tests
history | yard/tests/end_to_end/job_retries.rs | Reference history assertions in tests
history | yard/tests/end_to_end/merge_conflicts.rs | Reference history assertions in tests
history | yard/tests/end_to_end/merge_follow_ups.rs | Reference history assertions in tests
history | yard/tests/end_to_end/merge_generated.rs | Reference history assertions in tests
history | yard/tests/end_to_end/merge_lock.rs | Reference history assertions in tests
fixture | yard/tests/end_to_end/merge_lock.rs | Reference history or fold fixture in tests
history | yard/tests/end_to_end/merge_overlap.rs | Reference history assertions in tests
fixture | yard/tests/end_to_end/merge_overlap.rs | Reference history or fold fixture in tests
history | yard/tests/end_to_end/merge_repairs.rs | Reference history assertions in tests
history | yard/tests/end_to_end/merge_turns.rs | Reference history assertions in tests
history | yard/tests/end_to_end/models_and_titles.rs | Reference history assertions in tests
sql | yard/tests/end_to_end/nodes_and_second_review.rs | Reference test SQL
history | yard/tests/end_to_end/nodes_and_second_review.rs | Reference history assertions in tests
history | yard/tests/end_to_end/placed_check.rs | Reference history assertions in tests
history | yard/tests/end_to_end/placed_reviews.rs | Reference history assertions in tests
history | yard/tests/end_to_end/prefer_different.rs | Reference history assertions in tests
history | yard/tests/end_to_end/quarantine.rs | Reference history assertions in tests
history | yard/tests/end_to_end/receipts.rs | Reference history assertions in tests
history | yard/tests/end_to_end/red_main.rs | Reference history assertions in tests
history | yard/tests/end_to_end/review_notes.rs | Reference history assertions in tests
history | yard/tests/end_to_end/rewritten.rs | Reference history assertions in tests
history | yard/tests/end_to_end/ruled_parks.rs | Reference history assertions in tests
history | yard/tests/end_to_end/saved_work.rs | Reference history assertions in tests
history | yard/tests/end_to_end/second_review_carry.rs | Reference history assertions in tests
history | yard/tests/end_to_end/slot_waits.rs | Reference history assertions in tests
history | yard/tests/end_to_end/split.rs | Reference history assertions in tests
history | yard/tests/end_to_end/unanswered_merge.rs | Reference history assertions in tests
history | yard/tests/end_to_end/verify_and_close.rs | Reference history assertions in tests
history | yard/tests/end_to_end/world.rs | Reference history assertions in tests
history | yard/tests/end_to_end.rs | Reference history assertions in tests
fixture | yard/tests/end_to_end.rs | Reference history or fold fixture in tests
history | yard/tests/job_end/diagnosis.rs | Reference history assertions in tests
history | yard/tests/job_end/retries.rs | Reference history assertions in tests
history | yard/tests/job_end/session_refusals.rs | Reference history assertions in tests
fixture | yard/tests/job_end/session_refusals.rs | Reference history or fold fixture in tests
history | yard/tests/job_end/world.rs | Reference history assertions in tests
fixture | yard/tests/job_end/world.rs | Reference history or fold fixture in tests
history | yard/tests/job_lease.rs | Reference history assertions in tests
fixture | yard/tests/job_lease.rs | Reference history or fold fixture in tests
history | yard/tests/job_stop.rs | Reference history assertions in tests
fixture | yard/tests/job_stop.rs | Reference history or fold fixture in tests
history | yard/tests/position_fold.rs | Reference history assertions in tests
fixture | yard/tests/position_fold.rs | Reference history or fold fixture in tests
fixture | yard/tests/restarts/pass.rs | Reference history or fold fixture in tests
history | yard/tests/service/close_now.rs | Reference history assertions in tests
history | yard/tests/service/enforce.rs | Reference history assertions in tests
history | yard/tests/service/hosts.rs | Reference history assertions in tests
history | yard/tests/service/job_cap.rs | Reference history assertions in tests
history | yard/tests/service/lanes.rs | Reference history assertions in tests
history | yard/tests/service/lost_jobs.rs | Reference history assertions in tests
history | yard/tests/service/main_hold.rs | Reference history assertions in tests
history | yard/tests/service/moves.rs | Reference history assertions in tests
history | yard/tests/service/order.rs | Reference history assertions in tests
history | yard/tests/service/release_hold.rs | Reference history assertions in tests
history | yard/tests/service/role_rows.rs | Reference history assertions in tests
history | yard/tests/service/run_mark.rs | Reference history assertions in tests
history | yard/tests/service/slots.rs | Reference history assertions in tests
sql | yard/tests/service/socket_refusals.rs | Reference test SQL
history | yard/tests/service/socket_refusals.rs | Reference history assertions in tests
history | yard/tests/service/spend.rs | Reference history assertions in tests
history | yard/tests/service/unplaced.rs | Reference history assertions in tests
history | yard/tests/service.rs | Reference history assertions in tests
fixture | yard/tests/service.rs | Reference history or fold fixture in tests
history | yard/tests/tools_gone.rs | Reference history assertions in tests
fixture | yard/tests/tools_gone.rs | Reference history or fold fixture in tests
history | yard/tests/yardd_check_path.rs | Reference history assertions in tests
fixture | yard/tests/yardd_check_path.rs | Reference history or fold fixture in tests
history | yard/tests/yardd_check_sweep.rs | Reference history assertions in tests
fixture | yard/tests/yardd_check_sweep.rs | Reference history or fold fixture in tests
sql | yard/tests/yardd_memory.rs | Reference test SQL
history | yard/store/tests/production_runtime.rs | Reference history assertions in tests
fixture | yard/store/tests/production_runtime.rs | Reference history or fold fixture in tests
<!-- end-ticket-history-allowlist -->
