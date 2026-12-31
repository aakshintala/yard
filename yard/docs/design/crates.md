# Design: crate boundaries that make test selection honest

## One-screen plan

* **Preflight result (12-27):** the read-only profitability preflight ran.
  Neither production leaf passes: CLI client and worker each touch only five
  of the 455 landings, and even with their tests saved on every other change
  the upper bound is about 0.32 minutes (worker) and 0.20 (CLI), against 1.0.
  The whole-split replay also misses 1.0 (about 0.75 minutes at best). **No
  first crate move is scheduled.** Tickets 2 to 12 in section 7 wait for a
  later measurement to give a reason (section 3, "What would reopen this").
* **Feasibility is separate:** `yard-checks` is an optional packaging pilot,
  not the first savings-gated move and not a prerequisite. Its replay has
  only one eligible landing out of 652; **do not schedule it to test the
  one-minute bar** or spend fourteen days rediscovering that shortfall.
* **Saving and quiet period:** the savings figures are **estimates**, from
  landing counts and a CI-time mean, not measured per-change check time. No
  quiet window is reserved, because no leaf passed the preflight. Any later
  leaf that passes gets one: stop new Yard starts, drain running tickets,
  reserve two-to-four hours (estimate), one session and unchanged tests.
  Other repos continue.
* **Bar for the production pilot:** at least **1.0 minute of check
  critical-path time saved per merged Yard code change**, averaged across
  all changes, and at least ten independently eligible changes. Preflight
  must first show these are possible; then compare at least 100 changes
  over a week before and after, with no lost tests or unexplained misses.
  This pilot's result, not the optional packaging pilot, gates later moves.
* **Approval:** the owner approved the split direction (P-17000, relayed in
  P-17006). Second-role agreement is still required before filing a ticket
  that enables fewer PR tests. Code-only moves do not need that agreement.

Status: proposed, not permission to reduce a check. Ticket t-2632. Read at
`9b4ebfa44f6acd25912a4c4c3f7ebc448f206292` (2026-12-27). The preflight
(ticket t-2651, same read window) found no viable first production move, so
no crate move is scheduled and no quiet window is reserved. No code moves,
workflow change, build, test execution, or coverage deletion in these tickets.
A second role must agree to this design **before a ticket enabling reduced
PR tests is filed**. Extraction tickets may precede that agreement, but keep
full PR tests. The app workspace and t-2576's compiler settings are unchanged.

## 1. Evidence and limits

Read README.md, AGENTS.md, the module headers, contracts.md, spec.md,
journeys.md, pipeline.md section 5, ci-throughput.md sections 1 and 4,
Cargo.toml, tests/suite.rs, scripts/local-check.sh, scripts/check-select.sh,
and .github/workflows/yard.yml. The app remains outside this split.

The ticket supplies these measurements at `775bd9110c5a`: 8,666 tests and
2,791 summed test-seconds in run 52163808246; suite 1,163, service 464,
ports 318, store 236, worker 207, CLI 123 seconds. These are supplied
measurements, not a run read during this job, and summed test time is not CI
wall time. Suite is about 42%: leaving it as one unconditional target would
throw away much of the possible benefit. The earlier three-day sample
(102/220 changes touching store/types; 56 touching none of the five central
modules) is not extrapolated to a week.

No authenticated run logs or nextest per-test durations were available in
this job. Read-only `yard ticket list`, `yard status` and `yard ticket show
t-2576` supplied a live drain snapshot: eight Yard PRs open, 168 Yard tickets
open; t-2576 is still open with no result in its ticket record. No GitHub
download was attempted. Its initial samples report library-test peaks of
6.2, 6.1, 4.5 and 4.0 GB and a plain-library peak of 3.9 GB; these are supplied
observations, not measurements repeated here. No before/after settings table
was reported, and this design claims no memory saving. Recompilation/slot
reuse is measured separately in t-2636. All future runtime and effort figures
below are **estimates**, not benchmarks. The history replay counts tests,
not seconds.

## 2. The existing graph and the cuts

An arrow means “imports or calls”, not “is depended on by”. The current
crate:: inventory is in [crates-graph.md](crates-graph.md), with concrete
source witnesses and the treatment of test-only edges. It explains the
26-name rough cycle in the ticket; a comment referring to a module is not a
production dependency. Neither that lexical scan nor a module name is a
safe selector. In particular, store -> conductor -> store, store -> ports
-> store, config -> store -> config, service -> cli -> service, and
worker -> service -> worker are genuine cycles witnessed by code.

Cut these *families* of edges, not just the first import the compiler names:

| Current dependency and witness | Cut and new owner |
|---|---|
| `store/asked.rs` imports `conductor::ParkReason`, matches `dispatcher::UNPARKED`; `conductor/event.rs` imports store `Cause`, `Causes`, `EventRow`, `ReviewKind` and port values | Move persisted event payloads, park/report values, row identifiers and event-name constants into contracts. Keep the event's defining doc comment with the moved definition and update contracts.md. Event interpretation/folding shared by reads and writes goes below both, not into the conductor. |
| Store methods accept config and orchestration objects (`store/alerts.rs`, `brief_facts.rs`, `builds.rs`, `status_notes/`) | Store methods take owned domain inputs/options, not `Config`, `Shares`, a live port or a service. Move orchestration, rendering and policy decisions to engine/roles/service. Keep SQL, atomic checks and writes in the store domain. |
| `ports/git/mod.rs` returns `store::GateResult`; job-runner signatures use job/worker types | Move result/description/order/protocol values into contracts. Port API owns traits/errors only. Live, remote and fake implementations no longer share one production module tree. |
| `config/console.rs` uses `store::FileKind`; config uses conductor pipeline values, ports job kinds and `service::backup_push::Destination` | FileKind, pipeline schema, job-kind and destination value parsing go into contracts/config. Validation of an adapter-specific capability is passed in at application assembly; config parsing cannot invoke service or SQL. Preserve deny-unknown-fields and all validation errors. |
| `service` imports CLI helpers extensively; activations/briefs/config/worker also reach `cli` | Move request/response DTOs and error codes down to contracts; pure time/markdown/path/format helpers down with their tests. Move command execution that opens the store or runs a conductor into service/engine. CLI retains argument parsing, client transport and output rendering. Service may not depend on CLI, even through a facade. |
| `ticket_body.rs` imports console `heading` and `section` | Move the shared markdown section functions into contracts' text module; both callers depend on it. No duplicate parser. |
| Worker config matches `service::workers::REFUSED`; service starts workers and imports runner functions | Move wire constants/messages to contracts. Service takes a worker-control trait from api. Assembly injects remote/live runner implementations. Worker imports neither service nor CLI. |
| `conductor` and `dispatcher` refer to one another's values; settings invokes dispatcher/store | Both orchestration modules initially stay in engine. Move only shared records/options down. Config reload/application stays in service; parsing and validation stay in config. No forced scheduler split in this plan. |
| `brief` reaches store, while store reaches brief/improve/status-note formatting | Persist facts/row types below both; move formatting and joins used only to assemble a brief to roles. Pass immutable facts into renderers, not a trait that hides a callback into roles. |
| `ports` reaches activations/briefs/conductor/worker and config; session age takes a Clock | Move assembly out of api. The clock trait and age primitive go into contracts; api may re-export Clock. Adapters use api/config/contracts/harness, never engine/service/roles/CLI. |
| Store reads/join helpers cross table groups | Move shared row/value definitions into contracts. A cross-domain transaction is an explicit db transaction passed to domain methods by engine/service, not a second connection. A cross-domain SQL query has a declared dependency on each domain schema it reads (see below). |

Every extraction audits `use`, qualified paths, re-exports, macros,
`include!`, build-time inputs and callbacks, not just crate:: matches.
Traits are for genuine effects (clock, code host, git, runner, worker
control); do not invent an all-purpose Store trait to hide dependencies.
Changing Rust ownership must not change a wire shape, event name, migration
ordering, transaction boundary, permission, or the single-writer rule.

### Store is not one base crate

There is still one SQLite database and one writer. Split ownership as follows:

* **db**: connection/open/locking, transactions, migration runner, backups at
  migration, errors, SQL helpers. It depends on contracts, not config or a
  particular store domain. Application converts configuration to OpenOptions.
  Migrations remain one centrally ordered set; a migration selects everything.
* **board**: posts, topics, replies, reactions, decisions, commitments, lessons,
  journals, files, roles and read markers. The decision lifecycle's invariant
  checks stay beside its SQL. These are not conductor implementations.
* **factory**: tickets, works, claims, passes, jobs, reviews, parks, event
  append/read, handoffs and lane sessions. A stored event is a contracts value,
  not a dependency on engine. Pure event folding used by board reads is shared
  below the domains. Admission/dispatch and brief assembly move upstairs.
* **ops**: job/build/host samples, quota/spend, CI verdict/failure observations,
  receipts, reports and backup/maintenance records. Keep report queries with
  the tables they read or declare their schema dependencies explicitly.

No `yard-store` umbrella may be the normal import of every consumer. Use
`Board`, `Factory` and `Ops` handles over a shared db/transaction. A temporary
`Store` compatibility facade in yard is acceptable **only while all tests
still run**. Remove it from production consumers before selection.

A read that joins factory and board belongs in a named upper query module
with both dependencies, not an undeclared SQL string in board. Domain SQL
must declare external tables/views, triggers and user-defined functions as
selection edges. Shared triggers and schema changes select all domains.
Without that rule, Cargo's graph alone would miss a failure: sharing SQLite
is a real dependency. If an operation cannot be separated without changing
atomicity, keep that operation and its tests together and widen the graph;
accept less saving, never weaken the invariant.

## 3. Target crates and extraction order

[layers.md](layers.md) says which layer owns each job and proposes three more
crates for the table below: `rules`, `words` and `commands`. The crate plan
decides them.

Names below are short for `yard-<name>`, except the existing `yard` and
`harness`. Each lives below yard/ in the existing workspace. The following
is the intended dependency DAG; transitive dependencies need not be written
again in every Cargo.toml. Unit and crate-local integration tests live with
their owning crate. dev-dependencies count for test selection too.

| Crate | Direct dependencies within the workspace | What stays here |
|---|---|---|
| checks | none of yard's production crates | Script, install text, workflow/report-format and console fixture contract tests |
| contracts | none | IDs, events/rows/options, protocol DTOs, shared pure text/time values, Clock |
| config | contracts | TOML schema, defaults, pure validation and reload diff |
| api | contracts | Git/code-host/runner/worker-control traits and errors |
| db | contracts | Connection and migration infrastructure |
| board, factory, ops | db, contracts | Three SQL domain libraries described above |
| adapters | api, config, contracts, harness | Live/remote git, code host and job execution |
| engine | factory, board, ops, api, config, contracts | Conductor, dispatcher, sync/import/export/base-branch coordination |
| roles | board, factory, ops, api, config, contracts | Activations, briefs, sends, stand-up, improvement and status notes |
| worker | adapters, api, config, contracts, harness | Worker, runner, update helper |
| cli | api, config, contracts | Argument parsing, RPC client and rendering, not local command execution |
| service | engine, roles, board, factory, ops, api, config, contracts | RPC/console handlers, push and daemon lifecycle |
| yard | service, worker, cli, adapters | Composition root and the existing executable entry points |
| engine-journeys | engine, factory, board, ops, api, config, contracts, adapters (test dependencies) | In-process conductor journeys |
| service-journeys | service and its dependencies, adapters (test dependencies) | In-process socket/console journeys |
| binary-journeys | yard (test dependency plus explicit executable input) | Tests that really require the assembled binaries |

Cross-domain query dependencies discovered during extraction add DAG edges
and widen selection. An edge that would make a cycle means the query moves
up; do not make a second store or split the transaction. Test support is a
small dev-only library or local modules, never a production dependency. It
must not depend on yard and quietly drag the whole graph into every test.

### Optional feasibility pilot: checks, not the savings gate

The checks extraction is technically bounded, but the replay already rejects
it as the first savings-gated move. It is **deferred by default**, not ticket
1 of the production split and not a reason for a repo-wide pause. It may be
filed separately only for a reviewed packaging/fixture-isolation purpose,
with its own cost approval. Its success criterion is unchanged inventory,
meaning and fixture isolation, **not** one minute per merged change. Passing
that technical criterion authorizes no further extraction or reduced tests.

If separately approved, extract the 18 file modules listed in section 4 into
one test-only workspace
crate with one integration binary. No production source moves. Introduce a
repo-root fixture helper rather than pretending the new CARGO_MANIFEST_DIR
is yard/. Include the existing hermetic command/temp helper without pulling
in yard; its optional yard-binary builder must not be called in this crate.
Preserve every assertion, fixture, platform gate and subprocess isolation.
Update the test-file ownership guard for the new workspace member and keep
full PR CI, lint and quarantine checks. This is one bounded mechanical PR,
not a CLI/service untangling ticket disguised as a first step.

Why consider this only as a packaging pilot: it has no production dependants;
its candidate paths changed in 34 of the week's 652 landings (about five a
day), but only one landing is independently checks-only under the conservative
fallback. On that landing the estimated test share is 2.8%; the weekly mean
is still 99.85%. It fails the ten-eligible-change requirement **now**. Even
eliminating that one check cannot plausibly earn one minute averaged over
455 code landings. Do not reserve its two-hour window or a fourteen-day
measurement to test a savings claim the replay has already ruled out.

### First savings-gated move: none nominated

The section 7 read-only preflight examined both production leaves, CLI client
first (144 weekly CLI-directory touches, plus 42 touching cli.rs) and worker
second (54 directory touches). Neither passes, so **no production move is
nominated and none is scheduled.** Its result is in section 7.

A leaf must change often, have few reverse dependants, save time without
later extractions, fit one mechanical PR and one session's four-hour quiet
limit, and pass the preflight bound. A crate with temporary callbacks into its
old owner is not independent. No broad contracts/store/adapters preparation is
authorized to discover whether a leaf is viable, and the full target DAG's
savings are never a leaf's result.

The sections that follow still describe the target and its order, but they
are not a plan to start. They apply only after a later measurement gives a
reason (see "What would reopen this" below).

Once a production leaf passes its gate, the order is: extract remaining
contracts/api values and cut reverse imports; config; db and one store domain
at a time; adapters; engine/roles; CLI/worker/service and the composition root.
Retain old public paths by temporary re-exports during moves, without
permanent umbrella imports. Crate moves keep full tests until their
dependency audit is done.

### What would reopen this

Nothing in this document justifies a move on its own. A move is reconsidered
only when a measurement shows that smaller crates make builds clearly faster
or cheaper, which the preflight's test-time figures cannot show:

* t-2636's recompilation measurement, if it shows that a crate split would
  cut rebuild time for a common change by a clear margin; and
* t-2576's memory measurement of compiling the tests: its completed
  [study](compile-memory.md) supplies 6.93 GiB for unsplit yard's cold test
  compile at `82b4d5eb3`, but every smaller-crate peak remains unmeasured.
  t-2932 used its allowed design fallback: [store-crate.md](store-crate.md)
  names the upward references and five preparation/extraction pieces because
  cutting them is not one reviewable move. This is reason to prepare a
  memory experiment, not evidence that extraction meets the slot limit.

For the memory route, keep every CI test and measure store and the remaining
library on the same host, cold and after one-line edits in each. Stop if
store's test compile is not below 3 GB, a yard-root edit exceeds **1.20x**
its unsplit baseline, or the median of at least five paired store edits, including
dependent yard, exceeds **1.75x** its same-host unsplit median (D-3057-5).
A temporary store crate is allowed
only as that full-test experiment, not as the permanent selection umbrella
forbidden in section 2. No ports extraction ticket is justified yet: require
store's measured pass and a remaining bottleneck first. The reference audit
and preparation do not authorize reduced checks or waive second-role approval.

The t-3057 extraction captured an unsplit same-host baseline at
`500968c864701d65c01f4a05b99da03e1436b45c`. D-3057-1 permits yard-owned
extension traits for Config-taking methods and preserves the same type/module
definitions; the former inherent-impl compatibility stop is resolved.
After resuming the saved move, D-3057-3 closed access-only lookup with a
plain set of repo names supplied at opening; daemon-version assembly also
stays in a yard-owned extension trait. D-3057-4 accepts the first 1.624x
store-edit result for memory saved: cold yard test rustc 7.251 to 5.747 GiB,
root edit 14.7 to 13.7 seconds, and store edit 5.325 to 3.945 GiB at about
ten seconds' cost. Memory limits concurrent builds; no other cut is known
to avoid rebuilding yard's tests after a store edit. Only that store-edit
gate changes to 1.75x median; yard-root remains 1.20x and store remains
below 3,000,000,000 bytes. Ports still needs its own decision. Undo: revert
the PR.

On `6c56c79a2` plus the resumed edits, store's cold test rustc is
2,100,518,912 bytes (1.956 GiB); the complete cold build with all test
programs takes 150.551 seconds and samples a 6,565,208,064-byte peak every
0.5 seconds, below 7 GB. No concurrency cap is required by that measured
case. But the repeated root append paths take 20.344 / 26.073 seconds
against the saved unsplit 14.726 / 14.673; both miss 1.20x. Store append
paths take 24.222 / 41.583 seconds, median 32.9025 against 16.4505,
**2.000x**, above the amended 1.75x. Yard's test rustc takes 21.17 / 36.22
seconds after store edits; store's library takes 2.59 / 4.64. The dependent
yard test compile remains the time bottleneck.

D-3057-5 supersedes that historical stop: the old unpaired ratios cannot
decide the gate. The original compiled-inventory audit mapped all 1,481
store/integration tests at main `e7476d657ac8`, retaining historical names in
1,494 identity rows. The refreshed audit after main `44f184e5f` maps all
1,532 unsplit identities to compiled split tests, with 1,482 store tests,
52 application integration tests and one feature-gated production-runtime
regression. Its 1,548 map rows retain history and explicitly name the three
split-only additions. Main's two ignored manual store-state measurements
remain ignored, not omitted from the map; no store library identity is
platform-gated. Exact privileged and template-child filters still match;
quarantine is empty. A store-only local check includes the literal-main scan
alongside both library filters. The focused helper, fixture, discovery and
44 store integration tests pass, as does final all-target clippy. New paired
measurements use main `e7476d657ac8` against split `838530cc5` plus these
follow-ups, with five alternating pairs per case, one slot per pair, warmed
private targets, individual wall/CPU/load records and median comparison.
The unsplit top-insert comparison is no longer required. No assertion or test
was removed or weakened; these figures authorize no later extraction or
reduced checks.

The earlier five pairs passed: root medians were 12.161 s split versus 18.735 s
unsplit (**0.649x**, limit 1.20x); store including dependent yard was
14.174 s versus 18.834 s (**0.753x**, limit 1.75x). Those observations and
their 2.10 GB store and 6.57 GB whole-build results remain historical.

After merging main `2bf70024f0ea4c3bd21372bd25b01cd1947aeebd`, historical
measurements compare its unsplit archive with split `b6a2e1796`. Five
alternating pairs per case, warmed private targets and one slot per pair give
root medians 24.811 s split / 44.253 s unsplit (**0.561x**, limit 1.20x),
and store including dependent yard 37.017 / 53.773 s (**0.688x**, limit 1.75x).
Store test rustc peaks at 2,114,142,208 bytes; the complete cold split build
samples 6,277,783,552 bytes and takes 204.044 s. All four gates pass; no cap
is needed for that historical head. The historical F-9592 refresh uses
main `3168078a6ddbc23d44e57c05b0da38b1ec83c1c6` and split `9590b22cd` plus
F-9589–F-9591 fixes, after all checks. Five alternating pairs per case give
root 23.447 / 36.341 s = **0.645x** (limit 1.20x), and store including yard
27.874 / 35.458 s = **0.786x** (limit 1.75x). Standalone store test rustc is
**2,036,617,216 bytes**; whole cold split peak **6,740,951,040 bytes**, taking
**193.055 s**. Those four gates passed without a cap. The F-9777 gate
evidence uses main `44f184e5f3f9aafe1232020037ba407a699937e8`
and split `e8313f201` plus the release-path/documentation fixes. Five
alternating pairs per case give root 15.260 / 25.099 s = **0.608x** (limit
1.20x) and store including yard 18.892 / 27.836 s = **0.679x** (limit 1.75x).
Standalone store test rustc peaks at **2,199,965,696 bytes**; the whole cold
split peak is **6,788,411,392 bytes**, taking **195.984 s**. All four gates
passed at those commits without a cap. D-3057-9 retains these pairs across later
main merges unless this ticket changes the crate boundary, dependencies,
features or build profile; one final cold split sample checks the close memory
gate. The final F-9789 cold sample (`3d29a6a4780d` plus the fix) peaks at
**6,757,351,424 bytes** in **122.723 s**, below 7 GB without a cap; store test
rustc peaks at **2,252,554,240 bytes**. Every observation,
start load, command and per-rustc CPU record is in
[compile-memory.md](compile-memory.md). These results finish this memory
experiment, not the separate approval or evidence needed for a ports cut.

Tickets 2 to 12 remain unfiled on the preflight's evidence. Reconsider a move
only with the applicable measured result above; do not treat the unmeasured
memory estimates as a passing profitability or memory gate.

## 4. Every suite test keeps an owner

Current suite is not all end-to-end: `end_to_end.rs` explicitly runs a
conductor with an in-memory store and fakes. A filename is not evidence that
a real process is necessary. Do not delete or replace its assertions with
mock-call assertions. Split the test programs without losing cases.

| Current suite modules (including nested files) | Destination and selection rule |
|---|---|
| `build_script`, `build_version`, `check_lane_script`, `check_select_script`, `check_tests_script`, `ci_split_script`, `console_contract`, `copy_role_conversations`, `file_size_report_script`, `install_first_build`, `macos_due_script`, `macos_install_users`, `merge_check_script`, `quarantine_check_script`, `quarantine_skips_script`, `repo_checks_script`, `runner_units`, `slow_job_script` | checks; no production dependency needed. The apparent `yard::cli` in ci_split_script is fixture JSON, not a Rust import. Map every script/workflow/deploy/console fixture path each reads; source-tree scan tests also depend on the tree and run on source changes. Held selection/workflow inputs still force full tests. |
| `end_to_end` (all children except `lost_hub_live`), `descriptions`, `job_end` (all children except `build_end`), `job_lease`, `position_fold`, `tools_gone` | engine-journeys. Preserve fake runner/code-host/git behaviour; initially keep the remaining groups whole, not selected by test name. `lost_hub_live` and `job_end/build_end` go to binary-journeys because they use a real supervisor/CLI. Share their unchanged World fixtures through dev-only support. |
| `card_zone`, `host_zone`, `reports_zone`, `commitment_time`, `service` except its binary-using children | service-journeys, tied to service, engine, store domains and adapters as used. Keep `service/starter_role`, `service/slots`, `service/slot_wait` and `service/slot_measure` whole in binary-journeys: they start the CLI. |
| `job_cost`, `job_stop`, `process_clock`, `time_zone` | binary-journeys: despite their in-process setup, these modules run real `yard` or `yardd`. Do not narrow them to a time helper or service-only dependency. |
| `unit_file` | config crate tests, with an explicit worker-config schema and deploy/INSTALL.md input; until the worker schema is lowered, also select on worker. |
| `credential_socket`, `masked_post`, `test_isolated_script`, `wait_reconnect`, `yardd_check_path`, `yardd_check_sweep`, `yardd_fiber_end`, `yardd_memory`, `yardd_push`, `yardd_standup_chair` | binary-journeys initially. Tied to the complete assembled binary dependency closure, not just the subsystem suggested by the filename. A later extraction needs an input/behaviour audit before narrowing. Memory, credential flow and real process recovery remain real-process tests. |
| `binary_version`, `restarts` (all children), `slot_restart_window`, `yardd_start` | Always run on every code PR, including a checks-only PR. Keep complete modules as the initial cross-boundary startup/recovery safety set, not one newly invented smoke assertion. |
| `lane_uid` (already a separate program) | Keep its separate root/lane-user execution, always on code PRs; preserve CI's executable lookup after crate moves. It is included in the binary-journeys count in the replay; runtime policy always selects it. |
| suite's `every_test_file_is_in_a_program`; support/freer, hermetic, own_process, roles_d, team | Keep an exhaustive ownership/registration guard across all new crates. Preserve shared support and process isolation; support input changes select every consumer. No orphan file can silently disappear. |

The same audit applies inside src, not only to suite. `src/worker/tests*`,
`src/cli/tests*` and `src/ports/job_runner/live/tests*` use binary-building
fixtures; initially move these groups whole into binary-journeys, preserving
their fixtures and assertions. Other source files that call `yard_binary()`
or use `CARGO_BIN_EXE_*` send their tests there too (for example
service/server/bound_token_tests and service/console/tests/command). Keep
pure neighbouring tests in their owner crate only after auditing shared
fixture calls. This avoids a dev-dependency on yard that would reconnect
every library's tests through the composition root. Tests of private helpers
can stay unit tests, but then their executable input is still an explicit
binary-journey selection edge; privacy is not a reason to omit that edge.
The replay conservatively counts these entire groups with binary-journeys.
`cli::doctor` is also an identity-sensitive group even while it stays in a
library: its root rerun follows it whenever ownership changes.

### Root and two-user reruns are separate coverage obligations

The ordinary nextest inventory is not the complete coverage inventory.
`.github/workflows/yard.yml` currently resolves `yard --lib` to `LIB_TEST`:
`as_root` reruns `cli::doctor::` and `ports::job_runner::live::` there;
`two_users` runs these two exact libtest identities as well as lane_uid:

* `worker::tests::confined::a_job_launched_through_the_worker_and_runner_cannot_read_the_workers_token_or_environment`
* `worker::tests::role::a_role_runner_run_as_its_own_user_is_driven_and_messaged_by_the_named_one`

Moving a test out of that binary while retaining those invocations is a
coverage loss: libtest can succeed with **zero matched tests**, and looking
only for `skipped:` does not catch that. No move may land with this gap,
even while every ordinary PR test still runs.

Every move affecting these groups, including doctor, must update **both**
the main job's cargo-JSON executable lookup and the PR `root` job's archive
lookup in the same PR. Maintain an explicit privilege-rerun map of old
identity to new `(package, target/binary-id, full test name, user context)`.
Resolve every owning binary, not just the former yard library; a group split
across binaries produces multiple invocations. A missing, ambiguous or stale
binary ID is a failure, never a fallback to the old `LIB_TEST`. Keep lane_uid's
separate binary lookup and execution too. Treat lookup/filter updates as
necessary move wiring, not a change to any test's meaning or privilege.

Before **each** root/two-user invocation, list that binary's matching tests
with the same exact names/filters and quarantine exclusions. Compare against
the recorded pre-move, platform-specific privileged inventory through the
rename map: every expected identity must match once. Require a nonempty
match for each required root group and **both** exact worker identities;
zero matches fails the job even if libtest would return success. Keep the
normal lane_uid inventory nonempty too. After execution require the complete
expected identities to have run and passed in their designated user context;
zero executed tests, a missing result, a failed binary or `skipped:` fails.
Quarantine exceptions remain explicit and checked against the full inventory;
an empty required privilege group is an error, not an implicit exemption.

Preserve root/lane/socket-user setup, the existing environment and
`YARD_TEST_BINARY_BUILT=1` handoff, working directory/fixture resolution and
socket-group permissions; no test builds cargo as root. Always run these
privileged sets on code PRs and main, regardless of the crate selector.
Record ordinary and privileged-context counts separately so a normal-user
pass cannot stand in for a missing root or confinement run.

Before any affected extraction, a **separate CI-safety prerequisite ticket**
must extend the existing `tests/ci_split_script.rs` tests (or their checks
crate destination) with lookup/rename fixtures, an old-binary/zero-filter
match that must fail, one of the two exact worker identities absent that
must fail, and missing execution/skip outcomes that must fail. Land the guards
while the old binaries still exist, then capture the move's baseline. This
keeps new guard assertions outside code-only moves; those moves update only
identity/path expectations, not test meaning. This design-only correction
changes no workflow or executable test today. Matching privileged inventories
and passing the prerequisite guards gate the adapters, worker, CLI/doctor
and assembly moves, not just the later reduced-selection ticket.

Before moving a module, record its old fully-qualified tests and their new
identities. Compare the **full** inventory before/after, allowing only that
explicit rename map. Maintain journey-tests.md's coverage links in each move
PR. A single integration crate may still hold multiple modules; initially
run that whole crate. Finer per-case tagging is not needed to get started.
For checks and service tests, input paths include shell source, workflow
YAML, runtime fixtures, embedded briefs, console assets, install text and
source files read at runtime, not merely Cargo imports.

## 5. Selection, reports and the safety net

On a PR, diff both names of renames/deletions against the merge-base with the
base revision actually being checked. Resolve changed paths to crate owners
and declared non-Rust inputs, then select each owner **and the transitive
reverse dependency closure**, including test/dev dependencies. Add the
always-on set. Production binary changes also select every test that runs
that executable. Runtime/SQL/input edges augment Cargo metadata; they never
subtract from it. No user-editable label or test-name heuristic can narrow
this graph.

Fail closed to every test when the base/diff/metadata/input map is absent,
unreadable, empty unexpectedly, or disagrees with the checked head. Unknown
paths, workspace manifests/lockfiles, build scripts, toolchains, features,
shared support, migrations/schema/trigger changes and selector/report/
quarantine/workflow edits initially force full tests. A newly added crate
with no registered owner is unknown. Renames check old and new owners.
Keep the existing proven docs-only skip separate; the replay intentionally
does not credit it. A brief, fixture or document read by a test is an input,
not automatically skippable documentation. App tests keep their current
policy. No per-crate feature build is trusted until workspace feature
unification has been checked; ambiguous feature changes run everything.

The build makes an immutable selection manifest containing head, base,
selector/map version, changed paths, roots, reverse edges, always-on tests,
quarantine exclusions and selected nextest test IDs. Archive, list and run
use identical packages, target/features/profile and filter. Partition the
**selected** inventory across the existing four parts. Empty partitions
upload valid empty reports/outcomes; an unexpectedly missing partition is
not a successful empty partition.

Keep `check`, `build`, `tests (1)` through `tests (4)`, `lint`, `root`, the
macOS job names and the existing required `yard/ci`/`yard/review` statuses
where configured. The section 4 privileged-rerun inventory is an additional
always-on input to `root` and main: moving binary IDs or filters requires
its same-PR lookup updates and fail-closed nonzero-match/execution guards.
`check` remains always-running, with unchanged failure,
cancellation and artifact rules. Keep yard-junit-linux and main-compatible
workflow/job identities. Each crate move changes binary IDs deliberately;
update identity/quarantine mappings and main baselines before selecting less.
Do not forgive an old identity as a newly named failing test by guesswork.

`merge-parts.py` validates exactly one result for every selected,
non-quarantined test and no extra result. It receives the selected list,
not the full workspace list; otherwise omitted tests would be called lost
results. Keep the full inventory separately for quarantine validation:
`--check-listed` must check every quarantine entry against **all** tests,
not just the selected crates. Initially build/list all targets if needed to
obtain that trustworthy inventory. This may save test time without saving
compile time. Mark intentional omissions in the selection artifact, never
as successful JUnit testcases. Maintain old report-reader compatibility or
change the reader before publishing the new report shape. A missing/stale
manifest or failed listing fails check, never quietly selects zero tests.

On **every main merge**, run the complete workspace test inventory, all
suite groups, root/lane-user checks and normal platform gates. Preserve the
current main macOS schedule; do not substitute selected tests for it. A PR
selection does not change the existing quarantine policy or what counts as
a known main failure. First implement shadow selection: full PR tests still
run and the artifact says which ones would have been omitted.

Count a **miss** when a failure on the full run was omitted by the selected
PR set and is not the same already-failing-on-main identity. Record PR/head,
base, main merge, full identity, selector version and responsible edge;
classify introduced/interaction/flake/unknown after replay at the PR head.
Unknown counts provisionally as a miss, not as success. Publish weekly
misses, attributable regressions, selected/full test counts, summed test
seconds, wall time and time-to-fix. On the first unexplained omitted failure,
restore full PR tests globally, file its missing-edge fix, and require a
second role to agree before narrowing again. Known flakes and unrelated
main failures are reported separately, not silently discarded. No new
selection ticket is filed until the initial second-role agreement is recorded.

### Local check

The **live** yard.toml check runs source scans, fmt and clippy, plus app tests
for app changes; it runs no server tests. `local-check.sh` and
`check-select.sh` exist but are not the live configured command. Section 4
of ci-throughput.md is corrected with that distinction in this PR.

Once extraction makes selection reliable, propose using the **same crate
selector** locally, with receipt identity including base and selector/map
version. Do not revive top-level module filters. Run cheap selected unit
and crate-local integration tests locally; retain real-binary/restart/root
journeys in CI rather than duplicating the slow suite in each lane. An
unknown path runs full tests in CI and the local conservative fallback
configured for that repo; it must never be reported as “selected tests
passed” when nothing ran. Adding server tests to the live local check is a
separate measured/configuration change, not part of the extraction or
permission implicit in this document. Keep scans/fmt/clippy/app policy.

## 6. Read-only weekly replay

The replay covered **every one of 652 first-parent landings**, not a
hand-picked sample: a hypothetical checks-packaging-stage estimated share and
a final-stage estimated share for each. The checks column
is retained as evidence for rejecting it as the first savings-gated move;
it is not a recommended first production stage. No production pilot was
nominated, so none needs its own same-window replay (the 12-27 figures in
section 7 are that preflight's). Window is the seven days ending
at the read commit's timestamp, 2026-12-27 21:06:53Z. There are 455 landings
touching yard/src or yard/tests. “Landing” includes squash merges (the normal
merge method) and direct commits; PR identity was not fetched.

Method: `git log --first-parent` in that window, and `git diff-tree -r` for
each commit's paths; read source only. Count literal `#[test]` attributes
at the read head: 6,746 under src, 1,733 under tests, 181 under harness =
8,660. Include platform gates and even source attributes not enabled here;
this is an **estimated inventory**, not 8,660 executed Linux tests. Current
source is used as a fixed denominator for all historical changes; no claim
is made that every old head had the same tests or boundaries. Removed/unknown
modules and mixed unknown paths fall back to 100%.

Estimated weights assigned by intended source owner:

| Owner | Test-count estimate | Owner | Test-count estimate |
|---|---:|---|---:|
| checks | 121 | contracts | 65 |
| config | 258 | api | 22 |
| db | 36 | board | 522 |
| factory | 692 | ops | 137 |
| adapters | 548 | engine | 1,064 |
| roles | 768 | worker | 63 |
| cli | 168 | service | 1,182 |
| yard | 1 | harness | 181 |
| engine-journeys | 1,112 | service-journeys | 337 |
| binary-journeys | 1,329 | shared support | 54 |

Attribution rules: source modules use section 3; api takes port mod.rs and
fake.rs attributes, adapters the remaining port files (this rough rule is
not an audited trait-test partition). db takes store mod/error/helpers/
migrate/baseline/migration_checks/store_lock/guard; board takes the board
families in section 2, ops the observation/report/build/host/CI families;
remaining store attributes go to factory. Update-helper goes to worker;
shared text/time/subjects/templates/accounts/gauges/memory go to contracts.
Test modules use section 4, including its real-binary exceptions and the
binary-using source test groups. Source files outside those groups with a
literal `yard_binary(` or `CARGO_BIN_EXE` send all their test attributes to
binary-journeys too; shared testing helpers remain always-on support.
Include shared support on every selection.
Weights are approximate future ownership, not a licence to move domain
assertions merely to get that percentage. In particular existing CLI tests
whose execution moves server-side must follow it and widen the estimate.

For paths: code uses those owners; the 18 test module paths use checks;
recognized script basenames with a matching checks module use checks.
Unknown scripts, deploy/console paths, app/docs/brief/configuration files,
Cargo/build/selector/workflow/quarantine inputs and migrations take full
fallback. A checks change still runs the always-on recovery/start modules,
lane_uid and support (estimated 124 attributes). Full split takes section 3's reverse
closure and always adds checks, because source-scan tests read the tree.
No credit is taken for avoiding compilation, app work or a docs-only skip.

| Population | Optional checks-only pilot, estimate | After full split, estimate |
|---|---:|---:|
| Mean share per landing, all 652 | 99.85% | 95.37% |
| Median share | 100% | 100% |
| 90th percentile share | 100% | 100% |
| Landings with fewer tests | 1/652 | 61/652 |

These pessimistic figures are useful: a safe crate graph does not guarantee
large savings. A store foundation change still reaches almost everything;
mixed source/docs/fixture changes frequently trigger fallback. The full
split estimate assumes the reverse-import cuts succeed; discovered runtime
edges and relocated command tests may make it worse. A later proven path
map can reduce fallback, but cannot be credited before review. Do not turn
2,791 seconds into a wall-time forecast by multiplying these percentages:
tests have different durations and CI uses partitions. Reweight the replay
with a full nextest inventory/duration artifact when one is available. Any
resulting time is still an **estimate** until measured in shadow mode.

The always-on set includes lane_uid even for a checks-only landing; the
replay's count weights include it once, not once per user identity. Percentages
estimate the ordinary workspace inventory, not privileged-context executions:
all section 4 root/two-user reruns remain additional always-on work. Their
counts must be recorded separately and their duration included in preflight
and measured check time; this attribute-count replay credits no saving from
moving or omitting those reruns.

## 7. Conflicts, cost and a stop rule

| Stage | Estimated PR effort/conflict exposure | How to keep it bounded |
|---|---|---|
| checks | One mechanical PR; low source conflict, shared Cargo/suite registration edits | Keep one test binary; explicit root helper; no selectors turned on |
| contracts/api/config | Several small PRs; medium/high import and public-type conflicts | Move one value family at a time, re-export old names temporarily, preserve serialized literals |
| db/board/factory/ops | Several PRs; highest exposure because 230 landings touch store | No schema rewrite; keep migration paths stable until separately mapped; move one table family, no behavioural cleanup |
| adapters/worker | Separate PRs per adapter then worker; medium/high | Wire protocol first, keep live/fake contract tests together |
| engine/roles | Separate PRs after store cuts; high active orchestration exposure | Keep conductor+dispatcher together, no scheduling redesign |
| CLI/service/assembly and journeys | Several PRs; high helper/import and fixture conflicts | Lower shared helpers first, server execution moves before frontend extraction; journey inventories matched per move |
| shadow/activation | Small source change but highest check-policy risk | Held selector paths, explicit second-role approval, full rollback switch |

### Quiet windows: drain, move, resume

Each move is performed by **one session inside Yard**, not parallel authors.
It moves code/tests only, plus the required manifests/imports/ownership
registration; no assertion, test meaning, fixtures' behaviour or production
behaviour changes. Use the same platforms/features/quarantine state to list
before and after: test counts must match exactly, with each identity matched
by an explicit old-to-new map. If that cannot be shown, the move is not done.
No weakened assertions or new replacement tests can make up a missing case.

For **every** row above: stop admitting new Yard work, not all conductor
passes (already-running tickets must still finish review/check/merge).
Running Yard tickets merge before the move starts; other repos continue.
Refresh the running/open branch list immediately before announcing the
window. Freeze waiting tickets and hand-written Yard PRs too. Merely waiting
for a conflicting branch while new work starts cannot create a quiet window.

A held-active ticket must be settled into a stopped waiting state without
removing its hold. An unresolved running or held-active ticket postpones the
move; it never widens permission to merge it.

All other open Yard tickets may wait. In particular `t-2576`, `t-2636`,
`t-2618`, `t-2619`, `t-2620`, `t-2629`, `t-2630`, `t-2631` and `t-2637`
wait unless they have started by the refreshed drain read. Pure app tickets
also wait during a Yard window; this is a repo-wide admission pause, not a
server path filter. Waiting work resumes against the new main. For an
**unpushed disposable** branch it may be recreated/rebased onto that main;
for any pushed branch merge main normally, **never rebase**. Old public path
re-exports reduce source conflicts, not git conflicts.

Stage-specific window plan (all times **estimates**, after draining):

| Move | Must merge first, in addition to the refreshed running list | Waiting work most likely to need its import/path map | Quiet budget |
|---|---|---|---|
| optional checks pilot, only if separately approved | Active script/suite/CI branches, especially t-1732 and t-2604 if still active | t-2637; stopped t-2419/t-2420 keep their holds | 2 hours; abort at 4; not scheduled by default |
| contracts/api/config, one value family per move | Active callers across CLI/service/store/worker; t-1970/t-2251/t-2561 if still active | t-2576, t-2618, t-2629 through t-2631 | 2–3 hours per family; abort at 4 |
| db/board/factory/ops, one table family per move | Active store readers/writers; t-2003/t-2152/t-2204/t-2434/t-2594 if still active | t-2619, t-2621, t-2622 through t-2626 | 3 hours per family; abort at 4 |
| adapters, then worker, separately | Active runner/protocol branches; t-2251/t-2550/t-2608 if still active | t-2576, t-2606, t-2636 | 2–3 hours each; abort at 4 |
| engine, then roles, separately | Active orchestration branches; t-1739/t-2152/t-2567 if still active | t-2188/t-2350, t-2629 through t-2631 | 3 hours each; abort at 4 |
| CLI/service/assembly, one prepared helper or module family per move | Every refreshed running Yard branch, including console/app integration branches | t-2613 through t-2616, t-2620; all other waiting consumers | 3 hours per family; abort at 4 |

Preparation (import audit, path map and mechanical patch) happens before the
window; no behavioural repair is bundled into it. Review and full CI count
inside the quiet budget; **estimates may be wrong**. If a family cannot be
moved, checked and reviewed within four hours, abandon that attempt before
merge, resume admissions and split it smaller. Do not land a half-move to
meet the clock. The drain itself targets two hours (estimate); if it takes
longer, postpone rather than promising a same-day window. After the full
check/review passes and the move merges, resume Yard starts and send the
mapping to every waiting branch. This design does not itself pause anything.

### Preflight before any savings-pilot quiet window

This is read-only work, not fourteen days of speculative paired builds.
Use a full-run duration artifact through a role with access; if it is absent,
report which artifact is needed and leave the candidate unapproved. For each
candidate, replay the week's complete changed paths against **its actual
intermediate graph**, including full fallbacks and privileged always-on runs.
List independently eligible landings and the quiet-window scope/cuts.

Reject before filing a move if fewer than ten independently eligible changes
exist. Also compute an optimistic upper bound: add the *entire full-check
critical-path duration* for each eligible change, give every other change
zero saving, and divide by all merged code changes. If even that bound is
less than 1.0 minute, reject without a quiet window or before/after campaign.
Then estimate selected critical paths from the actual duration inventory,
including build/lint/root/report floors. Require a credible estimate above
the bar, not merely the optimistic bound, and a one-PR/four-hour import cut.
Do not treat summed test-seconds divided by four as measured check wall time.
The checks pilot already fails the eligibility screen; do not measure it to
try to pass this gate.

#### Result of the 12-27 preflight (ticket t-2651)

Scope: the seven days ending 2026-12-27 21:06:53Z (section 6's window), 455
landings touching `yard/src` or `yard/tests`. All figures are estimates except
the CI times. Two rules were applied. Section 6's rule counts a Markdown file
as a full run. A kinder rule counts Markdown outside `yard/src` and
`yard/briefs` as selecting nothing, and `app/` paths as selecting nothing.
Under the kinder rule the console, brief, deploy and script paths select their
owner instead of everything. The owners were assigned by path, roughly: all
store files other than the db ones count as `factory`.

Measured CI time: 54 successful full pull request runs of `yard.yml`, from
the first job's start to the end of `check`, have a mean of 8.3 minutes. The
slowest test part averages 4.9 minutes and the mean part 3.8. Test time: the
`yard-junit-linux` report of run 52180544057 adds up to 3,352 s, of which
`src/worker` tests are 6.6% and `src/cli` tests 3.2%.

| Candidate | Landings touching only it | Eligible? | Upper bound, own changes | Plus skipping its tests on every other change, at most |
|---|---:|---|---:|---:|
| CLI client | 5 (section 7 asks for 10) | No | 5 × 8.3 / 455 = 0.09 min | 0.11 min |
| Worker | 5 | No | 5 × 8.3 / 455 = 0.09 min | 0.23 min |

The "at most" column assumes the leaf's tests were split perfectly evenly
across the parts. Both candidates fail the ten-change screen and the 1.0-minute
bound even before any dependency cut.

Whole split, section 6's rule: the mean share of tests is 93.5% over these 455
landings (95.37% over all 652).

Whole split, the kinder rule: about 78% of test time, median 79%. That is
about 0.75 minutes a change at best, with even parts, so the whole split also
misses 1.0.

Why the whole split saves little: 375 of the 455 landings also change a
Markdown file, which section 6 counts as a full run; and a change to the
store, engine or shared types still reaches most tests.

Conclusion: neither production leaf is nominated, no quiet window is reserved,
and no measurement campaign is run. A leaf or whole-split proposal needs a
new reason (section 3, "What would reopen this") before any of section 3's
order is revisited.

### Continue only for minutes saved by the production pilot

**Primary bar for that first viable production move: at least 1.0 minute of
check critical-path time per merged Yard code change saved**, averaged over **all** code changes, including full
fallbacks and zero-saving changes. It is not one minute per selected PR,
not summed test-seconds and not runner queue time. A code change is a
landing with a non-documentation executable/test/build/config input; keep
the definition fixed before collecting the baseline. Report app-only work
separately and also include it in the repo-wide aggregate so workload mix
cannot manufacture a win.

Only after a candidate passes preflight and is extracted, measure a seven-day
pre-move baseline and seven post-move days, at least
100 merged code changes in each; extend the window if necessary. Keep the
runner class, compiler/profile, partition count, quarantine state and feature
set fixed. Pair full and shadow-selected checks at the **same exact head**
for those changes; use a detached measurement workflow only after the
second-role policy agreement, with full checks still required. Before that
agreement, reconstruct selected partition time from full reports as an
**estimate**, not measured selected wall time. For each paired head,
`full check elapsed - selected check elapsed` is the net saving in minutes:
include archive/build, report/list/quarantine, upload/download and the
slowest selected partition, not just test execution. Sum and divide by all
merged code changes, once per landing; exclude rerun and runner-queue time
from that denominator and report them separately. Keep local-check wall
time as a second column; do not add simultaneous local and CI times twice.
Report median, mean, p90 and fallback rate, with separate cold/warm builds.

Require matching inventories/meaning, zero unexplained omitted failures,
at least ten independently eligible PRs and no greater than 10% median
local-check/build regression. Before/after raw means alone are not proof:
use paired same-head deltas to distinguish a workload/cache change from the
split. This is the bar for continuing the broad extraction, not permission
to switch off full PR tests. Recompilation findings from t-2636 remain a
separate attribution in the report.

The optional checks package is not this pilot and is already ruled out as
the savings gate. The owner's approved direction is made concrete as a
read-only nomination screen, one viable production pilot, then a measured
continuation decision. If no candidate passes preflight, stop **before**
code moves. If the production pilot misses 1.0 minute, stop further moves
and return its result for a decision. Do not relax fallback, change the
population or delete tests to manufacture a pass. Retain/revert a useful
mechanical extraction by review, not by silently weakening the bar. The
second-role agreement still precedes **filing** any activation ticket.

## Tickets to file, in order

None of tickets 2 to 12 is filed now. Ticket 1 is done. The list stands as the
order to follow if a reason from section 3 reopens the work.

1. **Read-only production-pilot preflight: done (t-2651, 12-27).** Neither CLI
   client nor worker passes section 7, so the design stops here, as it
   directed. The result is in section 7. Tickets 2 to 12 are not filed.
   Re-open only with a reason from section 3, "What would reopen this".
2. *(Not filed; waits on the reason above.)* **Land privilege-rerun guards before any affected extraction**, a separate
   CI-safety ticket as section 4 specifies. Fail closed on absent binaries,
   zero matches, either missing exact worker test or missing/skipped execution,
   on both main and PR root paths. Capture extraction counts after this lands.
3. **Extract only the nominated viable production leaf**, one session/PR,
   within its quiet budget, without changing test meaning or required checks.
   Preserve ordinary and privileged inventories; include section 4's main/PR
   executable lookup updates and zero-match/execution guards for any affected
   doctor, live-runner or two-user tests. No later split may be needed to
   make this leaf independently useful.
4. **Measure that production pilot in shadow**, preserving full required CI.
   Publish before/after identity maps, paired same-head check minutes and the
   complete population/fallback denominator. Only a measured section 7 pass
   authorizes tickets 5 onward; policy agreement precedes any measurement
   workflow that can run fewer tests, even when it is not a required check.
5. **After the gate: lower remaining shared contracts and port APIs, then
   config**, one value family per ticket, with defining docs, serialized
   literals and incoming/back-edge audits. Skip work already in the pilot.
6. **Extract db, then board, factory and ops**, separate table-family tickets;
   preserve SQL/transaction/runtime edges, migrate associated tests and remove
   the production umbrella store dependency.
7. **Extract remaining adapters, then worker**, preserving protocol values
   and fake/live assertions, with no compile-profile change. Each affected
   move updates main's cargo-JSON and PR root's archive binary lookups, root
   filters and both exact two-user names through section 4's map; privileged
   counts must match and zero-match/execution guards must pass.
8. **Extract engine and roles**, lowering brief inputs, keeping dispatcher
   with conductor and moving in-process engine journeys with coverage maps.
9. **Complete CLI/service separation and assembly**, moving service journeys
   and preserving real-binary/start/restart/root tests. CLI/doctor ownership
   changes update both privileged lookup paths and root filters in that PR,
   with nonzero matching/execution and unchanged privileged inventories;
   preserving lane_uid's lookup alone is not enough.
10. **Build fail-closed selector/report/quarantine support in shadow**, with
   reverse dev/runtime/SQL edges, immutable manifests, complete inventories,
   full-main miss accounting, stable names and a rollback switch.
11. **Record second-role agreement before filing activation**, resolving any
    changed graph or policy. It can occur earlier and is also required before
    filing the reduced measurement workflow described in ticket 4.
12. **Only then file activation of reduced PR tests**, with the measured
    threshold report and zero unexplained misses. Separately decide and
    measure fast crate-selected server tests in the live local check.

The optional checks packaging PR is outside this dependency chain and stays
unfiled unless separately approved for its technical purpose. If approved,
it preserves all 18 modules' assertions/counts, fixture-root semantics,
hermetic isolation and registration guard; it does not start ticket 4's
fourteen-day savings campaign and cannot authorize tickets 5 onward.
