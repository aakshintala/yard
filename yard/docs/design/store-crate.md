# Cutting store's upward references (t-2932)

## Result and scope

Design-and-pieces fallback, audited at `80a0b52d2` on 28 December 2026.
The owner approved proceeding with the split in **P-20476**. Measurements
still guide the cuts: a missed limit goes to yard's role to choose different
cuts, rather than cancelling the split.
**Do not extract store in one PR.** This is not just a move of row types:
`Store` owns configured opening, a settings cache, loaded pipelines, live
GitHub token state and branch-head callbacks. Reads interpret conductor
history, and tests call service and CLI operations. Moving the four named
modules wholesale would recreate the same large compile or a dependency
cycle. Separating these responsibilities changes interfaces in independently
sensitive paths (migration backup, redaction, park release and job completion).
They need separate reviews before a mechanical crate move.

No CI, check or test-selection changes are authorized by this design.
Packaging the closed shared-values leaf adds its Cargo workspace member; normal
workspace discovery continues to run its moved tests without a new filter.
The first slice (t-2955) lowers shared identities, clocks, passive runner/git/
GitHub records, port errors, reference names, role/permission vocabulary,
job-key parsing and shared constants into `src/values/`, with old-path
re-exports. `Cause`/`Causes` and the model-pin record move with runner results
and quota inputs; runner request assembly stays upstairs. Config integration
tests stay with config; self-contained value tests move with their definitions.
Event payloads and their remaining passive closure now live in `values` too
(t-2956): events, steps/waits/parks, evidence notes, merge-reset `Full`, and
shared ticket rows/review kinds/event constants. Both the `ticket_state` and
conductor paths remain re-exports of the same definitions. Park hint assembly
and configured merge measurement stay above the leaf. The event serialization
tests move unchanged to `values/event/tests.rs`; the moved modules and tests
import only values and external libraries. Redaction and token holdings now live below storage and the GitHub adapter
(t-2957): `values::redact` takes explicit secrets, paths and hosts, and
`values::secret_removal` owns the shared secret shapes and log rules. Config
assembly and GitHub write wrappers stay upstairs. `values::tokens` owns the
shared cache primitive and its live holdings; the adapter specializes its
opaque state parameter for HTTP/workflow caches. Storage retains only a clone
of the live holdings, never a snapshot, and redacts at the final write boundary.
Old redaction paths re-export the same definitions; the old adapter TokenCache
path specializes the same lower primitive, not a copied definition.
The current head already places some ticket values
under `ticket_state`; those are not evidence that the whole leaf is closed.
The t-2955 inventory was repeated against fetched main `10145ba3b`: the two
scans below found 347 named upward references and 1,444 `crate::` references
in store. The slice's worktree finds 347 and 1,445 respectively (old paths
remain re-exports); every `crate::` path under `src/values/`, tests included,
stays within `crate::values`. Relative module imports were also inspected.
The t-2956 scan repeated on fetched main `7c7cfdcd7` finds 350 named upward
references and 1,452 `crate::` references in store. These lexical counts remain
unchanged by this slice because compatibility paths stay in use; the payload
closure below them now has no reverse imports.
The t-2957 inventory repeated on fetched main `8dc21fca8` finds 353 named
upward references and 1,464 `crate::` references in store. This slice's
worktree has 344 and 1,463 respectively. Lower redaction and token holdings
import only values and external libraries, tests included;
configured assembly and token fetching remain above them.
The pipeline/round slice (t-2997) lowers the schema, built-in order, labels,
round values and pure pipeline/form loader and validation into `values`.
The old `ticket_state::pipeline`, `ticket_state::rounds` and
`conductor::pipeline_load` paths retain the same definitions. History walking
stays in `ticket_state`; repo selection, model-family checks and the
store-backed open-ticket scan stay in `conductor::pipeline_load`. Their tests
stay upstairs; schema, loader and round expectations move with the rules.
The compact-window minimum is shared with config, not copied. Release still
resolves the ticket's current configured pipeline in
`Store::current_max_round`, so raising its maximum releases an old park just
as before; no validation error or acknowledgement rule changes.
The t-2997 inventory repeated on fetched main `40dc2b0fa` finds 353 named
upward references and 1,484 `crate::` references in store; this worktree has
347 and 1,468. The moved rules and tests import only values and external
libraries, including relative imports. Packaging `yard-values` waits for the
remaining history-interpretation slices and their reverse-import audit.
The history slice (t-2998) now lowers `position` (including Facts/fold and
`members_at`), ordered member operations, review supersession, group park
interpretation and the pipeline history walk into `values`. The fold and walk
remain one implementation with their schema and round semantics; former
`ticket_state` and conductor paths re-export the same definitions. Shape takes
the already-lowered Limits, labels, kind and pipeline values, and placement
reads only folded facts and passive PR values. Event decoding already lives
in `values::event::Event::from_row`; strict StoreError conversion and lenient
logging/drop counts now live in `store::event_read` (t-3045), with the conductor
path re-exporting the same readers. Pure fold,
member, supersession and walk tests move with their rules; the placement tests
stay at their existing paths, including the store-backed verify scenario.
The t-2998 inventory repeated on fetched main `581f8f886` finds 373 named
upward references and 1,507 `crate::` references in store; this worktree has
373 and 1,506. The moved history closure, tests included, imports only values
and external libraries, including relative imports. The wider values audit
still finds two pre-existing `crate::config::shown_host` references in
`values/port.rs`; packaging remains for the final slice, along with failure
identity and workflow assessment. No checks or test selections change.
The final interpretation slice (t-2999) lowers canonical failure identity and
matching and pure workflow assessment, including its existing tests. Old
conductor paths re-export the same definitions. Permission questions, held-push
transactions and execution remain in their original owners. Shared values now
build as `yard-values` in `yard/values/`, with only external dependencies and no
yard dependency, including dev-dependencies. `yard::values` and the older
module paths remain compatibility exports; there is no copied interpretation.
The audit covers absolute and relative imports, tests, build inputs and inherent
implementations attached outside the leaf. Host display-name storage is passive
and lower; config still publishes explicit name changes only when in force.
The application build version remains in yard. Config-dependent pipeline,
redactor and hint assembly use application-owned extension traits, rather than
illegal inherent implementations on external types or callbacks into yard.
Shared pipeline examples and fake-clock/token helpers remain available to the
application's existing tests without a dev cycle or feature-selection change.
The t-2999 inventory repeated on fetched main `445c816bd` finds 373 named
upward references and 1,509 `crate::` references in store. This worktree finds
375 and 1,511: the added edges import application assembly traits, not values
back into yard. Every `crate::` reference under `yard/values/src/`, tests
included, stays within the values leaf. Relative imports and Cargo dependencies
were inspected too. Standalone validation copies only this crate outside the
workspace and runs its tests without yard or its build script.
The passive configuration-input slice (t-3032) lowers `Quota` (including
provider policy, defaults and pure pattern validation) and `EnvironmentHint`
into `yard-values`. Config retains the same type re-exports and parsing
checks. Store now names the lower quota/hint, RepoOf, bare-token authority,
Limits and shared split/workflow defaults directly. SQL freshness/floor checks,
selector resolution and transactional permissions stay in store. Configured
opening, effective-settings caching and routing assembly remain for later slices.
The repeated inventory on fetched main `b4aa7aa28` finds 377 named upward
references and 1,522 `crate::` references in store; this slice finds 363 and
1,521. The new leaf modules import only serde, collections and regex; there
is no reverse dependency on config or store. Existing config and store tests
remain in their owners, unchanged apart from one hint type path.

The routing/form slice (t-3033) moves Alerts, Questions, Standup and Sweep,
including their defaults and pure fallback rules, into `yard-values::routing`.
Config keeps its former type paths as re-exports and retains parsing, role
validation and configured routing conversion. PipelineSetting and pure
kind selection now live beside the lower pipeline loader; the former
conductor paths and LoadedConfig method forward to those same definitions.
Storage accepts FormInputs (loaded forms/pipelines, per-repo choices and split
limits) and per-repo hint values. The compatible Store builders accepting
Config are implemented in `config::store_inputs`, not in storage. Routing
refusals, role-default synchronization, budgeted-post cleanup and backfills
stay in store, as do SQL checks and transactions. Existing integration and
invariant tests remain in place without weakened assertions. Configured
opening and effective-settings caching remain for the final assembly slice.
The repeated scans on fetched main `496cb9ded` and this worktree find
363/1,524 and 340/1,524 named-upward/all-crate references respectively; the
lower routing and pipeline definitions import no application modules.

The opening slice (t-3034) moves configured assembly to `settings/opening.rs`,
which holds `Store::open_configured`, `open_marking_migration`, `split_lines`,
`split_pending` and `end_job_with_form` under their former names. The store
keeps two plain steps: `open_shared` takes the share of the lock, sets the
role names, then backs up and migrates; `settle_opening` does the backfills,
the old alerts and the milestones once the opener has installed routing and
the other options. The last-successful settings fallback is `settings::force`'s
own state. It sits in an opaque slot of the store (`kept_by_opener`), so every
reader of one store shares it and the store names no type of it.
A job's end is held to the `split_lines` in force at its transaction. The
store reads the setting rows there and takes a `SplitLimit` only when it was
worked out from the same rows; otherwise it writes nothing and hands the rows
back, and `settings/opening.rs` works the limit out and tries again. A role's
account mapping reaches storage as `RoleMapping`. Tests of configured opening
and settings first moved beside that code. The configured-opening scenarios
now live in `store_integration` (t-3055, mapped below); store-local tests stay
with literal inputs. Store now names nothing in `config` or `settings`, tests included.
The repeated scans find 341/1,532 named-upward/all-crate references on fetched
main `5ee96dc04` and 283/1,483 on this worktree.

The admission/history slice of piece 4 (t-3045) puts reviewer, build-slot and
job-slot classification on the shared runner values, with the conductor and
service function paths re-exporting the same definitions. `values::admission`
owns lane standing and wait classification; `store::admission` reads its facts
in the original order, with the same short circuits, and supplies the shared
rule. Dispatcher admission and factory reports use this one store reader;
launching, capacities and scheduling remain in dispatcher. Placement, forgotten
hosts, saved-work boundaries, rerooting, resume age and stop/release history
readers live in `values::admission_history`, with old dispatcher paths retained.
Store uses the lower event vocabulary directly in the affected readers.
`store::event_read` owns strict StoreError conversion and the one lenient
logging/drop counter, including the unchanged reader tests; the former conductor
path re-exports it. Decision/DecisionKind, Amendment and the pure decision-to-
amendment conversion live in `values::decision`; SQL recording, ratification,
release and send scheduling stay in their existing owners. Decision field
visibility is public across the crate boundary; serde shapes are unchanged.
No transaction or branch-head lookup moves: workflow release still observes
before its transaction and rechecks the held head inside it. Remaining render,
file-space, transcript and open-count edges belong to the later piece-4 slices;
cross-layer tests stay for piece 5. No tests or check selections are weakened.
The inventory on fetched main `12a6071c4` finds 287 named upward references
(`git grep` with the inventory pattern); the final worktree scan finds 238.
The all-`crate::` scans find 1,504 on that main and 1,519 in this worktree:
the moved store readers and their imports add local/lower references while
removing 49 named upward lines. New values modules import only values and
external libraries; their relative imports were inspected too.

The text/report slice (t-3046) lowers exact text escaping, byte cuts, headings,
enum words and local-time display into `values::text`; ticket section readers
and opening checks live in `values::{markdown,ticket_body}`. Pure position
labels live in `values::position_labels`, and failed-check log summaries and
scan parsing live in `values::{check_report,scans}`. Their old brief, CLI,
console, ticket-body, store time and conductor paths re-export the same
implementations. The record renderers `repo_entry` and `met_line` belong in
`store::render`: they consume store records but perform no queries or brief
assembly. Store now imports these lower definitions and the existing lower
pack limit directly. Configured assembly, console requests, report queries,
transactions and branch-head checks are unchanged. Existing output, budget,
parsing and refusal tests remain; pure ticket-body and scan tests move with
their definitions. No tests or check selections are weakened.
The inventory repeated on fetched main `7d346080b` finds 239 named upward
references and 1,525 total `crate::` references in store. This worktree finds
238 and 1,528 respectively. The new values modules, including tests and
relative imports, depend only on values and external libraries. File-space,
transcript and open-count edges remain for the last piece-4 slice; cross-layer
test references remain for piece 5.

The final effect/compatibility slice (t-3047) puts free-space observation,
process uid, the unchanged token hash and transcript file observation in
`local_effects`, below both storage and application adapters. Passive transcript
accounting, allocator samples, rental limits/failures, relay routes and model-name
parsing live in values. Store imports all shared records, event vocabulary and
limits directly from their lower owners; the old paths re-export the same items,
including `sends::REPICKED` (U+001F). Pure park-hint matching and assembly take
explicit lower EnvironmentHint inputs in values; config keeps parsing and input
assembly, with its former matching path retained. Authorization, SQL freshness
checks and disk-floor refusals stay in store. The thread-local connection counter
belongs to store; dispatcher diagnostics read it, and tests can explicitly add
an observation. There is no production instrumentation callback upward.
Branch-head observation still precedes the transaction; the held-head/history
recheck remains inside it, with no network work in the transaction. Existing
file-floor, session, report, workflow-release and caller tests remain unchanged.
The repeated scans on fetched main `7111ddef5` find 238 named upward references
and 1,529 all-`crate::` lines. Before formatting this slice finds 159 and 1,532:
all remaining upward paths are in test code, listed below. Production imports
only store, values, local_effects and external libraries. Grouped imports,
relative imports, and production code following test-module declarations were
also inspected; no blanket Store trait or higher-layer callback was added.

No store crate split has yet been built or measured. [compile-memory.md](compile-memory.md)
retains the supplied Linux baseline and explicitly marks the unbuilt comparison. This design
supersedes only the single-store preparation step of that study, not the
full test-selection design in [crates.md](crates.md).

## Boundary to build

Use a small `yard-values` leaf for shared values and pure interpretation;
initially introduce its modules in the existing library, then package it
without changing behaviour. It owns IDs, persisted/wire DTOs, Clock, pipeline
schema, and pure ticket-history interpretation. It may depend on external
libraries, never on yard, store, adapters, config parsing or orchestration.
Old paths re-export the same definitions, not copies. It is the contracts
role of crates.md, not permission to move live implementations into a leaf.

The first measured `yard-store` may retain one Store and one database. It
owns SQL, migrations, locking, atomic checks, local file storage and pure
store-specific rendering. It depends on values and external libraries only.
It must not depend on yard even as a dev-dependency. Application assembly,
config conversion and effectful lookups stay in yard. This is a temporary
memory experiment, not the permanent umbrella import prohibited before test
selection by crates.md section 2. Board/factory/ops remain the later target;
this ticket authorizes no selection and no database or transaction split.

Pure history interpretation must take values, not a Store or callback into
the conductor. Where the current pure modules accept `Ticket`/`EventRow`,
move their data definitions down with them or use a lossless input record;
keep SQL conversion in store. Do not copy the placement algorithm. Keep
`Facts::fold`, `place` and `members_at` together with their pipeline semantics,
including unknown/old-event handling. Their existing tests move unchanged.
The size and dependencies of this closure are a reason for the fallback,
not evidence that the proposed leaf meets a memory budget.

## Reference inventory and cuts

Paths below are relative to `yard/src/`; consumers are witnesses, not an
exhaustive list of occurrences. Each row names the referenced symbols,
including names in grouped imports. Variants and constructors follow their
type. Test-only uses are included: a dev cycle still prevents extraction.
Rustdoc-only links follow the new owner but are not executable edges.

Reproduce the lexical inventory with
`rg -n 'crate::(conductor|ports|dispatcher|config)' yard/src/store` and
`rg -n 'crate::' yard/src/store` for the additional closure. Inspect grouped
imports and module re-exports as well as fully qualified calls. These scans
are navigation aids, not a compiler-proven dependency graph; repeat on each
piece's actual head. Relative `super` imports inside store stay internal;
`standing.rs`'s test reaches the library test helper and must be redirected.

### Conductor

| Names under `conductor` | Consumers and cut |
|---|---|
| `Event`, `ParkReason` (including `ALL`), `ParkReport`, `Step`, `default_review_node` | `asked.rs`, `supersede.rs`, `owner_said.rs`, `commitments.rs`, `commitments/trigger.rs`, `lessons.rs`, `model_pins.rs`, `finding_causes.rs`, `decisions.rs`, `split.rs`: move definitions and their defining event comments to values. Preserve event strings, serde names/defaults and review-node defaults. |
| `Facts` (`fold`, `tier`), `Shape` (`from`), `Position` (`Run`), `place`, `members_at`, `event_read::lenient` | `parks.rs`, `brief_facts.rs`, `round_alerts.rs`, `finding_causes.rs`, `decisions.rs`, `status_notes/failures.rs`: move the pure fold/placement closure below both store and conductor. `position.rs` currently imports config Limits, GitHub PR/check values, store Ticket/TicketKind and pipeline types; lower these inputs too. `Facts::tier` links in `service.rs` and `tickets.rs` are documentation, not extra algorithms. |
| `pipeline::{Command, NodeType, Pipeline}`, `pipeline_load::{FormSpec, Loaded, PipelineSetting, load, tests::DEFAULT}` | `mod.rs`, `parks.rs`, `handoffs.rs`, `decisions.rs` tests and `status_notes/tests.rs`: move pure schema/loading/default validation to values; move config-to-pipeline selection upstairs. Store receives validated forms and pipeline choices, not Config. Preserve validation errors and the configured max-round lookup at release time. Test fixture DEFAULT belongs with the loader, not a yard dev-dependency. |
| `rounds::{PAST_MAX_ROUND, STOP_AT}` | `decisions.rs`, `stop_notice.rs`: lower the round protocol constants with the pure rounds values/logic, not the orchestration that stops a job. |
| `test_identity`, `names_no_test`, `is_stale_quarantine`, `is_main_fix_target` | `failure_groups.rs`, `filings.rs`, `flakes.rs`: lower canonical test identity and matching as one pure module. Keep literal expected identities and no-test filtering tests. Rustdoc links in failure_groups follow it. |
| `is_reviewer` | `parks.rs`'s saved-work reader: shared runner classification, also exposed on JobKind (t-3045); conductor re-exports the same function. |
| `decision_amendment` | `sends.rs`: shared `values::decision` conversion and decision/amendment records (t-3045); send scheduling stays upstairs. |
| `log_failures` | `status_notes/failures.rs`: shared pure `values::check_report` summary with `values::scans` parsing (t-3046); conductor re-exports the same definition. Store retains report queries. |
| `WorkflowEdits`, `WorkflowChange`, `WorkflowRisk` | `workflow_edits.rs`, `workflow_question.rs`: lower the workflow assessment DTOs. Keep the permission question and held-push write atomic in store. |
| `workflow_edits`, `refused_for_workflows` | `workflow_question.rs` tests, `status_notes/pack_tests.rs`: move pure classification/formatting with workflow values if self-contained; tests involving the live conductor stay in yard with the same assertions. |
| `ConductorError::Missing` | Done in t-3055: the stop-jobs scenarios live in `store_integration/park_until.rs`; store-local stale-snapshot protection stays in store. |

`event.rs` itself imports `EvidenceNote`, `measure::Full`, git `Worktree`,
GitHub `RunAttempt`, runner `Description`/`Diagnosis`/`JobKind`, store
`Cause`/`Causes`/`EventRow`/`ReviewKind` and IDs. These are the first closure
of the Event move, not a license to import evidence collection or measurement
execution. Lower their passive representations and move conversions to their
callers. `step.rs` also needs the `PrWait` value. `pipeline_load.rs` needs
`ReviewKind`, `TicketKind`, rounds Limit and pipeline Brief/Node/Session/When.
Prove this leaf has no reverse imports before packaging it.

### Dispatcher

| Names under `dispatcher` | Consumers and cut |
|---|---|
| `UNPARKED`, `PLACED`, `PLACEMENT_MOVED`, `RELEASES`, `SPEND_STOPPED`, `STOPS` | `asked.rs`, `flakes.rs`, `experiment.rs`, `owner_said.rs`, `parks.rs`, `parks/moves.rs`, `quota.rs`, `lessons.rs`, `model_pins.rs`, `decisions.rs`, `tickets/holds.rs`, `factory.rs`, `status_notes/prep.rs`, `rounds.rs`, `status_notes/failures.rs`, `events.rs`, `workflow_edits.rs`, `overrides.rs` and park tests: lower the event vocabulary and exact release/stop sets into values. SQL parameters keep the same strings. |
| `placed`, `stopped`, `saved_given_up` (also `forgotten`, `unrooted_move`, `waited_since`, `HOST_LOST`) | `parks/moves.rs`, `factory.rs`: shared ordered readers in `values::admission_history` (t-3045), preserving ordering, release and saved-work boundaries. Dispatcher retains compatibility exports. |
| `takes_lane` | `factory.rs`: `store::admission` supplies persisted facts to the shared pure `values::admission` classification (t-3045). Dispatcher re-exports the reader; scheduling stays upstairs. Query order and short circuits are unchanged. |
| `park_here`, `park_stopped` | tests in `split.rs`, `park_until/`, `tokens.rs`, `commitments/tests/repeating.rs`, `merge_holds.rs`: keep orchestration scenarios in yard; use store's actual transactional park API for genuinely store-local fixtures. Never replace an asserted orchestration path with a fabricated event. |
| `counts::store_opened` | Done in t-3047: store owns the thread-local connection counter; dispatcher reads it for its unchanged diagnostic totals. Explicit test support simulates observations. Store's per-path opening test counter stays beside it; no production callback upward. |

### Ports

| Names under `ports` | Consumers and cut |
|---|---|
| `clock::{Clock, SystemClock, fake::FakeClock}` | `mod.rs`, `read_only.rs`, `days.rs`, `migrate.rs`, `template.rs`, `testing.rs` and many tests: lower Clock/SystemClock and a dev-only fake. Preserve the supplied clock, with no new wall-clock reads in tests. |
| `job_runner::{JobKind, JobState, JobModel, Usage, BuildMeasure, Slice, QuotaView, JobOutput, Quote}` | `runs.rs`, `helpers.rs`, `service.rs`, `builds.rs`, `split.rs`, `quota.rs`, `fuel.rs`, `reviewer_forms.rs`, `handoffs.rs`, `sends.rs`, `session_log.rs`, `pipeline_stats.rs`, `report_figures.rs`, `tickets/order.rs`, `parks.rs`, `conditions.rs` and tests: lower passive records/enums and their serialization. Job execution and runner traits stay upstairs. Include Description/Diagnosis needed by Event's closure. |
| `github::ExternalState` | `tickets/external.rs`: lower the state value, not GitHub access. |
| `github::redact::{Known, Masks}` and `Known::{new, from_config}` | `mod.rs`, `posts.rs`, `posts/rows.rs`, handoff/condition tests: split the redactor from GitHub's adapter. Leaf takes explicit known strings/paths/token data, not Config. `Known::from_config` becomes assembly conversion. Keep redaction at the final store write boundary for every writer. Audit redactor's current GitHub DTO/PortError imports rather than moving its entire adapter wrapper. |
| `github::live::TokenCache` (including Default) | `mod.rs`, `posts/rows.rs`, `posts/tests.rs`: move the shared token-holding primitive below both store and adapter, with no token-fetching capability. Keep the shared live view (not a stale snapshot), so newly minted tokens are still masked. Preserve all existing leak/refusal tests. |
| `github::{FailedTestPattern, log_failed_tests}` | `failure_groups.rs` tests: move parser-only fixtures/tests to the parser's owner, or lower the pure parser if store genuinely shares it; keep store failure-group assertions local using literal parsed observations. No network adapter dev-dependency. |
| `git::{closed_ref, kept_ref, wip_ref}` | `workflow_edits.rs`, `park_offers.rs`, `overrides.rs` and tests/rustdoc: lower exact reference-name construction into shared values. |
| `git::live::bundle::Outgoing` | `workflow_edits.rs`, `parks/tests.rs`: lower the outgoing-bundle record; bundle creation and pushing remain git effects. |
| `git::WorkflowFile` | `workflow_question.rs` tests: lower the content record with the workflow assessment inputs, not the live git implementation. |

### Config

| Names under `config` | Consumers and cut |
|---|---|
| `Config`, `Config::parse` | `mod.rs::open_configured`, `migrate.rs`, `parks.rs::{with_environment_hints, with_forms}`, tests in `tests.rs`, `store_lock/`, `activation_host.rs`, `owner_said.rs`, `parks/`: move configured assembly to yard. Store exposes explicit open/options and setters for validated data. Move config integration tests with the assembly; keep database invariants local. Done in t-3034. |
| `Alerts`, `Questions`, `Standup`, `Sweep`, `RoleList` (including defaults/`of`) | `parks/routing.rs`, `alerts.rs`, `failure_groups.rs`, `testing.rs` and alerts tests: store-owned routing DTOs or leaf values with config conversions upstairs. Do not move TOML parsing and reload into store. Preserve fallback roles, routing refusal and old-record backfill. |
| `EnvironmentHint` | `mod.rs`, `parks.rs`, `owner_said.rs` tests: lower passive hint data; assembly supplies the per-repo map. |
| `Quota` | `mod.rs`, `quota.rs`: lower the quota policy input value; config converts it, SQL retains feed freshness/floor checks. |
| `RepoOf` | `conditions.rs::role_of`: lower the Repo/Ticket selector beside IDs; store still resolves it through SQL. |
| `BARE_TOKEN_ROLES` | `tokens.rs`: lower this authority vocabulary, unchanged; don't move permission enforcement out of the transaction. |
| `DEFAULT_SPLIT_LINES`, `DEFAULT_WORKFLOW_DIFF_MAX_LINES`, `Limits::DEFAULT` | `split.rs`, `parks/routing.rs`, `stop_notice.rs`: lower shared defaults/Limits with pipeline values, avoiding duplicate defaults. |
| `route_check::reasons`, `testing::{ROLES, full, only, parse}` | `parks/tests.rs`, `conditions.rs`, `dispatch_stops.rs`, `roles.rs`, `host_serving.rs`, `role_sheet/tests.rs` and configured-open tests: config's route-completeness tests stay with config/assembly; store fixtures take explicit valid routing. Preserve the exhaustive reason check in its new owner. Done in t-3034. |

Configured opening must keep this order: acquire the database share; supply
configured roles before migration; lock/copy/migrate; read effective settings;
validate/install routing; install forms, hints, redaction and other options;
backfill routing, alert old records, seed milestones. t-3034 built this:
`settings/opening.rs` holds the order, the last-successful settings fallback
stays shared across reads, and the lock, backup, marker and migration
primitives stay below the boundary.

## Other upward edges that would still block the crate

The four requested modules are not the whole cut. The following are in the
same source tree and must be assigned before claiming independence.

| Reference | Witness and disposition |
|---|---|
| `brief::{cut, plain, when, repo_entry, heading, met_line}`, `cli::word` | Shared pure text/time and enum formatting now live in `values::text` (t-3046); record renderers live in `store::render`. Old paths re-export the same definitions; store imports lower owners. Existing output and budget tests stay. |
| `service::console::{intro, section, doing_of, step_of}`, `ticket_body::opening_fault` | `split.rs`, `status_notes/failures.rs`: shared `values::{markdown,ticket_body,position_labels}` definitions (t-3046), with old-path re-exports. Console request handling stays upstairs. |
| `service::gate::takes_a_slot` (also `takes_a_job`) | `factory.rs`: shared runner classification below both, with compatible service function exports (t-3045), not service access from SQL. |
| `service::actor::{hash, own_uid}` | Done in t-3047: `local_effects` owns the unchanged token hash and process uid; actor re-exports them. Authorization stays in store. |
| `worker::{key_kind, key_ticket}`, `worker::protocol::VERSION` | Done: production store imports job-key parsing and protocol values directly from values, with unchanged formats and worker re-exports. Remaining test compatibility paths are listed below. |
| `session_age::{TranscriptSize, transcript_bytes}` and `TranscriptSize::of_run` | Done in t-3047: passive accounting lives in `values::transcript`; file observation lives separately in `local_effects`. Session-age paths re-export the same implementations. |
| `session_log::{KEEP_AFTER_CLOSE_DAYS, GITHUB_TOKEN}` | Done: production store uses values constants and secret-removal patterns, not session-log orchestration. Old paths re-export the same definitions. |
| `memory::{PASS_HISTORY_LIMIT_BYTES, NOW_LIMIT_MB}`, `cpu_time::CPU_LIMIT_PERCENT`, `status_note::PACK_MAX_BYTES` | Done: production store uses shared values limits directly, without copies. Former owners retain exports; the backup comment points to the lower peak limit. |
| `gauges::{free_bytes, LANES_DISK_MIN_FREE_GB}` | Done in t-3047: filesystem observation lives in `local_effects`, default in values; gauges re-exports them. Store keeps its disk-floor refusal; tests retain their existing compatibility-path references. |
| `settings::in_force` | `mod.rs::routed`: assembly resolves effective config from store settings; do not hide config inside a callback to settings. Done in t-3034 (`settings/opening.rs`). |
| `improve::input_text`, `push::notice_for`, `service::{State, Shared}`, `service::hosts::{forgotten_on, moved_from}`, `service::reload` and its `tests::{live, write}`, `service::console::topics`, `sends::queue_ticket_sends`, `cli::{JobStop, UntilArg, stop_jobs, CliError, Command, ActivationCommand, execute_store}` | Done in t-3055 for remaining service-facing scenarios: `store_integration/` owns the improve, push, pause restoration, host registration, board reads, delivery and stop-jobs tests, preserving assertions and read-count instrumentation. Earlier assembly slices already moved the reload/config scenarios. Store-only invariants remain in store. |
| `testing::{TempDir, temp_path, command, opt_in}` | Done in t-3056: store-owned test support includes the dependency-free hermetic helper source; store tests use `store::testing`. The relative import in `standing.rs` already resolves inside store. Shared source moves to crate-neutral dev support during extraction, never a yard dev-dependency. |
| `activations`, `improve`, `push::{PushKey, binding}`, `service::console::shelf`, `settings`, `session_age` documentation links | Done: retargeted links to owning docs or lower definitions. SQL comments mentioning push binding are not Rust dependencies. |
| `memory::Allocator`, rental `Limits`/`Failure`, worker `RelayRoute`, runner `model_id`, `sends::REPICKED` | Done in t-3047: passive records and pure parsing/constants live in values; old paths re-export the same definitions. Store imports their lower owners. |

### Reference closure after t-3056

The t-3056 worktree has zero `crate::(conductor|ports|dispatcher|config)`
matching lines, including tests, versus 150 at pre-edit ticket head
`ce5aabe743f39f74560c125f35840fffdc6b90ec`. All-`crate::` counts are 1,463
versus 1,491. The supplied local main `2ba109b1851b95a7aa2177af309b86890004e154`
still gives 87 and 247 respectively. These are lexical counts, not a
compiler-proven graph. Grouped imports and relative imports were inspected:
`standing.rs`'s `super::super::testing` resolves to store's own support.
Executable references now name store, values or the already-lowered
`local_effects`; the other matches are a milestone test's Rust source literal
and two historical SQL comments about push binding.

All test-only references listed below are now cleared: store-local fixtures
use the lower definitions directly; 13 orchestration/parser scenarios moved
to yard's `store_integration`. Rental tests use literal limits with unchanged
fake defaults. Shared decision/reach fixtures live in `store::testing`, with
compatibility exports from the old store test-helper path. Compiling `test-support`
alone preserves production durability, process-wide dropped-event counts and
uninstrumented connections: store unit tests or explicit store/scratch fixtures
opt the test process into templates, synchronous OFF and work hooks; child
binaries start opted out.

Store support includes the dependency-free `src/testing/hermetic.rs` source
directly; callers use `store::testing`, never yard's `testing`. Yard's own
`testing` re-exports that same module so it is compiled once in this library.
At extraction,
move this source and `build_env_allow.rs` into crate-neutral dev-only support
shared by yard and store (source inclusion suffices), keeping one implementation
and no yard dev-dependency. Package `local_effects` below yard with store as
planned in t-3047 and keep yard's compatibility exports. No application
operation is hidden behind a test-support callback.

#### Historical test-only references after t-3047

Paths here are relative to `yard/src/store/`. These references were deliberately
retained for piece 5 and are cleared by t-3055/t-3056, with assertions intact;
files without a `tests` suffix used the paths only inside test modules or
test-only support. The scans above reproduce current lines, not this historical
list. Compatibility references also had to be redirected before extraction.

- `cli`: `park_until/tests.rs`.
- `conductor`: `decisions.rs`, `finding_causes.rs`, `handoffs.rs`, `lessons.rs`,
  `merge_holds.rs`, `park_until/tests.rs`, `parks/tests.rs`, `reviews.rs`,
  `split.rs`, `status_notes/{pack_tests,tests}.rs`, `tokens.rs`,
  `workflow_question.rs`.
- `config`: `session_log_complete.rs`.
- `dispatcher`: `commitments/tests/repeating.rs`, `merge_holds.rs`,
  `park_until/tests.rs`, `parks/tests.rs`, `split.rs`, `tokens.rs`.
- `gauges`: `files/tests.rs`; `memory`: `events.rs`;
  `session_age`: `role_placements/tests.rs`; `worker`: `waits/tests.rs`.
- `improve`: `parks/tests.rs`; `push`: `search.rs`;
  `sends`: `board_memory_tests.rs`, `sends.rs`.
- `service`: `board_memory_tests.rs`, `parks/tests.rs`, `pause.rs`,
  `posts/tests.rs`, `testing.rs`, `work/tests.rs`.
- `ports`: `activation_host.rs`, `activations/reply_tests.rs`,
  `alerts/{batches/tests,writes_list}.rs`, `baseline/tests.rs`, `blocks/tests.rs`,
  `board_memory_tests.rs`, `builds/tests.rs`, `check_machines/tests.rs`,
  `claim_merge_turns_tests.rs`, `claims.rs`, `commitments/count.rs`,
  `conditions.rs`, `days/tests.rs`, `decisions.rs`, `fact_triggers.rs`,
  `factory.rs`, `failure_groups.rs`, `files/tests.rs`, `filings.rs`,
  `finding_causes.rs`, `finds/tests.rs`, `github_calls.rs`, `handoffs.rs`,
  `handoffs/sent_tests.rs`, `helpers.rs`, `host_serving.rs`, `improve.rs`,
  `lessons.rs`, `major.rs`, `merge_holds.rs`, `milestones/tests.rs`,
  `park_until/tests.rs`, `parks/tests.rs`, `pipeline_stats/tests.rs`,
  `posts/{edits/tests,subscription_tests,tests,thread_tests}.rs`, `quota.rs`,
  `reactions/tests.rs`, `read_only/tests.rs`, `receipts.rs`,
  `report_figures/tests.rs`, `review_trust.rs`, `reviews.rs`,
  `role_names/tests.rs`, `role_sheet/tests.rs`, `rounds.rs`, `runs.rs`,
  `search.rs`, `sends.rs`, `service.rs`, `session_log.rs`,
  `session_log_complete.rs`, `severity.rs`, `shelf/tests.rs`, `stale_parks.rs`,
  `stale_parks/backup/tests.rs`, `stale_quarantine.rs`, `standing_reports.rs`,
  `status_notes/{pack_tests,prep_tests,tests}.rs`, `stop_notice/tests.rs`,
  `testing.rs`, `tests.rs`, `tickets/tests.rs`, `waits/tests.rs`, `work/tests.rs`,
  `work_edit.rs`, `workflow_edits/tests.rs`, `workflow_question.rs`.
- `types`: `activation_host.rs`, `alerts/batches/tests.rs`, `baseline/tests.rs`,
  `board_memory_tests.rs`, `builds/tests.rs`, `check_machines/tests.rs`,
  `claim_merge_turns_tests.rs`, `commitments/count.rs`, `conditions.rs`,
  `decisions.rs`, `files/tests.rs`, `filings.rs`, `finding_causes.rs`,
  `finds/tests.rs`, `handoffs.rs`, `handoffs/sent_tests.rs`, `helpers.rs`,
  `improve.rs`, `major.rs`, `milestones/tests.rs`, `park_offers.rs`,
  `park_until/tests.rs`, `parks/tests.rs`, `pipeline_stats/tests.rs`,
  `posts/tests.rs`, `quota.rs`, `report_figures/tests.rs`,
  `role_placements/tests.rs`, `rounds.rs`, `search.rs`, `service.rs`,
  `session_log_complete.rs`, `severity.rs`, `shelf/{place/tests,tests}.rs`,
  `slots.rs`, `stale_parks.rs`, `stale_parks/backup/tests.rs`,
  `status_notes/tests.rs`, `stop_notice/tests.rs`, `testing.rs`, `work/tests.rs`,
  `work_edit.rs`, `works.rs`.
- Library `testing`: `activation_host.rs`, `alerts/batches/tests.rs`,
  `backup_copy.rs`, `baseline/tests.rs`, `blocks/tests.rs`,
  `check_machines/tests.rs`, `claims.rs`, `commitments/count.rs`,
  `days/tests.rs`, `factory.rs`, `files/tests.rs`, `filings.rs`, `improve.rs`,
  `lessons.rs`, `major/repo_rule_tests.rs`, `milestones/tests.rs`,
  `posts/{edits/tests,subscription_tests,tests}.rs`, `quota.rs`,
  `read_only/tests.rs`, `role_names/tests.rs`, `runs.rs`, `search.rs`,
  `service.rs`, `session_log_complete.rs`, `severity.rs`, `shelf/tests.rs`,
  `stale_parks.rs`, `stale_parks/backup/tests.rs`, `standing_reports.rs`,
  `status_notes/pack_tests.rs`, `store_lock/tests.rs`, `template.rs`, `tests.rs`,
  `tickets/order.rs`, `wal.rs`, `work/tests.rs`, `work_edit.rs`,
  `workflow_edits/tests.rs`. `standing.rs` also reaches it through
  `super::super::testing` rather than a `crate::` path.

Build-time inputs also cross the proposed directory boundary:
`mod.rs` includes generated `OUT_DIR/migrations.rs`; `baseline.rs` includes
`migrations/replaced.txt`; baseline tests include historical SQL/rows and
use the historical database; `marks.rs` includes `console/marks.json`.
Move migration generation to the owning crate's build script with sorted
names and rerun inputs intact. Keep fixtures and marks at explicit paths,
update CARGO_MANIFEST_DIR assumptions, packaging and source-scanning tests.
No schema edit or migration squash is part of extraction.

## Pieces to file, in dependency order

These are proposed ticket scopes, not tickets created by this job. Each
lands with all existing CI tests; none enables reduced checks.

1. **Lower shared records and primitives.** IDs, runner/git/GitHub DTOs,
   event payload closure, Clock, role/permission vocabulary, job-key parsing,
   shared constants, redaction core and token cache. Retain old-path
   re-exports. Prove serialization, masking newly held tokens, token binding,
   reference names and clock behaviour with existing owner tests. Update
   contracts.md and defining comments when definitions move.
2. **Lower pure ticket interpretation.** Pipeline schema/loader, rounds,
   Event decoding, Facts/placement/group membership, failure identity and
   workflow assessment. Remove their own imports of Config/Store/adapters
   using the passive input values from piece 1. Run every moved test file
   and affected park/review/job-end tests; preserve legacy-event handling,
   configured max-round release and status-note output. Package the closed
   values leaf only after the reverse-import audit passes.
3. **Separate configured assembly from storage.** Introduce explicit open
   options and routing/forms/hints/quota inputs. Move configured opening,
   effective-settings cache and config conversion into yard. Preserve the
   migration/backup/marker sequence above and all configured-open/reload
   tests. Run migration, store-lock, settings and routing tests in their
   owners. Do not move the SQL checks or the write transaction upstairs.
4. **Remove residual policy/render/effect edges.** Share admission/history
   readers and JobKind classifications, lower text/markdown/file-space
   helpers, isolate transcript observation, remove dispatcher open-count
   instrumentation. Keep BranchHeads' existing pre-transaction observation
   and transactional held-head recheck; don't introduce network work inside
   a transaction. Exercise workflow release, file-floor, session and report
   tests, including refusal paths. No blanket Store trait or callbacks into
   a higher module to disguise an edge.
5. **Separate test ownership and extract/measure store.** Move cross-layer
   tests to yard and store-local tests/support to the crate, accounting for
   every old full test name and new binary identity. Move migrations and
   build inputs; re-export public paths. Update CI/local executable discovery,
   nextest/archive inputs, quarantine and source-tree guards so every test
   still runs, including privileged reruns if their owning binary changes.
   No root/two-user filter may silently match zero tests.
   Then measure both test compiles and all edit cases below. If a limit is
   missed, report it to yard's role to choose different cuts; the owner's
   approval to split stands.

Each piece must leave the library buildable; temporary re-exports point down,
never back up. Tests move, not disappear or become mock-call assertions.
Before piece 5 compare platform-specific test inventories, including ignored
and quarantined identities, through an explicit old-to-new map. Normal CI,
local check and privilege reruns retain their current obligations.

## Yard-owned integration tests (t-3055)

The first slice of piece 5 moves 24 tests into `src/store_integration/`,
compiled only by yard's existing library test program (`yard`, `src/lib.rs`).
The storage crate is not extracted in this slice; compilation measurements,
crate packaging and executable discovery stay with the later slices.
Configured-opening tests already lived beside settings after t-3034; they now
share this explicit yard-owned boundary with opening/migration refusal and
service-facing scenarios. Every assertion remains, including read-count hooks,
remote-delivery refusal and concurrent placement semantics.

`store::testing::{connection, connection_mut}` is test-only fixture access
for deliberate row setup and SQLite accounting hooks, not a production SQL API.
The migration-opening fixtures discover the last migration from the fresh
database rather than reaching into the private compiled migration list. The
store-local stale-snapshot test keeps its assertions and seeds a parked event
directly; it tests transactional settlement, not dispatcher placement. All six
dispatcher/CLI orchestration and park-clock scenarios retain their real calls
in yard. Store-only migration/backup/folding invariants remain in store.
Actor hash/uid test references now use the same lower `local_effects` definitions
rather than their service re-exports. No production definition is copied.

Repeated lexical scans of local main `2ba109b1851b95a7aa2177af309b86890004e154`
found 87 named-upward and 247 all-`crate::` matching lines before this slice
(`git grep -n -E 'crate::(conductor|ports|dispatcher|config)' main -- yard/src/store`
and `git grep -n 'crate::' main -- yard/src/store`). These are line counts,
not compiler-proven edges. Repeated scans at this slice's head find no executable `config`, `service`,
`cli`, `improve`, `push` or `sends` references in store; the two push-binding
SQL comments are historical, not imports. The residual inventory above is
the earlier audit, not the current count: its relocated consumers are now
owned by this section. Remaining conductor/dispatcher compatibility paths
refer to already-lowered values or separate store-local fixtures.

All names below remain in the same binary; none is ignored, quarantined or
privileged, and no CI/local-check filter names these old identities. No CI or
local-check change is needed. Run `cargo test --lib store_integration::`
for all 24. Rows give full old and new names (not just suffixes).

| Old test name | New test name |
|---|---|
| `settings::tests::opening::configured_stores_through_two_names_take_one_lock` | `store_integration::configured_opening::configured_stores_through_two_names_take_one_lock` |
| `settings::tests::opening::the_migration_marker_stands_only_while_a_migration_runs` | `store_integration::configured_opening::the_migration_marker_stands_only_while_a_migration_runs` |
| `settings::tests::opening::t941_opening_the_store_resolves_stale_parks_once` | `store_integration::configured_opening::t941_opening_the_store_resolves_stale_parks_once` |
| `settings::tests::opening::opening_the_store_routes_a_backfilled_park_once` | `store_integration::configured_opening::opening_the_store_routes_a_backfilled_park_once` |
| `settings::tests::opening::a_job_end_is_held_to_the_split_lines_in_force` | `store_integration::configured_opening::a_job_end_is_held_to_the_split_lines_in_force` |
| `settings::tests::opening::a_split_limit_from_settings_since_changed_is_not_taken` | `store_integration::configured_opening::a_split_limit_from_settings_since_changed_is_not_taken` |
| `store::baseline::tests::open_refuses_a_store_one_migration_behind_and_leaves_it_unchanged` | `store_integration::migration_opening::open_refuses_a_store_one_migration_behind_and_leaves_it_unchanged` |
| `store::baseline::tests::open_leaves_a_rollback_journal_store_byte_for_byte` | `store_integration::migration_opening::open_leaves_a_rollback_journal_store_byte_for_byte` |
| `store::baseline::tests::open_refuses_a_store_with_an_empty_migrations_table` | `store_integration::migration_opening::open_refuses_a_store_with_an_empty_migrations_table` |
| `store::board_memory_tests::send_pass_and_nav_do_not_decode_the_boards_history` | `store_integration::board_memory::send_pass_and_nav_do_not_decode_the_boards_history` |
| `store::work::tests::registration_cleanup_preserves_placement_history_semantics` | `store_integration::hosts::registration_cleanup_preserves_placement_history_semantics` |
| `store::work::tests::registration_placement_scans_do_not_grow_with_closed_tickets` | `store_integration::hosts::registration_placement_scans_do_not_grow_with_closed_tickets` |
| `store::park_until::tests::the_stale_clock_starts_when_the_until_ends` | `store_integration::park_until::the_stale_clock_starts_when_the_until_ends` |
| `store::park_until::tests::the_day_alert_counts_from_the_park_while_the_until_is_pending` | `store_integration::park_until::the_day_alert_counts_from_the_park_while_the_until_is_pending` |
| `store::park_until::tests::a_job_end_counts_by_its_order_and_not_its_time` | `store_integration::park_until::a_job_end_counts_by_its_order_and_not_its_time` |
| `store::park_until::tests::what_happens_while_the_stop_runs_fires_the_until` | `store_integration::park_until::what_happens_while_the_stop_runs_fires_the_until` |
| `store::park_until::tests::the_until_is_written_with_the_first_recorded_stop` | `store_integration::park_until::the_until_is_written_with_the_first_recorded_stop` |
| `store::park_until::tests::a_stop_that_records_nothing_keeps_the_pending_until` | `store_integration::park_until::a_stop_that_records_nothing_keeps_the_pending_until` |
| `store::parks::tests::each_roles_improve_parks_input_holds_only_its_own_repos_parks` | `store_integration::parks::each_roles_improve_parks_input_holds_only_its_own_repos_parks` |
| `store::pause::tests::a_fresh_state_restores_the_global_and_repo_pauses_from_the_store` | `store_integration::pause::a_fresh_state_restores_the_global_and_repo_pauses_from_the_store` |
| `store::posts::tests::thread_list_reads_running_activations_once` | `store_integration::posts::thread_list_reads_running_activations_once` |
| `store::search::tests::a_taken_back_record_is_read_by_its_recorder` | `store_integration::search::a_taken_back_record_is_read_by_its_recorder` |
| `store::sends::tests::an_activation_ending_with_a_send_in_flight_keeps_its_answer` | `store_integration::sends::an_activation_ending_with_a_send_in_flight_keeps_its_answer` |
| `store::session_log_complete::tests::missing_empty_sessions_alert_once_per_role_and_resolve_when_complete` | `store_integration::session_log_complete::missing_empty_sessions_alert_once_per_role_and_resolve_when_complete` |

## Remaining test ownership and inventory (t-3056)

The second slice moves 13 tests to yard-owned `store_integration`, retaining
all assertions and real dispatcher/conductor/parser calls. Store-local tests
now import lower values instead of compatibility paths through higher layers.
The 37 yard integration tests and 1,438 store-local tests pass separately.
No production behaviour, CI selection or local-check selection changes here.
Crate extraction, binary discovery changes and measurements belong to t-3057.

[The full identity map](store-test-identities.tsv) originally recorded 1,475
store and store-integration tests at t-3056. After merging main `3168078a6`,
it has 1,520 historical/current rows, checked against all 1,504 compiled
store/integration tests on that main and all 1,506 split library tests plus
the production-runtime integration test. Rows marked `not present (added in
split)` have no unsplit identity; they record the two extraction assertions
and the feature-enabled production-runtime regression.
The 24 t-3055 tests already had their new names at that slice's start;
the preceding table preserves their earlier names. All programs were yard
at t-3056; t-3057 changes store rows to yard-store and maps the five application
contracts to their new names. Both compiled inventories were compared,
not inferred from a module filter. The following 13 are historical t-3056 moves.

At the t-3056 baseline, static source inspection found no platform-gated or
`#[ignore]` tests under store or these integration modules. Main `3168078a6`
later adds two ignored manual measurements in `store::ticket_state::tests`:
`seed_a_store_of_live_size` writes a live-sized store, and `time_a_fill` times
a store explicitly supplied by the operator. Both identities are retained,
not newly ignored by extraction. No store library identity is platform-gated;
the separate production-runtime regression requires `test-support`. This host
verified the compiled Linux lists; no macOS execution is claimed.
`backup_copy` has a platform-dependent executable lookup, not a test identity
gate. Store template's child-process opt-in keeps the same identity and
runs through its parent test. Its hardcoded exact self-filter
`store::template::tests::a_second_test_process_reuses_the_migrated_template`
must follow that test's module prefix at extraction.

The quarantine directories currently contain no entries. Neither the 13 old
names nor the moved tests are named by CI, nextest or local-check filters.
The normal library run and local module selection include them under their
new names. Root reruns select `cli::doctor::` and `ports::job_runner::live::`;
the two-user reruns select the two exact worker confined/role tests and the
separate `lane_uid` program. Those identities, platform gates and privilege
obligations are unchanged and outside the store move. No root or two-user
filter is redirected or allowed to match zero by this slice. At extraction,
retain those yard binaries and recheck quarantine and executable discovery.

| Old test name | New test name |
|---|---|
| `store::commitments::tests::repeating::a_park_repeated_after_a_move_is_not_the_stoppers_own_stop` | `store_integration::commitments::a_park_repeated_after_a_move_is_not_the_stoppers_own_stop` |
| `store::commitments::tests::repeating::a_roles_own_stop_meets_its_commitments_and_fires_another_roles` | `store_integration::commitments::a_roles_own_stop_meets_its_commitments_and_fires_another_roles` |
| `store::commitments::tests::repeating::a_roles_own_stop_starts_no_run_of_it_and_another_stop_does` | `store_integration::commitments::a_roles_own_stop_starts_no_run_of_it_and_another_stop_does` |
| `store::failure_groups::tests::a_cause_the_repos_pattern_names_groups_only_when_it_is_the_same` | `store_integration::failure_groups::a_cause_the_repos_pattern_names_groups_only_when_it_is_the_same` |
| `store::merge_holds::tests::split_holds_copy_the_complete_trigger_observation_state` | `store_integration::merge_holds::split_holds_copy_the_complete_trigger_observation_state` |
| `store::merge_holds::tests::split_holds_drop_triggers_about_parent_jobs_and_posts` | `store_integration::merge_holds::split_holds_drop_triggers_about_parent_jobs_and_posts` |
| `store::merge_holds::tests::split_holds_observe_events_and_posts_between_setting_and_splitting` | `store_integration::merge_holds::split_holds_observe_events_and_posts_between_setting_and_splitting` |
| `store::split::tests::split_keeps_repo_decision_pending_on_last_slice` | `store_integration::split::split_keeps_repo_decision_pending_on_last_slice` |
| `store::status_notes::pack_tests::the_count_leaves_out_exactly_the_saves_refused_for_workflows_names` | `store_integration::status_notes::the_count_leaves_out_exactly_the_saves_refused_for_workflows_names` |
| `store::tokens::tests::a_lane_token_is_not_issued_to_a_stopped_lane_or_a_claim_that_moved_on` | `store_integration::tokens::a_lane_token_is_not_issued_to_a_stopped_lane_or_a_claim_that_moved_on` |
| `store::tokens::tests::a_park_keeps_the_claim_so_a_token_minted_for_it_works_until_the_lease_ends` | `store_integration::tokens::a_park_keeps_the_claim_so_a_token_minted_for_it_works_until_the_lease_ends` |
| `store::tokens::tests::a_stop_revokes_the_lanes_tokens_and_keeps_the_claim` | `store_integration::tokens::a_stop_revokes_the_lanes_tokens_and_keeps_the_claim` |
| `store::workflow_question::tests::owner_card_names_each_risk_from_the_workflow_comparison` | `store_integration::workflow_question::owner_card_names_each_risk_from_the_workflow_comparison` |

## Extraction results and historical measurement stop (t-3057, D-3057-4)
The stop below is historical: D-3057-5 requires completion followed by new
paired measurements, not a decision based on the old unpaired ratios.

### Completed discovery audit (D-3057-5, original baseline)
Against merged main `e7476d657ac8`, compiled Linux inventories contain
7,398 unsplit and 7,400 split yard/store library tests. All 1,481 current-main
store/integration identities map to compiled split tests in the 1,494-row
`store-test-identities.tsv`, which retains earlier preparation-stage names.
Five contracts moved to `store_integration::source_contracts`; 1,439 store
tests retain names in yard-store and 44 application tests live in yard.
Two additions cover configured access-only and application binary version;
the store's literal-version assertion stays. No compiled test was lost.
No store test was ignored or platform-gated at that baseline; quarantine had
no entries. See the refreshed inventory below for the later manual measurements.
Workspace-wide CI list/archive/run includes yard-store via default members.
Exact template-child and both privileged worker filters each match once.
`cli::doctor::` and `ports::job_runner::live::` match 77 and 427 tests;
local `store::` and `store_integration::` select 1,439 and 44. Privileged
execution remains CI's obligation; no host users were created here.
All 37 helper, 36 build-script/selection/quarantine and 44 application
integration tests pass, as does final all-target clippy. The fixture copies
the shared build-environment rule; without it both build-script tests fail.
No assertion was weakened. Five fresh pairs per case pass: root median
12.161 / 18.735 s = **0.649x** (limit 1.20x), store including dependent yard
14.174 / 18.834 s = **0.753x** (limit 1.75x). The retained 2.10 GB store and
6.57 GB whole-build memory passes stood for that baseline; no cap was needed.
[compile-memory.md](compile-memory.md) retains every original observation.
After merging main `2bf70024f`, the historical measurements of split `b6a2e1796`
replaced that earlier pair's gate evidence: root 24.811 / 44.253 s = **0.561x**;
store including dependent yard 37.017 / 53.773 s = **0.688x**. Store test
rustc is 2,114,142,208 bytes (1.969 GiB); whole-build sampled peak is
6,277,783,552 bytes in 204.044 s. Those four gates passed; no cap was needed.
The current F-9592 refresh compares last-merged main `3168078a6` with split
`9590b22cd` plus the F-9589–F-9591 fixes: five alternating pairs per case give
root 23.447 / 36.341 s = **0.645x** (limit 1.20x), and store including
dependent yard 27.874 / 35.458 s = **0.786x** (limit 1.75x). Standalone
store test rustc is **2,036,617,216 bytes (1.897 GiB)**; the full cold split
build peaks at **6,740,951,040 bytes** in **193.055 s**. All four current
gates pass; no cap is required. Ports still needs its own decision.
[compile-memory.md](compile-memory.md) records all current and historical
observations, each rustc's CPU, start loads and cold commands.
The earlier exact local-check command, `cargo test --lib -- store:: store_integration::
--list --format terse`, listed 1,439 store and 52 application tests after that
merge (the current inventory follows below). Cargo's default members include yard-store, so no package switch is
needed. The machine-status test and all-target clippy also pass; a child
module's `use super::*` imports the parent's private `StoreConfig` use.


### Refreshed discovery audit after main `3168078a6` (F-9591)

Compiled unsplit `cargo test -p yard --lib --locked -- --list --format terse`
and split `cargo test --all-targets --locked -- --list --format terse` again,
with separate private targets. All 1,504 main store/integration tests map to
compiled split identities. The current split lists 1,454 store library tests
and 52 application integration tests, plus
`yard-store (tests/production_runtime.rs)::fixture_feature_alone_preserves_production_runtime`.
The 1,520-row map retains the historical preparation names; it adds all 15
persisted-state tests, the production-runtime test and the two already
existing extraction assertions. No test is missing, deleted or weakened.
The two manual measurements named above stay ignored, as on main. CI's
workspace list/run includes the feature-gated production-runtime test through
feature unification; standalone execution needs `--features test-support`.

A store-only local check now selects `base_branch::`, `store::` and
`store_integration::`, listing 5, 1,454 and 52 tests respectively. The existing
selection regression fails without the new base-branch choice. Root rerun
prefixes `cli::doctor::` and `ports::job_runner::live::` list 78 and 427 tests;
the template-child exact filter and both privileged worker exact filters
still match once. Quarantine has no entries. Privileged execution remains
CI's obligation. The changed selection test file passes all 18 tests, and
the feature-enabled production-runtime test passes once. The production
crate's four panic/placeholder lints remain enabled with `test-support`;
only explicitly gated fixture code allows unwrap/expect.

The same-host unsplit baseline at `500968c864701d65c01f4a05b99da03e1436b45c`
remains recorded in [compile-memory.md](compile-memory.md). D-3057-1 permits
application-owned extension traits: `StoreConfig` holds configured opening,
migration marking, opened config, split reads, daemon-run start and job end;
`StoreForms` holds `with_forms`, and crate-visible `StoreHints` holds
`with_environment_hints`. Type/module compatibility means the same re-exported
definitions, not inherent Config-taking methods. No Config/settings code may
move into yard-store, and no wrapper or callback may replace this boundary.

D-3057-2's saved move was retained. Workspace/dependency wiring, migration
build-script separation and public exports were added before the first
standalone compile. The marks asset now belongs to store, with the old console
path retained as a symlink for existing consumers. Yard keeps version, host
environment and stamp generation; its source-hash inputs now include store.
These extraction edits remain unfinished; the latest validation is below.

D-3057-3 resolves the access-only boundary: Store holds an empty-by-default
private set of repo names, with `with_access_only` and an inherent
`repo_access_only` membership lookup. Configured opening supplies that set
immediately after `open_shared`, before routing and settling. Reload still
reopens the store; no Config or file reading moved into storage. The eleven
production callers retain their names and exclusions. `start_yardd_run` is
now application-owned and passes yard's VERSION to `start_yardd_run_of`;
store-local tests pass a literal version. The binary-version assertion moved
from the waits test into `store_integration::configured_opening`.
Unconfigured job-ending fixtures use `testing::StoreTestEnd`, which calls
`end_job_within` with `SplitLimit::Held`; this is a trait, not an inherent
method that could shadow the configured application's method.

All targets passed `cargo clippy --all-targets -- -D warnings` before the
latest discovery/build-fixture edits. Standalone store execution passes
1,437 tests; focused yard execution passes 415 tests, including all 44
`store_integration` tests and configured access-only true/false/unknown
coverage. Five source/brief contract tests found during standalone execution
now live in `store_integration::source_contracts`, preserving their assertions;
the source scan includes `store/src` as well as `src` and `console`.
Harness test programs include the shared hermetic helper directly, avoiding
a harness-to-store dependency cycle. Its binary build locates the enclosing
yard manifest. Hermetic discovery recognizes `cfg(any(test, ...))` and the
shared helper's moved location. Local store-file discovery selects `store::`
and the application-owned `store_integration::` through workspace libraries.
Those latest discovery/build-fixture test edits still need execution.

D-3057-4 accepts the original 1.624x store-edit result for memory saved:
cold yard test rustc 7.251 to 5.747 GiB, root edit 14.7 to 13.7 seconds,
and store edit 5.325 to 3.945 GiB at a cost of about ten seconds. Memory
limits build concurrency; no other cut is known to avoid rebuilding yard's
tests after a store edit. The store-edit limit is now a **median of 1.75x**;
the yard-root limit remains **1.20x** and store tests remain below **3 GB**.

**Stop again on the repeated measurements.** Source `6c56c79a2` plus the
saved extraction/follow-up edits, same box/compiler/profile and appended
comments: root 20.344 / 26.073 seconds (unsplit 14.726 / 14.673), store
including yard 24.222 / 41.583 seconds (unsplit 16.707 / 16.194).
The root observations both miss 1.20x; the store median is 32.9025 seconds
versus 16.4505, **2.000x**, above 1.75x. Yard's test rustc accounts for
19.93 / 25.57 seconds after root edits and 21.17 / 36.22 after store edits;
store's library adds 2.59 / 4.64 seconds. No external dependencies rebuilt
in these combined edit paths. Store's cold test rustc is 2,100,518,912 bytes.
The prepared whole build with all test programs takes 150.551 seconds and
peaks at 6,565,208,064 bytes sampled every 0.5 seconds, below 7 GB; that
case does not require a cap. Report-only top insertions are separate from
the gate; see [compile-memory.md](compile-memory.md) for all figures.

D-3057-5 supersedes this historical stop: finish the audit and checks, then
measure five fresh pairs per case. Old unpaired ratios decide nothing.
The report-only unsplit insertion comparison is dropped. No test, assertion,
CI selection, profile or concurrency cap changed. Ports still needs its own
decision. Undo: revert this PR.

## Measurement protocol and decision gate

Run the experiment on one host/toolchain/profile before and after; the
supplied Linux `82b4d5eb3` figure is historical context, not a Mac baseline.
Use the host's build slot for every compilation, in the foreground. Prepare
external dependencies once. Record actual commit, compiler, target, profile,
feature resolution, incremental setting, Cargo parallelism and command.
Use a fresh job-local target directory for each cold workspace-artifact
case, with the same dependency-cache preparation on both sides; do not wipe
shared targets. Record largest rustc RSS and wall time separately, and total
Cargo wall time for the combined path. A wrapper's high-water RSS alone does
not identify which test crate peaked. On Linux use per-process time records;
on the Mac report time's byte units explicitly and don't combine platforms.

Before splitting, measure `yard --lib` cold and rebuild after a comment in
`src/lib.rs`, then after a comment in a store implementation. After splitting,
measure store and remaining yard test compiles cold, then combined rebuilds
after a comment in yard and after a comment in store. Restore each comment
and return to a warm unchanged build before the next case. State whether
linking and dependency recompilation are included. Under D-3057-5, use the
main commit last merged into the branch as the unsplit copy outside the
worktree, with its own target. Prepare dependencies and warm each unchanged
side before every edit. Run at least five pairs per case, both sides back to
back in one build slot per pair, alternating which side runs first. Use the
same sampler, rustc time wrapper and incremental setting on both sides;
compare the medians, recording every wall time, each rustc's user/system CPU
seconds and load average at each start. D-3057-6 requires starting the slot
in the worktree and changing to the copy inside its command. Old unpaired
ratios are history, not gate evidence.
Run tests separately from `--no-run` compile timing so execution isn't counted.

Require store's own test compile below **3 GB** (3,000,000,000 bytes; also
report GiB), and yard-root one-line paths at most **1.20 times** their
same-host unsplit wall time. D-3057-4 changes the store-edit gate alone:
the median of at least five paired appended-comment observations must be at most
**1.75 times** the same-host unsplit median, including dependent yard
recompilation. The accepted initial 1.624x buys the cold and edit memory
savings described above; do not hide dependant cost by timing only store.
Report store-only edits and split top-insert comments separately;
D-3057-5 drops the report-only unsplit top-insertion comparison.
Neither report-only probe has an edit-time gate. Also report remaining yard's
peak. Sample whole-build-with-tests aggregate RSS at least once a second;
above 7 GB, measure and apply a crate-concurrency cap and report its peak
and full-build time before merge. If a gate fails, publish figures and stop
for yard's role to decide. This does not cancel the owner-approved split.
Ports still needs its own decision. All tests remain mandatory regardless
of the benchmark result. Undo: revert the PR.

**Ports decision now: do not file an extraction ticket yet.** There is no
measured split gain. Reconsider only after piece 5 passes both limits and
shows the remaining library still needs a cut. First audit ports' own upward
closure; its estimated 2.2 GiB is not evidence. The test-selection approval
and profitability gates in crates.md remain separate from this memory gate.
