# Pipeline rules: simplification plan

Audit, 2026-12-27. A snapshot: it is not kept up to date.

Source commit: `fc6c401a1e91e272d250cab147ee4d4422babac8`. All source positions below refer to that commit, not to the eventual document commit.

## Ten findings, worst harm first

These are ordered by the harm of the failure, not by confidence or by the order of the proposed PRs. **Shown** means the stated source behaviour was read through; it does not mean an incident was observed in production. **Suspected** is deliberately not a finding of a production failure. The test described for each item is a proposed proof, not a test run in this audit.

1. **F1 — A failure in one repo can stop an unrelated repo's fix.** **Shown:** `yard/src/conductor/drive/ci_fix.rs:206–280` reads `events_since`, matches test names and ancestry, but never checks the other ticket's repo; `yard/src/store/events.rs:415–443` selects all tickets. Sequence: repo A records test `x` failing; repo B fails a test also called `x` within six hours; their commits are unrelated; B's fallback CI repair parks as a shared failure (`ci_fix.rs:131–140`). Smallest fix: limit the evidence to B's repo before testing ancestry. Keep the shared-failure brake. Proof: extend `yard/tests/end_to_end/ci_fix.rs:186` with the same test name in another repo; the public conductor result must send the fix, not park. **Suspected:** how often this affected real tickets; a store report would settle that.
2. **F3 — An unread comparison can be treated as proof of a relationship.** **Shown:** `yard/src/conductor/drive/ci_fix.rs:241–265` uses `unwrap_or(false)` on ancestry reads, and `branch_commits` returns no answer on errors or after 500 commits (`:286–309`). Also, push recovery compares `tree(...).ok()` values (`yard/src/conductor/drive/pr.rs:793–803`), making two errors compare equal when the parent-shape predicate passes (R401). Sequence: related heads fail the same test but ancestry is unread, allowing shared-failure parking; separately, a candidate rebuild passes the parent-shape check but neither tree can be read, allowing equality without tree evidence. **Suspected:** caller-visible harm for each partial-ancestry case and paired-tree failure. Smallest fix: represent unknown explicitly; neither unrelated ancestry nor equal trees is established by failed reads. Keep both guards and the existing bounded recovery policy. Proof: fake-port public-path cases fail ancestry once, then read related/unrelated successfully; a separate push-recovery case fails both tree reads and must not preserve review/check evidence as a proven rebuild.
3. **F4 — An arbitrary overlap-chain limit can miss a dependency cycle.** **Shown:** `yard/src/conductor/drive/overlap.rs:242–252` returns false after 64 links, just as it does for a terminated chain. Sequence: follow 64 open overlap waits; the link back to the deciding ticket is later; the candidate is not rejected on this ground. **Suspected:** a reachable cycle after all the ranking, park and review predicates in `overlap_ahead` are applied. Smallest fix if reproduced: treat an exhausted traversal conservatively, or detect visited ids; do not remove the timeout or the one-repair escape. Proof: exercise the public conflict path with a long chain and mixed review ranks, not just the private traversal. A short acyclic chain must still wait normally.
4. **F9 — A lost review can cost two live sessions even though only one verdict counts.** **Shown:** `yard/src/conductor/drive/lost_hub.rs:118–147` permits the retry after an unconfirmed session stop and returns `may_still_run`; `drive/run_job.rs:784–790` closes the old verdict first. Sequence: lose the hub; it comes back; closing the old session cannot be confirmed; run the bounded retry. This is an intentional liveness/cost trade, not grounds to remove verdict fencing. **Suspected:** the frequency and additional spend. Smallest fix: share the recovery observation/accounting, keeping the one retry, exact session id, token maxima and late-verdict refusal. Proof: hub recovery with a refused stop still retries once; the old job cannot submit a verdict after restart.
5. **F5 — Two CI-repair policies look like one retry budget but are not.** **Shown:** the fallback path in `yard/src/conductor/drive/ci_fix.rs:22–203` admits one repair until CI passes, whereas the configured `fix_ci` node in `drive/fix_ci.rs:24–119` counts rounds, including blocked work, and handles a flake rerun separately. Sequence: the same failed head enters different pipeline shapes; the count, park and next job differ. This is maintenance harm, not proof of an incorrect run. Smallest fix: share failure/log acquisition, keeping the two admission policies explicit and their counters distinct. Proof: keep the fallback tests in `yard/tests/end_to_end/ci_fix.rs` and the graph-node tests in `fix_ci.rs`, including blocked, flake, spend and round-limit cases.
6. **F6 — The same failed job is interpreted by several overlapping classifiers.** **Shown:** `yard/src/conductor/drive/run_job.rs:766–1066`, `context_full.rs:37–45`, `dispatch_stop.rs:20–42` and `lost_hub.rs:21–34` read different combinations of final text, stderr, usage and handoff. Sequence: one failure has both a quota/context signal and a lost/no-result signal; precedence determines its retry and whether a dispatch stop is counted. **Suspected:** any particular wrong double count; no such incident is established here. Smallest fix: one immutable failure observation passed to the existing policy decisions; preserve their order and scopes. Proof: a small table of public runner outcomes with overlapping signals, including a valid handoff followed by a process kill.
7. **F8 — Slot recovery cannot safely be reduced to “retry environment errors.”** **Shown:** `yard/src/conductor/drive/slot_wait.rs:73–103` requires the timeout's own job key and one of eight recorded transient causes; `:11–60` separately checks restoring, zero capacity, free capacity and turnover. Sequence: a job reports environment failure after a recorded slot timeout; it waits without consuming the ordinary job retry; a similar disk or memory failure must park. Smallest fix: name one slot-recovery decision shared by callers, retaining the recorded-evidence test. Proof: existing `yard/tests/end_to_end/slot_waits.rs` cases plus mismatched-job and non-transient-cause controls. No cap changes.
8. **F7 — The role can be told about the same stuck CI through several clocks.** **Shown:** `yard/src/conductor/drive/conditions.rs:18–249` tracks both `ci:<repo>` and `ci-queued:<repo>`; `yard/docs/design/parks.md:72–77` explicitly retains CI and stall notices together. Sequence: a required check stays queued; the ticket and repo thresholds expire; more than one notice can be appropriate. **Suspected:** which notices are redundant in practice. Smallest safe change: share the pending-check observation and clock presentation, not suppress notices or merge their lifetimes. Proof: queued-to-running, running-to-stalled, new-head and last-holder-cleared cases keep their specified notices and recipients.
9. **F10 — Admission wiring is repeated, inviting one host to miss a future guard.** **Shown:** `yard/src/service/pass.rs:143–163` and `:245–265` construct the same gated runner for local jobs and other-host checks, with important differences in slot pools and host-check identity. Sequence: a guard field is added; one construction changes and the other does not; future launches may differ accidentally. The last step is **suspected**, not an observed omission. Smallest fix: one constructor for the common fields with explicit route-specific arguments. Proof: keep local and host-check slot, pause, spend, stop and review-pool tests; do not move or remove the last admission check.
10. **F2 — Close safety is split between the event fold and the selector.** **Shown:** `yard/src/conductor/position.rs:137–162` checks both no-progress counters before close, but `position/fold.rs:247–292` treats `CloseRequested` as a new repeated-event run and clears the same-head counter. Sequence: ordinary work reaches a repeat threshold; a close request is appended; folding resets both old runs; selection can reach after-merge. The initially suspected blocked-close case is therefore **not established** for that sequence. The maintenance harm is that a selector-only refactor can miss this contract. Smallest fix: preserve the fold and selector together and add a regression only if existing tests do not cover it; do not reorder safeguards on this evidence. Proof: public-event position cases at both thresholds followed by close, with no-close controls that still park. **Suspected:** whether unusual later event sequences create a separate problem; a complete writer/recovery trace and that fixture would settle it.

## Scope, evidence and counting

This is a plan, not an authorization to remove a safeguard. It changes no product code, test, setting, live record or other design document. It files no fixes. It audits the owner's factory only. Settings values and defaults belong to t-2358; test deletions remain held by P-15741. A configurable rule is still inventoried here; its key is not audited or retuned.

The inventory unit is an independently meaningful decision to stop, delay, repeat, reroute or alert. Payload variants which share exactly one decision are listed together in that row, not counted again as separate rules. Earlier summary rows are retained as entry points to later leaf rows: where their source ranges overlap, they describe the same rule at different call boundaries, not additional independently removable rules. Row ids are reference ids, not a total of independent policies. Pure formatting, event serialization, cached facts and adapter forwarding are not additional rules. Called code outside the requested directories is cited where necessary to identify a boundary, not treated as permission to redesign the dispatcher, store or harness.

**Shown** rows identify a complete leaf decision read here, or an explicitly cited existing test read here. **Suspected** rows identify source-backed candidates whose whole caller/recovery path is not proven here. For each suspected row, the named test family is the place to settle it: read that fixture and trace its caller before consolidation; if its behaviour still requires execution, use the command below. A test-file reference is a footprint/verification target, not a claim that every test in that file was read or passed. In particular, no test was run.

Path abbreviations, used only to keep the tables readable:

- `C/` = `yard/src/conductor/`; `D/` = `yard/src/conductor/drive/`.
- `S/` = `yard/src/service/`; `V/` = `yard/src/service/server/`.
- `E/` = `yard/tests/end_to_end/`; `Q/` = `yard/src/conductor/position/tests/`.
- `U/` = `yard/tests/service/`; `A/` = `yard/src/activations/`.

Each source cell is a `file:line` anchor at the source commit. `P` and `T` name the production and test footprint in the ledger below. Footprints are physical lines including comments and blanks, not executable-statement counts. Several rules deliberately share a footprint. **Do not sum rows** or mistake the footprint for removable lines: deleting one rule does not delete its shared caller or tests. Estimated net removals are given only in the PR plan. `not found` means no incident was established from the inspected comments, design passages and targeted history; it does not assert there was none.

Verification commands below are **not executed**. For a future implementation job, run the narrowest applicable command through that job's `yard slot run`, from `yard/` (with the documented open-file limit on the Mac):

- Pure conductor decisions: `cargo test conductor::position` or the narrower module, such as `cargo test conductor::rounds`.
- Conductor fake-port paths: `cargo test --test suite end_to_end::<file_stem>::`.
- Service boundary paths: `cargo test --test suite service::<file_stem>::`, or the source module, such as `cargo test service::gate`.
- New regressions should extend an existing fixture at the fastest public interface. Retain all existing tests. No broad-suite run is proposed.

## Rule inventory

Every verdict is about the rule, not about whether its implementation can share a helper. **Keep** is mandatory for a merge, review, permission or spend guard. Doubt also means keep. A named merge target below merges implementation/observation only unless explicitly stated otherwise; no row proposes weakening one of those guards.

The `P` footprint is the cited source module's entry in the ledger; `T` is the named test file's entry there (plus inline tests in that source module). These are shared envelopes, not an attribution of every line to the individual rule. The dependency column names the decisions this rule reads, precedes or overrides. A provenance of `not found` is intentionally weaker than a guessed incident. A **suspected** verdict remains keep until the specified fixture and caller trace settle it; no execution is claimed.

### Position, rounds and job recovery

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R01 | **Shown:** finished tickets stop selecting work; `C/position.rs:134`. | not found | Q/pipeline.rs | precedes R02–R04 | Keep: terminal boundary. |
| R02 | **Shown:** repeated position events park no-progress; `C/position.rs:136`. | not found | Q/rounds.rs | precedes R04 | Keep: spend/loop brake; F2's close resets the old run. |
| R03 | **Shown:** repeated checks of one head park; `C/position.rs:151`. | not found | Q/rounds.rs | precedes R04, reads R42 | Keep: no-progress brake. |
| R04 | **Shown:** merged or explicitly closed work selects after-merge; `C/position.rs:162`. | pipeline.md, already-on-main policy | Q/ci_merge.rs | follows R02/R03 | Keep: close cleanup, not merge approval. |
| R05 | **Shown:** a removed pipeline parks rather than guesses a new graph; `C/position.rs:164`. | pipeline.md graph identity | Q/pipeline.rs | R06 | Keep: persisted progress must remain interpretable. |
| R06 | **Shown:** a pending stop/changed worktree head redirects the walk; `C/position.rs:175–182`. | not found | Q/pipeline.rs | before normal graph progress | Keep: preserve work and stop intent. |
| R07 | **Shown:** an in-progress or owed merge repair runs before ordinary graph work; `C/position.rs:183–191`. | conductor-holes.md | Q/ci_merge.rs | R43/R44 | Keep: do not abandon a merge in progress. |
| R08 | **Shown:** owed workflow repair precedes ordinary nodes; `C/position.rs:192`. | workflow permission policy | Q/pipeline.rs | R67 | Keep: permission boundary. |
| R09 | **Shown:** a closed unmerged PR parks rather than recreates it; `C/position.rs:199`. | not found | Q/ci_merge.rs | R04 | Keep: external close intent. |
| R10 | **Shown:** an owed CI ruling is applied before another CI repair; `C/position.rs:207–221`. | parks.md rulings | Q/ci_merge.rs | R50/R60 | Keep: preserve recorded ruling scope. |
| R11 | **Shown:** merge refusals are bounded and may require a main refresh; `C/position.rs:233–271`. | conductor-holes.md | Q/ci_merge.rs | R71/R72 | Keep: merge/spend guard. |
| R12 | **Shown:** merge needs a ready PR snapshot and rejudges its checks; `C/position.rs:245–266,447–456`. Here `trusted` means snapshot readiness, not review identity. | not found | Q/ci_merge.rs | R69/R70 remain separate review guards | Keep: merge readiness/check guard. |
| R13 | **Shown:** an explicit park node selects its reason, with a distinct plan-review explanation; `C/position.rs:417–434`. | pipeline.md graph contract | Q/pipeline.rs | R05/R20 | Keep: do not invent an edge. |
| R14 | **Shown:** environment findings park before spec-gap or ordinary fix; `C/position.rs:343–347`. | review-rounds.md | Q/rounds.rs | precedes R15/R16 | Keep: don't spend a model on host repair. |
| R15 | **Shown:** spec-gap findings ask for a ruling before more fixing; `C/position.rs:350–354`. | review-rounds.md | Q/gap_ruling.rs | follows R14 | Keep: builder may not decide the requirement. |
| R16 | **Shown:** findings deemed stuck stop an ordinary fix loop; `C/position.rs:358–365`. | review-rounds.md | Q/rounds.rs | precedes R17/R18 | Keep: spend brake. |
| R17 | **Shown:** an all-surveyor open-finding set parks rather than starting an ordinary fix; `C/position.rs:366–383`. | review-rounds.md surveyor policy | Q/surveyor.rs | R16/R18 | Keep: review outcome, not interchangeable with empty findings. |
| R18 | **Shown:** round acknowledgement/ruling controls another owed round; `C/position.rs:384–415`, `C/rounds.rs:69`. | t-1106 in rounds header | Q/round_limit.rs | cannot override R19 | Keep: spend/ruling guard. |
| R19 | **Shown:** absolute round maximum still stops acknowledged work; `C/rounds.rs:69–86`. | round-limit amendment; history `07dc80c54` | Q/round_limit.rs | R18 | Keep: absolute spend guard. |
| R20 | **Shown:** graph-node round limits can park their own loop; `C/position.rs:437–440`. | pipeline.md node limits | Q/pipeline.rs | R18/R19 | Keep: don't replace scoped limits with one counter. |
| R21 | **Shown:** ordinary and fix_ci round-alert thresholds differ; `C/rounds.rs:8–67`. | rounds header, review-rounds.md | Q/rounds.rs | R18/R60 | Keep: spend alert; do not retune settings here. |
| R22 | **Suspected:** diagnosis is bounded and needs its saved work before advancing; `D/steps/build.rs`. Settle through diagnosis fixture and save-failure caller. | review-rounds.md diagnosis | Q/diagnose.rs | R23/R64 | Keep: bounded work and loss prevention. |
| R23 | **Shown:** a build adopts completed unrecorded work but unchanged work parks nothing-built; `D/steps/build.rs`. | pipeline.md recovery | Q/pipeline.rs | R24/R96 | Keep: no duplicate build or empty progress. |
| R24 | **Suspected:** check failure admits a bounded repair rather than unlimited builds; `D/repair.rs:14`. Trace repair caller and fixture. | conductor-holes.md repair | E/check_failures.rs | R23/R40/R41 | Keep: spend brake. |
| R25 | **Suspected:** earlier repair still running is waited out; `D/repair.rs:208`. Trace adoption and restart fixture. | not found | E/merge_repairs.rs | R24/R96 | Keep: duplicate-work fence. |
| R26 | **Suspected:** repair save/reset keeps work before another attempt; `D/repair.rs:572`. Trace failed save and relocation cases. | not found | E/merge_repairs.rs | R07/R24 | Keep: unrecoverable work risk. |
| R27 | **Shown:** an old job at another head or no-longer-trusted reviewer job is not adopted; `D/run_job.rs:94–235`. | identities.md; pipeline.md recovery | E/models_and_titles.rs | R36/R69 | Keep: review/head guard. |
| R28 | **Shown:** recorded handoff can be authoritative despite a killed process; `D/run_job.rs:766–962`. | conductor-holes.md superseding handoff policy | E/models_and_titles.rs | before R32 | Keep: result preservation, not generic retry. |
| R29 | **Shown:** only matching recorded transient slot failure becomes a slot wait; `D/slot_wait.rs:73–103`. | worker.md slot waits | E/slot_waits.rs | R98/R99 | Keep: evidence-qualified recovery, F8. |
| R30 | **Shown:** explicit job stop wins over handoff/retry, including stop while launch queued; cleanup records available cost and parks stopped; `D/run_job.rs:435–470,1191–1254`. | history `5bbc78a6a` | E/slot_waits.rs | R28/R91/R95 | Keep: permission/stop boundary. |
| R31 | **Shown:** blocked outcomes separate environment, denied, main-red and suspected-flake treatment; `D/run_job.rs:850–962`. | parks.md blocked classifications | E/ruled_parks.rs | R14/R29/R32 | Keep: different recovery authority. |
| R32 | **Shown:** retry classifier gives limit/quota/context/unfinished/refused/instant/no-verdict signals ordered treatment; `D/run_job.rs:963–1066`. | models.md retries | E/models_and_titles.rs | R33/R34/R35/R37 | Keep policies; merge observation only into F6's immutable failure observation. |
| R33 | **Shown:** only build/fix stderr's harness compaction failure gets one fresh-context retry; `D/context_full.rs:37–126`. | models.md context policy | inline D/context_full.rs | R32/R34 | Keep: spend guard and signal origin. |
| R34 | **Suspected:** unfinished/no-result/cut and resume-refused retry scopes are bounded separately from quota; `D/run_job.rs:1000–1066`. Trace retry-chain scope with overlapping signals fixture. | models.md | E/models_and_titles.rs | R32/R33 | Keep: no generic retry budget. |
| R35 | **Shown:** lost hub waits and renews lease, then attempts exact session stop before bounded retry; `D/lost_hub.rs:54–170`. | history `449a48a96`, `af3872252` | E/models_and_titles.rs | R36/R95 | Keep: liveness plus spend boundary. |
| R36 | **Shown:** lost reviewer verdict closes before recovery can retry; `D/run_job.rs:784–790`. | identities.md verdict fencing | E/placed_reviews.rs | R27/R35/R69 | Keep: late old verdict must not count. |
| R37 | **Shown:** repeated pre-model failures stop an entry on its execution host/node, model progress clears it; `D/dispatch_stop.rs:20–153`. | models.md amendment 2026-12-11 | inline D/dispatch_stop.rs | R32/R38 | Keep: spend brake; observation may join F6, policy must not. |
| R38 | **Shown:** no usable model waits on quota/dispatch stop or parks host-fit, with distinct causes; `D/pick.rs:104–170`. | models.md M6 | E/models_and_titles.rs | R37/R39 | Keep: permission/review/spend admission. |
| R39 | **Shown:** pick rereads revision, not-harness marks and dispatch stop at start; `D/pick.rs:195–220`. | move.md marks, models.md | E/models_and_titles.rs | R38/R90 | Keep: last-moment eligibility fence. |

### Checks, overlap and CI

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R40 | **Shown:** local fix-first needs attributed failures and main-clear evidence; `D/checks.rs:32–47`, `D/check_repeat.rs:86`. | repos.md local fix first | E/fix_first.rs | before R41 | Keep: routing on evidence, not regex alone. |
| R41 | **Shown:** failed check distinguishes branch-only/repeat, merge grant, unchanged/ruled repair, base timeout/main-red and host failure before admitting another repair; `D/checks.rs:847–1062`. | order.md red-main rule; D-241-1 | E/check_failures.rs | R24/R40/R42/R77/R212–R214 | Keep: don't fix main on an unrelated ticket or grant unbounded repair. |
| R42 | **Shown:** deterministic/repeated named failures avoid another main merge; unnamed failures have bounded escape; `D/check_repeat.rs:106–170`. | t-1226 recorded failure identity | E/check_repeat.rs | R41/R57 | Keep: loop/spend guard. |
| R43 | **Shown:** conflicting pushed-path overlap waits on one eligible better-ranked ticket; `D/overlap.rs:67–112,176–240`. | conductor-holes.md §4 | E/merge_overlap.rs | R44/R45/R49 | Keep: distinct from merge lock and spend cap. |
| R44 | **Shown:** predecessor merge/close/park/timeout ends overlap and grants one repair escape; `D/overlap.rs:114–169`. | conductor-holes.md §4 | E/merge_overlap.rs | overrides fresh R43 selection once | Keep: liveness fence; don't merge into generic wait. |
| R45 | **Shown:** overlap traversal rejects a chain reaching self but stops after 64 links; `D/overlap.rs:242–252`. | not found | E/merge_overlap.rs | R43/R44 | Keep cycle guard; F4 settles exhausted traversal. |
| R46 | **Shown:** conflicts entirely generated take main and regenerate rather than model-repair; `D/generated.rs:14–156`. | pipeline.md generated files | E/merge_generated.rs | R07/R43 | Keep: branch work/save checks remain. |
| R47 | **Suspected:** mixed merge conflicts get repair with the appropriate review invalidation; `D/repair.rs:230`. Trace resolved-tree and resume fixtures. | conductor-holes.md | E/merge_repairs.rs | R07/R46/R65 | Keep: review guard. |
| R48 | **Shown:** group waits for members before judging main-vs-fix; at most two check-only fixes; `D/group_check.rs:20–145`. | D-1738-1 | E/group_checks.rs | R14/R41/R42 | Keep: review and spend guard; ordinary repair is not this counter. |
| R49 | **Shown:** no required CI job starts a missing-check window, except overlap suppresses it; `C/drive.rs:805–829`, `D/conditions.rs:595`. | pipeline.md CI missing | E/ci_wait.rs | R43/R44 | Keep: absence is not success. |
| R50 | **Shown:** fallback CI failure admits one repair before green resets it; `D/ci_fix.rs:22–203`. | repos.md fallback CI repair | E/ci_fix.rs | R51/R52/R53/R58 | Keep: distinct spend policy from R60. |
| R51 | **Shown:** unread/unavailable failed logs park no-log rather than invent a fix; `D/ci_fix.rs:37–85`. | history `a6e13b2f8` | E/ci_fix.rs | R50/R56 | Keep: repair must have evidence. |
| R52 | **Shown:** six-hour same-test shared-failure evidence can park fallback fix; no repo predicate; `D/ci_fix.rs:206–280`. | not found | E/ci_fix.rs | R50/R53 | Keep brake; F1 scopes evidence before comparison. |
| R53 | **Shown:** ancestry reads coerce errors to false; branch walk capped at 500; `D/ci_fix.rs:241–309`. | not found | E/ci_fix.rs | R52 | Keep relationship guard; F3 changes unknown representation, not authority. |
| R54 | **Shown:** failed CI checks red-main coverage, fix-first/stale quarantine and repeated identity before merging main; only then reruns eligible failure, waits unfinished run, or routes refusal to fix; `D/steps.rs:507–704`. | pipeline.md rerun; D-847-1 | E/ci_wait.rs | R55/R57/R187/R188 | Keep: cannot rerun an obsolete integration or treat refusal as verdict. |
| R55 | **Suspected:** passed CI records flaky tests and files/reopens only under explicit policy; `D/wait_ci.rs:7`. Trace first and repeated sighting transactions. | repos.md flake policy | E/flake_policy.rs | R54/R62 | Keep: independent of test deletion. |
| R56 | **Shown:** fix-first waits for usable matching log identity, even before all CI ends; `D/ci_repeat.rs:20–180`. | history `341ed3d76`, `1aa7db14d` | E/fix_first.rs | R50/R54/R57 | Keep: no empty-log inference. |
| R57 | **Shown:** repeated CI failure uses head/run-aware evidence to avoid another main refresh; `D/ci_repeat.rs:20–210`. | t-1104; pipeline.md | E/ci_wait.rs | R42/R54/R56 | Keep; merge evidence acquisition into R56, only after equivalence proof. |
| R58 | **Shown:** CI fallback checks both round and spend brakes before launching repair; `D/ci_fix.rs:146–203`. | repos.md repair | E/ci_fix.rs | R19/R50/R89 | Keep: spend guard. |
| R59 | **Suspected:** CI verdict distinguishes attributable new failure, main failure, missing report and infrastructure; `D/ci_verdict.rs:1`. Read verdict caller and artifact fixtures. | ci-throughput.md verdict; history `816d0e3c9` | E/ci_verdict.rs | R50/R56/R62 | Keep: merge/evidence guard. |
| R60 | **Shown:** configured fix_ci counts attempted/blocked rounds and stops at its own limit; `D/fix_ci.rs:24–119`. | pipeline.md fix_ci | E/fix_ci.rs | R19/R50/R61 | Keep: distinct spend policy. |
| R61 | **Shown:** suspected flake counts before requesting a rerun, owed request resumes without new job; `D/fix_ci.rs:132–180`. | pipeline.md fix_ci | E/fix_ci.rs | R54/R60 | Keep: crash-safe bounded rerun. |
| R62 | **Shown:** closed flake stays closed only with repeated branch failure, merged fix and exact main pass evidence; `D/ci_excepted.rs:22–153`. | D-1520-1, move.md §4a | E/ci_verdict.rs | R55/R59 | Keep: unread evidence does not grant exception. |
| R63 | **Suspected:** Mac-only CI failure marks/moves fix to a connected Mac or parks missing platform; `D/mac_only.rs:32`. Trace placement and no-host fixture. | t-940 | E/ci_mac.rs | R41/R56/R104 | Keep: platform fit, not a generic retry. |
| R64 | **Shown:** new/changed quarantine entry naming this or a closed ticket refuses merge; `D/quarantine.rs:18–104`. | t-1228 | E/merge_conflicts.rs | R74 | Keep: merge guard; missing/malformed entries need separate policy proof, not a claim that all entries are validated. |
| R65 | **Suspected:** only small fixes of named findings resume the original reviewer; fresh/age/harness/diff refusal selects new session; `D/verify_resume.rs:38`. Trace newest-review chain fixture. | history `1a4dedd03`; pipeline.md reviewers | E/second_review_carry.rs | R36/R47/R66 | Keep: review independence; no generic resume. |
| R66 | **Suspected:** reviewer edits are discarded back to judged head rather than saved as product work; `D/strays.rs:1`. Trace dirty/untracked reviewer fixtures. | D-640-1 | E/nodes_and_second_review.rs | R65/R69 | Keep: review/head integrity. |
| R67 | **Shown:** workflow edits hold push for workflows grant, permissions changes ask owner; rewritten foreign pushed head parks; `D/dispatch.rs:139–213`. | identities.md; parks.md §3b | E/ruled_parks.rs | R08/R68 | Keep: permission and data-loss guard. |
| R68 | **Shown:** branch empty against main closes before push/CI; missing remote branch is not recreated; `D/dispatch.rs:132–145,215–239`. | pipeline.md already on main | E/merge_follow_ups.rs | R04/R67 | Keep: preserve external deletion and avoid empty CI loops. |

### Merge, waits and service admission

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R69 | **Shown:** trust-on exclusively fences review posts/merge calls; fails if auto-merge allowed/unreadable; `C/review_gate.rs:95–235`. | identities.md amendment 2026-12-06 | inline C/review_gate.rs | R12/R36/R70 | Keep: review/permission guard, including writer priority. |
| R70 | **Shown:** exact-head review epoch is checked before approved status and again under merge gate; review status counter must match and changed base after merge check waits; `D/dispatch.rs:359–400`. | identities.md | E/merge_lock.rs | R12/R69/R71 | Keep: merge/review guard. |
| R71 | **Shown:** repo merge lease delays another ticket; writes remain under ticket claim; `D/merging.rs:8–45`. | pipeline.md merge lock | E/merge_lock.rs | R70/R72/R90 | Keep: merge/data consistency. |
| R72 | **Suspected:** uncertain merge reply retains lock for bounded backoff/readback before unknown park; `D/merge_readback.rs:24`. Trace terminal readbacks and lock-drop fixture. | conductor-holes.md uncertain merge | E/merge_lock.rs | R71 | Keep: merge guard; not normal retry. |
| R73 | **Shown:** branch movement not explained by a main merge becomes WorktreeMoved rather than silent reset; `D/merging.rs:228–240`. | pipeline.md head integrity | E/merge_conflicts.rs | R06/R74 | Keep: data-loss guard. |
| R74 | **Shown:** merge check checks current integration; receipt requires clean tree and parent-sensitive key; `D/merging.rs:207–386`. | pipeline.md §5; t-542/t-802 renumber | E/ci_merge_save.rs | R46/R64/R71/R73/R75 | Keep: merge guard; receipt isn't a blanket success cache. |
| R75 | **Suspected:** failed merge check admits only scoped repair and rejects non-results; `D/merging.rs:342`. Trace repair-spent and interrupted-check fixture. | contracts.md merge check | E/check_failures.rs | R24/R74 | Keep: merge/spend guard. |
| R76 | **Shown:** explicit ticket merge hold wins even over displayed merge wait; `C/drive.rs:834–872`, `D/dispatch.rs:305`. | move.md §3 | E/ci_wait.rs | R77/R78/R79 | Keep: owner's hold cannot be bypassed. |
| R77 | **Shown:** red main holds ordinary merge at send boundary; `S/hold.rs:89–180`. | order.md | U/main_hold.rs | R76/R79 | Keep: merge guard. |
| R78 | **Shown:** red or unread release holds ordinary merge at send boundary; `S/hold.rs:105–180`. | order.md amendment 2026-12-09 | U/release_hold.rs | R76/R79 | Keep: merge guard, independent of main. |
| R79 | **Shown:** marked earliest fix exception requires durable condition/mark before bypass; `S/hold.rs:105–176`. | order.md fix-main exception | U/main_hold.rs | cannot override R76; reads R77/R78 | Keep: narrowly scoped merge exception. |
| R80 | **Suspected:** path-sensitive second review/role approval and host-check completion precede merge; `D/dispatch.rs:310–316`. Trace both guard implementations and changed-head fixture. | t-917; pipeline.md second review | E/host_checks.rs | R65/R70/R81 | Keep: review/merge guards; separate proofs still needed. |
| R81 | **Suspected:** host-check uses head/base receipt and recovers lost execution on its actual host; `D/host_checks.rs:54,205,336,436`. Trace unread result and host-lost fixtures. | t-917 | E/host_checks.rs | R74/R80/R95/R96 | Keep: merge guard. |
| R82 | **Shown:** code-host outage is alerted by holder conditions; unread work does not clear it; `D/conditions.rs:18–110`. | D-148-1, parks.md | E/ci_wait.rs | R83/R84 | Keep: distinct outage evidence. |
| R83 | **Shown:** CI wait clock begins at wait, alerts only after run details read; `D/conditions.rs:133–194`. | parks.md §1 | E/ci_wait.rs | R49/R84/R85 | Keep; common observation may merge into R84, not the condition. |
| R84 | **Shown:** required queued checks use per-head sighting/clear clock; `D/conditions.rs:196–249`. | parks.md CI queued | E/ci_stall.rs | R83/R85/R86 | Keep; owns shared pending observation for F7. |
| R85 | **Suspected:** dispatcher stall remains distinct from CI/repo notice; `D/conditions.rs:142` records running-check evidence. Trace watch caller and stall fixture. | parks.md:72–77 | E/ci_stall.rs | R83/R84 | Keep: do not remove an alert based on suspected noise. |
| R86 | **Suspected:** red-main fix cancels only eligible least-finished other runs after queue threshold; `D/fix_cancel.rs:36,66`. Trace required-check and fraction fixtures. | ci-throughput.md §6 | E/fix_cancel.rs | R84/R87 | Keep: scoped reroute, excludes other main fixes. |
| R87 | **Suspected:** victim requeues canceled runs once fix jobs have started; `D/fix_cancel.rs:178`. Trace startup/late requeue fixture. | history `972d2e235` | E/fix_cancel.rs | R86 | Keep: liveness counterpart to cancellation. |
| R88 | **Shown:** quota wait has its own condition rather than code-host outage; `D/conditions.rs:251`, `D/pick.rs:126–170`. | models.md quota | E/models_and_titles.rs | R32/R38/R82 | Keep: spend/availability explanation. |
| R89 | **Suspected:** ticket spend brake stops further launches; `S/gate/gated.rs:59`. Trace brake and cost fixtures through admission. | models.md spend | U/job_cap.rs | R58/R90 | Keep: spend guard, no retuning. |
| R90 | **Shown:** start fence rereads claim/stop after slots, mints token only afterward; `S/gate/gated.rs:680–720`. | stop/park race comment; D-340-2 | S/gate/tests/jobs.rs | R89/R91/R92 | Keep: permission/stop guard. |
| R91 | **Shown:** job stop withdraws queued key and launch rereads stop; `S/gate/gated.rs:537–550,690–700`. | history `5bbc78a6a` | S/gate/tests/jobs.rs | R30/R90/R95 | Keep: no process after recorded stop. |
| R92 | **Shown:** paused repo refuses new launch; global/repo resumes have ownership rules; `S/gate/gated.rs:474–486`, `V/commands.rs:241–343`. | roles.md pause; command comments | S/gate/tests/jobs.rs | R90/R91 | Keep: permission boundary; existing work need not be killed. |
| R93 | **Shown:** build slot waited first; job slot not held while waiting, build slot freed if job cap refuses; `S/gate/gated.rs:497–673`. | D-340-2 | U/job_cap.rs | R98/R99/R100 | Keep: avoids holding scarce resources in reverse order. |
| R94 | **Shown:** review jobs route/count in review pool; lane cap zero still drains reviews; `S/gate/gated.rs:588–637`. | P-9481 | U/job_cap.rs | R93/R99/R104 | Keep: spend/cap boundary. |
| R95 | **Suspected:** unread stop/find reply keeps reservation rather than assumes death; `S/pass.rs:859`, `D/run_job.rs:1233`. Trace stop and remote-disconnect fixtures. | history `3f5dd5791` | U/lost_jobs.rs | R30/R35/R96 | Keep: duplicate work/spend guard. |
| R96 | **Suspected:** only confirmed gone job can be ended/lost and release its reservation; `S/pass.rs:515,748`. Trace local supervisor and remote find cases. | pipeline.md recovery | U/lost_jobs.rs | R23/R25/R95 | Keep: preserve work and count live spend. |
| R97 | **Shown:** ambiguous host-down launch retains job slot until registration resolves it; `S/gate/gated.rs:735–745`. | worker.md recovery | U/lost_jobs.rs | R95/R96/R105 | Keep: no second launch on an uncertain reply. |
| R98 | **Shown:** restoring host or zero effective cap keeps slot wait, not retry; `D/slot_wait.rs:11–60`. | t-922/t-1230 restoration; P-9481 | E/slot_waits.rs | R29/R99/R105 | Keep: recovery/cap guard. |
| R99 | **Shown:** free capacity or post-wait turnover permits another slot ask; `D/slot_wait.rs:38–60`. | worker.md slot waits | E/slot_waits.rs | R29/R93/R98 | Keep: not interchangeable with clock-only sleep. |
| R100 | **Suspected:** host build/job caps, fix ceiling and job ranking reserve capacity for eligible work; `S/gate/slots.rs:227`. Trace fits/take/order fixtures. | worker.md §6a; P-9481 | S/gate/tests/jobs.rs | R93/R94/R101 | Keep: spend/resource guard. |
| R101 | **Shown:** merge-check/fix/mark priority and first unserved ticket/job wait determine order; `S/gate/slots/order.rs:55–240`. | D-1509-1/D-2218-1; history `d11cf667d` | S/gate/tests/order.rs | R100/R102 | Keep: age is not an interchangeable cap. |
| R102 | **Suspected:** disk/memory/CPU/unread gauges/cache-clear/start-spacing delay slots independently of cap; `S/gate/slots.rs:94–131,175–192`. Trace resource hold and fake-clock fixtures. | worker.md; t-686 stale refresh | S/gate/cpu_tests.rs | R100/R103/R105 | Keep: resource guard; settings excluded, enforcement included. |
| R103 | **Suspected:** split checks build alone then wait for separate test slot, preserving reservations on restore; `S/gate/gated.rs:528–535`, `S/gate/slots/test_slots.rs:1`. Trace split-check fixture. | ci-throughput.md §5 | S/gate/tests/test_slots.rs | R93/R98/R102 | Keep: resource/merge-check guard. |
| R104 | **Suspected:** host fit, tools and worker registration route work or wait rather than launch incompatible job; `C/drive.rs:912`, `S/workers/register.rs:1`. Trace register refusal and host-check fixtures. | worker.md; history `813fe22de` | E/host_checks.rs | R38/R63/R94/R105 | Keep: execution/permission boundary. |
| R105 | **Shown:** restoring worker holds block dead-hold removal until guards are known; `S/dead_holds.rs:30–79`. | t-922/t-1230 | S/workers/tests/dead_holds.rs | R97/R98/R106 | Keep: restart must not manufacture free capacity. |
| R106 | **Shown:** confirmed dead claimed guards can free holds; expired holds use separate kill path; `S/dead_holds.rs:98–132`. | worker.md hold lifecycle | S/workers/tests/dead_holds.rs | R105/R107 | Keep: don't merge absence with expiry. |
| R107 | **Suspected:** unclaimed grant deadline and running guard/command deadline have separate reclaim/kill rules; `S/slot.rs:367,527–600`. Trace copy-back, failed record and expiry fixtures. | worker.md §6b; history `f4a70a8c1` | inline S/slot.rs | R102/R105/R106 | Keep: data/cap guard. |
| R108 | **Shown:** local and host-check passes duplicate gated wiring with explicit routing differences; `S/pass.rs:143–163,245–265`. | not found | E/host_checks.rs | R89–R94 | Merge construction into one Gated constructor (F10); keep every admission rule. |
| R109 | **Shown:** corrupt store check prevents all startup writes; passing restart deduplicates saved alerts; `S/quick_check.rs:37–166`. | t-745/D-745-1 | S/quick_check/tests.rs | before all service work | Keep: unrecoverable data guard. |
| R110 | **Shown:** helper edit is chief/owner only; admission runs before git; kept helper requires activation caller; `V/commands.rs:652–815`. | roles.md helpers | U/role_rows.rs | R111/R112/R114 | Keep: permission/spend boundary. |
| R111 | **Suspected:** ordinary helper dies with activation; kept helper survives ordinary end but not explicit stop; `yard/src/activations.rs:118`, `A/helpers.rs:651`. Trace ownership and kept-helper fixtures. | roles.md kept helpers | V/kept_tests.rs | R110/R112/R114 | Keep: explicit lifetime/permission, not idle timeout. |
| R112 | **Suspected:** completion commitment waits for helper reader then wakes role once; `A/helpers.rs:479,755`. Trace poll/reader ownership and completion fixtures. | roles.md commitments | V/kept_tests.rs | R111/R113 | Keep: no lost or duplicated wake. |
| R113 | **Shown:** activation completion is checked before elapsed-time expiry; `yard/src/activations.rs:129–216`. | roles.md activation lifecycle | U/role_rows.rs | R112/R114 | Keep: completion isn't a timeout failure. |
| R114 | **Shown:** explicit activation stop wins, interrupted/unrestored compaction ends rather than blindly resumes; `yard/src/activations.rs:118–216`. | roles.md; history `dfb8abe80` | U/role_rows.rs | R111/R113 | Keep: stop and spend guard. |

### Additional graph and service boundaries

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R115 | **Shown:** pipeline load rejects paths to merge without all required post-author approvals and CI pass; `C/pipeline_load.rs:1007–1071,1194–1252`; `load` returns errors rather than a partial graph at `:311–341`. | pipeline.md §1 | inline C/pipeline_load.rs | R05/R12/R70/R161–R169 | Keep: merge/review guard; `unreviewed` is an explicit existing exception, not proposed here. |
| R116 | **Shown:** configured plan-verify lists must admit another family at each tier unless preference policy applies; `C/pipeline_load.rs:106–160`. | D-1431-1 | Q/plan_placed.rs | R38/R115/R117 | Keep: review guard. |
| R117 | **Suspected:** plan verification findings route back to plan, not product build; `D/plan_steps.rs:11–63`. Trace graph transition and plan fixture. | pipeline.md plan nodes | Q/plan_placed.rs | R115/R116 | Keep: review boundary. |
| R118 | **Suspected:** questions park atomically or valid proposed slices close parent after filing; `D/questions.rs:8`. Trace validation, filing and parent-close fixture. | descriptions.md; pipeline.md splitting | E/split.rs | R04/R119 | Keep: permission and data consistency. |
| R119 | **Shown:** branch over twice split limit parks before opening PR unless ruled whole; `D/dispatch.rs:270–278`. | pipeline.md splitting | E/split_receipts.rs | R118/R120 | Keep: ruling/spend guard; size settings excluded. |
| R120 | **Suspected:** open-PR stray adoption still sets current body/title and earlier reviews; `D/dispatch.rs:279`. Trace stray PR and updated-description fixtures. | descriptions.md | E/merge_follow_ups.rs | R27/R119 | Keep: correct review inputs; no deletion justified. |
| R121 | **Suspected:** build that gives up without work gets one move to next model, not unlimited retries; `D/gave_up.rs:188–269`. Trace unchanged-state and next-entry fixtures. | models.md §3 | E/models_and_titles.rs | R23/R32/R38 | Keep: spend guard, distinct from context retry. |
| R122 | **Suspected:** model pin gone waits with pin-specific cause instead of silently choosing another; `D/model_pin.rs:20,190`. Trace unpark/pin removal fixture. | models.md §3 | E/models_and_titles.rs | R38/R39 | Keep: owner's model choice. |
| R123 | **Suspected:** lane-session age/fresh/continue/resume rules restart only appropriate author session; `D/pick.rs:288,343,350`. Trace fake clock, model switch and compaction fixtures. | pipeline.md §4 | E/models_and_titles.rs | R33/R65/R114 | Keep: scope-specific session policy. |
| R124 | **Shown:** CI-ended commitment cannot be added after its condition is already satisfied; `D/ci_ended.rs:99`; main-green add similarly refuses already-green or absent commit; `D/main_green.rs:67–95`. CI-ended full trace **suspected**, settle its fixture. | roles.md §2a | E/ci_ended.rs | R59/R112 | Keep: wake contract; two trigger types retain distinct evidence. |
| R125 | **Suspected:** role activation admission checks account, token/day, queued subject and schedule before launch; `yard/src/activations.rs:1038`. Trace startable/start/atomic-start and role fixtures. | roles.md | U/role_rows.rs | R89/R110/R113 | Keep: spend/permission guard. |
| R126 | **Shown:** removing role refuses running activation/open park/open commitment; `S/roles_d.rs:223–248`. Full remove caller **suspected**, settle role lifecycle fixture. | roles.md amendment 2026-12-09 | U/role_rows.rs | R111/R125 | Keep: permission/data-loss guard. |
| R127 | **Suspected:** live reload cannot reassign busy account and coordinates with pending starts; `S/reload.rs:132`. Trace reload/account fence fixture. | identities.md; settings.md reload | inline S/reload.rs | R90/R125 | Keep: permission boundary; not a settings-value audit. |
| R128 | **Suspected:** deploy refuses concurrent/unknown/disconnected hosts and unhandled changed units; `S/deploy/checks.rs:73–196`, `S/deploy/start.rs:47–105`. Trace ready/begin and deploy fixture. | worker.md §9a | S/deploy/tests.rs | R129/R130 | Keep: owner factory availability/permission guard. |
| R129 | **Suspected:** deploy drains caps, waits boundedly, restores caps on stop/failure/confirmation and rollback; `S/deploy/run.rs:1`, `S/deploy/rollback.rs:1`. Trace every phase and rollback fixture before consolidation. | worker.md §9a | V/deploy_start_tests.rs | R98/R128/R130 | Keep: no stranded drain or running-work loss. |
| R130 | **Shown:** deploy picks checked commit and refuses already-running build; `S/deploy/start.rs:47–105`. Commit-pick internals **suspected**, settle deploy-pick fixture. | worker.md §9a | S/deploy_pick/tests.rs | R128/R129 | Keep: deploy/review guard. |

### Helper, console, deployment and durable-hold boundaries

These rows split the leaf policies behind R111/R112/R128/R129; those summary rows are not additional independent counts.

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R131 | **Shown:** only owner or a chief with activations disabled may start a caller helper; caller helpers refuse slot placement; `A/helpers.rs:52–93,114–139`. | t-1211, header | A/tests/callers.rs | R125/R132 | Keep: permission guard. |
| R132 | **Shown:** chief caller helper stops at its daily token cap, owner is counted but uncapped; `A/helpers.rs:127–143`. | t-1211, caller admission comment | A/tests/callers.rs | R131/R89 | Keep: spend guard; do not merge owner and chief policy. |
| R133 | **Shown:** helper refuses unknown harness, harness without environment propagation, or empty prompt; `A/helpers.rs:352–369`. | harness.md §1; delegated safeguard comment | A/tests/helpers.rs | R131/R125 | Keep: delegation/permission guard. |
| R134 | **Shown:** ordinary helper timeout uses remaining activation time with one-minute floor; kept/caller helper uses ordinary job timeout; `A/helpers.rs:106–108,277–285`. | t-1446; lifetime comments | A/tests/kept.rs | R111/R113 | Keep: different lifetime/spend boundaries. |
| R135 | **Shown:** slot helper records placement before worktree creation, issues scoped expiring token and retries ended-worktree cleanup until recorded; `A/helpers.rs:209–228,305–328`. | harness.md §1 | A/tests/helpers.rs | R133/R111 | Keep: permission and work-preservation guard; runner credential absence remains a caller obligation. |
| R136 | **Shown:** failed kept-helper launch drops its commitment only when the helper row ended; `A/helpers.rs:237–259`. | t-1446 | A/tests/kept.rs | R112/R137 | Keep: avoid phantom wake without losing an uncertain start. |
| R137 | **Shown:** after start returns, reread helper/parent; cancel late start if helper already ended or parent over, except kept helper survives non-stop parent end; `A/helpers.rs:479–527`. | late-start race comment | A/tests/helpers.rs | R111/R136 | Keep: stop/start fence. |
| R138 | **Shown:** no handle and no runner job waits a 120-second start grace, then records interrupted failure; unread runner answer returns error rather than absence; `A/helpers.rs:559–604`. | interrupted-start comment | A/tests/helpers.rs | R137/R112 | Keep: bounded orphan recovery. |
| R139 | **Shown:** helper cancellation only by its role/caller or admin; ordinary parent end cancels non-kept helpers, explicit stop cancels all; `A/helpers.rs:651–705`. | D-1211-1,2; t-1446 | A/tests/callers.rs; A/tests/kept.rs | R111/R140 | Keep: permission/lifetime guard. |
| R140 | **Shown:** helper's own role holds kept wake while cancelling/waiting; own cancel settles done, admin cancel can still wake; successful result delivery settles done; `A/helpers.rs:690–705,755–807`. | kept-reader contract comment | A/tests/kept.rs | R112/R139 | Keep: don't lose completion when reader dies. |
| R141 | **Shown:** helper stop polls completion first; failed result read after successful stop records cancellation with no usage; `A/helpers.rs:708–747`. | stop-helper contract comment | A/tests/helpers.rs | R139/R138 | Keep: preserve a completed result and finish stopped work. **Suspected:** lost-usage incidence; runner failure fixture would settle impact. |
| R142 | **Shown:** console stop/restart-worker refuses while deploy unconfirmed; `S/console/actions.rs:149–164`. | worker.md §9a, inline comment | S/console/tests/pause.rs | R128/R143 | Keep: token-revocation/deploy guard. |
| R143 | **Shown:** console stop takes ticket start fence, reads worktree before any stop, refuses closed/unclaimed/already-parked ticket, commits park before stop scan; `S/console/actions.rs:165–204,268–314,356–382`. | console-api.md ticket 7; inline race explanation | S/console/tests/pause.rs | R90/R95/R142 | Keep: preserve work and close stop/start race. |
| R144 | **Shown:** failed console stop scan records unlisted/unstopped retry state and tells owner stop is pending; `S/console/actions.rs:356–382`. | same stop retry contract as dispatcher, inline | S/console/tests/pause.rs | R143/R95 | Keep: a park is not proof a process stopped. |
| R145 | **Shown:** console resume asks confirmation when paused reason or red base exists; committed effects alone change pause memory or send worker restart; `S/console/actions.rs:248–267,324–354`. | console-api.md action transaction contract | S/console/tests/pause.rs | R91/R77/R142 | Keep: owner permission and transaction boundary. |
| R146 | **Shown:** console restart-role currently refuses even a known role with “nothing running”; `S/console/actions.rs:316–324`. | explicit R5 debt comment | S/console/tests/pause.rs | R125 | Keep pending implementation; not evidence of a working role cancellation. |
| R147 | **Shown:** tool deploy pass waits during unconfirmed service deploy, updates newly connected behind worker, reports silent workers after five minutes; `S/tools.rs:78–176,193–225`. | worker.md §9; deployment round comments | inline S/tools.rs | R128/R148 | Keep: ordering/alert contract. |
| R148 | **Shown:** retool serializes moves, refuses ended/unversioned/disconnected jobs, settles previous written move before starting another; `S/tools.rs:413–470`. | link/record ordering race comment | inline S/tools.rs | R149/R147 | Keep: avoid disagreement between running link and record. |
| R149 | **Shown:** retool writes intent before remote call, leaves uncertain intent for readback; actual version and report commit atomically; disconnected recovery waits for worker; `S/tools.rs:470–653`. | interrupted move comments | inline S/tools.rs | R148 | Keep: durable recovery, not a generic retry. |
| R150 | **Shown:** expired build hold remains until host confirms non-busy set-aside and store records it; remote expiry is deduplicated in flight; `S/daemon.rs:294–315,373–405`. | D-848-5 | inline S/daemon.rs | R105/R106/R151 | Keep: process/worktree preservation guard. |
| R151 | **Shown:** unlisted guard frees hold only after readable host listing and successful store deletion, never during awaiting restoration; ended job cannot free while its start is under way; `S/daemon.rs:431–449,461–478`. | guard-list/start race comments | S/workers/tests/dead_holds.rs | R105/R150/R90 | Keep: no double allocation on uncertainty. |
| R152 | **Shown:** startup restores stored pause; local reservation deferred by deploy keeps polling until confirmation before waking dispatcher; `S/daemon.rs:483–537`. | daemon contract; reserve-at-start comment | inline S/daemon.rs | R91/R128/R105 | Keep: restart cannot silently resume launching. |
| R153 | **Shown:** rollback refuses unknown last kept build, changed schema, or missing previous build; migration refusal names manual recovery and data loss rather than restoring automatically; `S/deploy/rollback.rs:43–88`. | worker.md §9a | S/deploy/tests.rs | R128/R154 | Keep: unrecoverable-data guard. |
| R154 | **Shown:** deploy stop restores caps only before build-changing phase; changing or already-kept deploy refuses stop; tokens/notice end transactionally; `S/deploy/start.rs:245–295`. | worker.md §9a | S/deploy/tests.rs | R129/R153 | Keep: no partially installed fleet. |
| R155 | **Shown:** drain counts jobs once handle or any host's slot is held, not queued jobs; excluded disconnected worker cannot hold drain; `S/deploy/run.rs:536–576`. | drain race comment | S/deploy/tests.rs | R129/R90/R105 | Keep: start-before-handle race and bounded deployment wait. |
| R156 | **Shown:** worker return requires connection plus matching helper install result, except own-host/review-worker evidence differs; new hosts since deploy are excluded from its wait set; `S/deploy/run.rs:470–529`. | worker.md §9a; not-back comment | S/deploy/tests.rs | R129/R128 | Keep: do not conflate process reconnection with install success. |
| R157 | **Shown:** config check times out and kills child, accepts readable JSON with `changed` even nonzero exit, refuses unreadable result; `S/deploy/run.rs:655–700`. | code comment and inline config-read test | inline S/deploy/run.rs | R129/R153 | Keep: validate new/old build without mistaking park reassignment for invalid config. |
| R158 | **Shown:** questions already asked park until answer/rerun; `C/position.rs:268–272`. | not found | Q/pipeline.rs | R13/R06 | Keep: no model decides unanswered requirements. |
| R159 | **Shown:** diagnosis without confirmed cause parks unless explicitly rerunning; `C/position.rs:276–287`. | review-rounds.md diagnosis contract | Q/diagnose.rs | R158/R160 | Keep: do not build on guessed cause. |
| R160 | **Shown:** nonlocal reproduction without a CI proof job parks unless diagnosis rerun; `C/position.rs:291–304`. | review-rounds.md diagnosis contract | Q/diagnose.rs | R159/R12 | Keep: proof/review guard. |
| R161 | **Shown:** pipeline refuses unbounded cycles, including self-loops; bounded nodes are cut before DFS; `C/pipeline_load.rs:971–977,1256–1313`. | pipeline.md §1 | inline C/pipeline_load.rs | R20/R162 | Keep: spend guard. |
| R162 | **Shown:** limit must be positive, alert below park, max not below park; allowed only where engine enforces it; repair limit fixed to one repair per head; `C/pipeline_load.rs:710–741,763–802`. | engine-enforced limit comment | inline C/pipeline_load.rs | R19/R20/R161 | Keep: spend guard; inventory enforcement, not settings-value audit. |
| R163 | **Shown:** graph refuses missing/unknown edges, duplicate singleton type/brief, absent merge/invalid rounds owner, or unreachable node; `C/pipeline_load.rs:806–947`. | fold's one-record-per-brief comment; pipeline.md §1 | inline C/pipeline_load.rs | R05/R115 | Keep: interpretable persisted graph. |
| R164 | **Shown:** wait-CI failure must route to named fix_ci job, plan-verify findings to planner; `C/pipeline_load.rs:834–866`. | D-1198-1 for plan loop; other origin not found | inline C/pipeline_load.rs | R60/R117/R162 | Keep: bounded and correct repair routing. |
| R165 | **Shown:** repair edge is legal exactly on failed check/command; `C/pipeline_load.rs:978–1005`. | repair-input comment | inline C/pipeline_load.rs | R21/R162 | Keep: do not run repair without a failure to repair. |
| R166 | **Shown:** plan-review park must have plan on every path; `C/pipeline_load.rs:948–970`. | plan-review input comment | inline C/pipeline_load.rs | R13/R117 | Keep: review guard. |
| R167 | **Shown:** group requires at least two distinct check/review members, each in one group, no member-owned or direct incoming edges/start; `C/pipeline_load.rs:1076–1138`. | pipeline.md §1 Groups | inline C/pipeline_load.rs | R58/R115/R163 | Keep: review/group routing guard. |
| R168 | **Shown:** review nodes must use shipped review/verify briefs; node kind/fields/command/form/session must parse and be meaningful; load rejects the whole invalid graph; `C/pipeline_load.rs:462–695,311–341`. | shipped-brief comment; pipeline.md §1 | inline C/pipeline_load.rs | R115/R163/R169 | Keep: review guard and schema validity; no settings change proposed. |
| R169 | **Shown:** custom forms cannot replace shipped forms, have no fields, zero field limits or unknown/absent readers; `C/pipeline_load.rs:344–381`. | pipeline form contract; other origin not found | inline C/pipeline_load.rs | R168/R115 | Keep: review/result-read permission boundary. |

| R170 | **Shown:** deploy fetch waits up to two minutes for a disconnected included worker, refuses failed fetch/config check, and rereads stop intent after download before draining; `S/deploy/run.rs:160–230`. | worker.md §9a; stop-during-download comment | S/deploy/tests.rs | R154/R157 | Keep: do not install an unchecked or stopped deployment. |
| R171 | **Shown:** rollback checks the retained older binary against current config instead of fetching; absent/mismatched prior build refuses; `S/deploy/run.rs:236–247`. | worker.md §9a; retained-build comment | S/deploy/tests.rs | R153/R157 | Keep: data/build compatibility boundary. |
| R172 | **Shown:** drain records old caps before applying zero admission, then advances when running work ends or drain deadline arrives; `S/deploy/run.rs:251–276,301–309`. | worker.md §9a | S/deploy/tests.rs | R155/R90 | Keep: bounded drain; no cap retuning. |
| R173 | **Shown:** own-host install is requested only after matching fetch evidence, and restart advances only on answering result for this request and running build; missing evidence waits rather than reinstalling; `S/deploy/run.rs:315–357`. | restored-store reinstall comment | S/deploy/tests.rs | R170/R174 | Keep: restart/idempotence guard. |
| R174 | **Shown:** workers choose keep only when all included hosts return; after deadline choose undo, persist ending before request, and do not choose again; `S/deploy/run.rs:363–412`. | worker.md §9a | S/deploy/tests.rs | R156/R173 | Keep: bounded fleet consistency. |
| R175 | **Shown:** updater confirmation requires this deployment's request counter; keep/undo refusal waits for restore, install refusal on another build does not release hold; `S/deploy.rs:76–108,158–238`. | updater-result comments; worker.md §9a | S/deploy/tests.rs | R128/R173/R174 | Keep: permission/start hold until authoritative result; end/confirm revokes replaced tokens. |
| R176 | **Shown:** unconfirmed deploy alerts once immediately on wrong running build, after one minute on stale other-request refusal, or after twenty minutes otherwise; unread result stays held; `S/deploy.rs:217–234`. | updater fifteen-minute bound comment | S/deploy/tests.rs | R175 | Keep: alert does not substitute for confirmation. |
| R177 | **Shown:** activation startup errors remain provisional when job might have launched; only still-queued failure ends immediately, otherwise recover by key; `yard/src/activations.rs:96–114`, `A/start_failure.rs:20–42`. | contracts.md rule 11 | A/tests/unstarted.rs | R113/R114 | Keep: lost reply must not create duplicate activation or invented usage. |
| R178 | **Shown:** activation tick queues improvement/status/stand-up, polls helpers and ends before sweep/start, rechecks global hold for each candidate; `yard/src/activations.rs:50–96`. | roles.md §§3–5; R5 | A/tests/pass.rs | R111/R113/R125 | Keep: admission/spend hold; queue policy remains store-owned, not proved by this caller. |
| R179 | **Shown:** unsettled retry resumes once by retry_of; timeout/first unresumed failure uses that lookup when session differs; `yard/src/activations.rs:1017–1033`. | roles.md §3 | A/tests/resume.rs | R113/R114 | Keep: bounded retry, not unlimited failed-session reuse. |
| R180 | **Shown:** stand-up adopts improvement conversation only if settled, exact model/same harness, resumable and warm by supervisor finish time; without hooks unknown/over-half context refuses adoption; `yard/src/activations.rs:1718–1761`. | roles.md §4 | A/tests/standup.rs | R114/R181 | Keep: context and resume boundary. |
| R181 | **Shown:** normal model and handover stay normal; owner-thread policy can choose cheap entry only before required work/thread promotion; missing wake entry falls back normal; `A/wake_model.rs:40–116,143–185`. | 3f053ce95; 58dc8dcb9; roles.md §10 | A/tests/wake_models.rs | R180/R182/R183 | Keep: model authority, no setting audit. |
| R182 | **Shown:** shared sweep uses cheaper model only when every unmarked member agrees; explicitly normal members split out; normal part cannot downgrade; `A/wake_model.rs:204–228`. | 1b573ec75; shared-sweep comment | A/tests/sweeps.rs | R181/R125 | Keep: preserve per-member requested authority. |
| R183 | **Shown:** owner-caused/stand-up/improvement and normal-marked reminders cannot take cheap wake default; second review/ruling requirements force normal; `A/wake_model.rs:131–141,288–346`. | 58dc8dcb9; roles.md §10 | A/tests/owner_threads.rs | R181/R182 | Keep: review/authority guard. |
| R184 | **Shown:** edit helper uses caller admission, refuses unknown repo, fails on worktree creation failure and delegates with no credential; `A/edit.rs:46–111`. | t-1211; harness.md Edit mode | A/tests/edit.rs | R131/R132 | Keep: permission/workspace guard. |
| R185 | **Shown:** edit completion skips gate only on cancellation, still attempts non-forced branch push; push failure keeps worktree; successful result is durable before removal and failed removal retries; `A/edit.rs:119–202`. | t-1211; restart/data-preservation comments | A/tests/edit.rs | R184/R186 | Keep: preserve unrecoverable edits; failed gate is reported, not a merge approval. |
| R186 | **Shown:** local edit gate clears credentials, refuses absent worktree, kills whole process group on timeout and returns failure; waiter leaving stops only its wait; `A/edit.rs:214–290,322–338`. | harness.md Edit mode; delegated-environment comment | A/tests/edit.rs | R185/R131 | Keep: permission and bounded-resource guard. |

| R187 | **Shown:** local diagnosis proof must run on its recorded host with unchanged host mark, else parks no-CI-job; `D/steps.rs:307–328`. | diagnosis host-proof comment | E/check_failures.rs | R160/R63 | Keep: proof/merge guard. |
| R188 | **Shown:** check receipt cannot answer unfinished job, unchanged repair, explicit recheck, lost token or dirty tree; moved head invalidates completed check; `D/steps.rs:398–420,465–477`. | t-1037/t-1534; D-497-1 | E/check_failures.rs | R74/R27/R187 | Keep: review/check head and token integrity. |
| R189 | **Shown:** local flake policy fail reroutes a passed rerun to failed-check handling; otherwise sightings precede durable receipt; `D/steps.rs:482–505`. | contracts.md; repos.md flake policy | E/flake_policy.rs | R55/R188 | Keep: check policy and restart-safe evidence. |
| R190 | **Shown:** red-main wait in rerun uses covered failed checks, newest prior red while latest main runs, and existing hold if history unavailable; fixes-main/ci-verdict paths do not use it; `D/steps.rs:523–567`. | order.md §4; t-1104 | E/ci_wait.rs | R54/R59/R77 | Keep: distinct evidence scope, not general CI forgiveness. |
| R191 | **Shown:** CI failure excludes main-covered checks except branch-only fix-first and fixes-main; records terminal result and reopens eligible closed flakes before graph repair/fallback; `D/steps.rs:717–827`. | t-1213; D-1520-1; ci-throughput.md §3 | E/ci_wait.rs | R54/R60/R62/R190 | Keep: repair ownership and exception boundaries. |
| R192 | **Shown:** merge-main recovery records unexplained head movement; up-to-date owed repair/check proceeds, stale ruled conflict waits, remaining conflict parks; `D/steps.rs:855–966`. | D-239-2/D-239-4/D-244-1; #172 | E/merge_conflicts.rs | R07/R73/R54 | Keep: preserve changed work and bounded conflict decisions. |
| R193 | **Shown:** review placement stops/discards unfinished reviews started before newest owed placement; review result/head/placements must match, findings and review event are atomic; `D/steps/review.rs (review_step)`. | t-1773; review-rounds.md | E/placed_reviews.rs | R27/R69/R80 | Keep: review guard, not generic stale-job cleanup. |
| R194 | **Shown:** red-main fix defers nonblocking assessed findings only; any environment finding or unasked review prevents relevant deferral; `D/steps.rs (defer_for_red_main) and D/steps/fix.rs (fix_step)`. | order.md amendment 2026-12-12 | E/group_checks.rs | R14/R77/R193 | Keep: review guard; do not bypass unassessed findings. |
| R195 | **Shown:** second review accounts first reviewers' failed attempts and authors; strict mode waits for role approval if no independent family, prefer-different ranks without barring; `D/steps/review.rs (second_review_step)`. | pipeline.md second review | E/nodes_and_second_review.rs | R80/R193 | Keep: review/approval policy. |
| R196 | **Shown:** workflow/CI ruled fix receives no ordinary findings, surveyor-held findings excluded; check-only fix can use prior judgment; all-surplus deferral advances without new fix; `D/steps/fix.rs (fix_step)`. | parks.md §3b; t-1770; D-847-1 | E/ruled_parks.rs | R08/R14/R48/R194 | Keep: authority and input scope. |
| R197 | **Shown:** fallback fix's not-this-change claim parks with fix-done in same append, saving report even if pass dies; `D/steps/fix.rs (fix_step)`. | D-847-1 | E/ci_fix.rs | R50/R196 | Keep: no lost refusal/report or automatic authority expansion. |
| R198 | **Shown:** verify refuses environment cause without named failed command, retains prior supported cause or restores implementation; `D/steps/fix.rs (verify_step)`. | t-819; D-819-1 | Q/rounds.rs | R14/R199/R201 | Keep: review/evidence guard. |
| R199 | **Shown:** open finding needs quoted line present at verified commit and why test misses it; surveyor/environment/unsupported-environment cases use explicit exceptions; `D/steps/fix.rs (verify_step)`. | D-203-1 | Q/rounds.rs | R198/R15 | Keep: review evidence, not reviewer prose alone. |
| R200 | **Shown:** preexisting/elsewhere filing requires citation on main and absent from branch additions at merge-base; branch-added finding stays open and elsewhere becomes branch finding; `D/steps/fix.rs (verify_step)`. | D-506-1; t-1024/t-1034 | E/nodes_and_second_review.rs | R199/R196 | Keep: do not drop branch defects as follow-ups. |
| R201 | **Shown:** verify whose remaining findings are all evidenced environment and no new/branch finding retries matching slot blockage instead of recording verdict; closure/filing/new findings otherwise commit atomically; `D/steps/fix.rs (verify_step)`. | slot-timeout comment; contracts.md | E/slot_waits.rs | R29/R198/R200 | Keep: review and spend boundary. |

| R202 | **Shown:** job wait renews claim every half lease, rereads host eligibility except cleanup after merge, stops and records refusal rather than leaving barred job live; `D/run_job.rs:359–403`. | identities.md §3 | E/models_and_titles.rs | R39/R90/R30 | Keep: permission/claim boundary. |
| R203 | **Shown:** successful tool-ended author without form becomes no-result, not success; supervisor-lost without handoff is lost rather than counted failure; `D/run_job.rs:409–437,1132–1175`. | D-642-1; D-883-1 | E/models_and_titles.rs | R28/R32/R204 | Keep: result authority and bounded retry classification. |
| R204 | **Shown:** missing directory/exit plus confirmed find-none ends lost; host-down/rate-limit/unread/runner-still-finds do not; registered-without-job waits host; loss saves author work and attempts stop before fresh job; `D/run_job.rs:1086–1175`. | D-883-1; D-857-1 | U/lost_jobs.rs | R95/R96/R203 | Keep: duplicate-work/data-preservation guard. |
| R205 | **Shown:** author failures save WIP, review/verify discard strays, scratch-host check carries existing WIP rather than replacing it; `D/run_job.rs:440–465`. | D-640-1; t-917 | E/host_checks.rs | R66/R81/R204 | Keep: unrecoverable-data and review guard. |
| R206 | **Shown:** quota retry avoids every tried entry in uninterrupted run/kind chain; other retry repeats last entry; context scope is since unpark while unfinished signals share per-kind/head budget; `D/run_job.rs:627–643,1036–1063`. | models.md §3 | E/models_and_titles.rs | R32/R33/R38 | Keep: spend guard; budgets are not interchangeable. |
| R207 | **Shown:** quota depletion needs recorded provider and readable limit signal; reset takes future message, entry feed or backoff; unread output errors rather than treating as no limit; `D/run_job.rs:675–733`. | models.md §2 | E/models_and_titles.rs | R38/R88/R206 | Keep: spend/provider guard, no backoff tuning. |
| R208 | **Shown:** resumed verify retry preserves originally recorded sent-finding ids, refuses missing finding; resume refusal may start fresh but tools-lost waits rather than fallback; `D/run_job.rs:1270–1361`. | retry-input comments; pipeline.md reviewers | E/second_review_carry.rs | R65/R201/R203 | Keep: review input and execution-version boundary. |
| R209 | **Shown:** failed fresh launch counts dispatch failure only for external runner, leaves reservation for recovery until dispatch stop then ends it; gate refusal is not step failure; `D/run_job.rs:1374–1401`. | models.md dispatch-stop policy | E/models_and_titles.rs | R37/R90/R208 | Keep: distinguish admission from execution failure. |

| R210 | **Shown:** receipt keys separate repo/host/tree/command/environment/flake policy, ordinary head+merge-base, and merge-check parents; unavailable command or disabled receipts means run; tools version remains empty debt; `D/checks.rs:430–472`. | ci-throughput.md §4; worker.md W8 debt | E/ci_merge_save.rs | R74/R188 | Keep: check/merge guard; reported tools version is an open dependency, not invented evidence. |
| R211 | **Shown:** command succeeds only with no content/path change; head movement invalidates result; receipt only when enabled/clean/no unfinished job; failure without author or with spent repair parks; `D/checks.rs:484–697`. | pipeline.md §1 command node | E/check_failures.rs | R188/R210/R212 | Keep: command/check guard and bounded repair. |
| R212 | **Shown:** matching exit-75 slot evidence waits; other lost check/command retries only up to LOST_CHECKS on head then environment-parks; no-result/not-run parks immediately, timeout counts failed check; `D/checks.rs:604–653,733–836`. | contracts.md; slot-evidence comment | E/slot_waits.rs | R29/R41/R211 | Keep: distinct infrastructure and repair budgets. |
| R213 | **Shown:** check that lost lane token reruns once fresh without receipt, second same-head token loss parks; `D/checks.rs:764–793`. | D-497-1 | E/check_failures.rs | R188/R212 | Keep: proof/base-run guard. |
| R214 | **Shown:** unchanged repair/rerun and repaired conflict cannot silently earn another repair; explicit ruling/recheck has scoped exceptions; unowned head records failure but parks rather than inventing author; `D/checks.rs:915–1054`. | D-239-2; t-711/t-1531 | E/check_repeat.rs | R24/R41/R42 | Keep: spend/authority boundary. |
| R215 | **Shown:** green rerun under flake-fail still parks CI, deduplicating sightings by head/source; local failed check deduplicates by job; verdict excludes build-failed/forgiven tests from flake inference; `D/checks.rs:287–375,738–762`. | repos.md flake policy | E/flake_policy.rs | R55/R59/R189 | Keep: check policy/evidence; no test deletion. |

| R216 | **Shown:** draft ready transition ends this pass; required checks are expected only on next pass, not merged under draft-check proof; `D/dispatch.rs:319–326`. | move.md Draft pull requests | E/ci_wait.rs | R12/R70/R80 | Keep: merge/check guard. |
| R217 | **Shown:** lost/short merge lease stops send; hold/placement reread and underway transaction precede send; host-check stop is followed by another hold read; merge outcome/event precede lock release; `D/dispatch.rs:398–452`. | D-473-3; t-565 | E/merge_lock.rs | R70/R71/R72/R76 | Keep: merge/permission guard. |
| R218 | **Shown:** branch over twice split-lines parks unless ruled whole; generated/moved accounting uses split size; `D/dispatch.rs:607–632`. | pipeline.md split policy | E/split.rs | R19/R67 | Keep: scoped scope/owner-ruling guard; no size setting audit. |
| R219 | **Shown:** first workflow-behind push merges main before permission park, including refusal race; actual held push saves parked ref, records save failure but retains park; `D/dispatch.rs:644–771`. | DECISION-t-1456-1; t-1170; D-816-1 | E/ruled_parks.rs | R67/R07/R73 | Keep: permission and data-preservation boundary. |
| R220 | **Shown:** diagnosis auto-placement never overwrites different hand host mark; validates eligible known host and refuses unsaved/stale move, records diagnosis/refusal with claim transaction; `D/dispatch.rs:829–923`. | D-823-1; review-rounds.md §2c | E/ci_mac.rs | R63/R187/R202 | Keep: owner authority and unrecoverable-data guard. |
| R221 | **Shown:** already-main check while waiting CI skips unrooted move whose path is still old host; once rooted empty branch requests close, not CI rerun; `D/dispatch.rs:467–510`. | t-1192; pipeline.md already-on-main | E/merge_follow_ups.rs | R04/R68/R220 | Keep: path/progress correctness. |

### Further completion and recovery decisions

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R222 | **Shown:** a cancelled failed Actions attempt is pending, and conflicting PRs skip check expectations; terminal/closing tickets skip PR reads; `D/merging.rs:529–578`. | cancelled-attempt comment; not found | E/ci_wait.rs | R49/R216 | Keep: merge/check evidence, not a passed check. |
| R223 | **Shown:** stale remote heads already pushed or ancestral to pushed head wait; non-ancestral unknown heads are moved; `D/merging.rs:585–610`. | GitHub push-lag comment | E/ci_wait.rs | R222/R188 | Keep: preserve work and distinguish lag from external edits. |
| R224 | **Shown:** missing other-host cleanup response is skipped without completion event; registration/start retries cleanup; other errors fail close; `D/host_checks.rs:285–335`. | t-1065 | E/host_checks.rs | R04/R105 | Keep: cleanup liveness without false completion. |
| R225 | **Shown:** same-head unfinished host check adopts its checkout; different-head job stops before checkout reset; missing pushed commit waits; `D/host_checks.rs:346–388`. | adoption/checkout comments; not found | E/host_checks.rs | R204/R210 | Keep: check proof and live-file protection. |
| R226 | **Shown:** completed host check clears prior host-loss history before job end; loss remains until completion or unpark; `D/host_checks.rs:247–276,431–441`. | restart-boundary comment; not found | E/host_checks.rs | R225/R212 | Keep: bounded recovery survives interrupted writes. |
| R227 | **Shown:** failed host check waits only on matching slot evidence; no-result parks job-failed; real failure atomically marks host with check failure or parks if move refused; `D/host_checks.rs:455–524`. | pipeline.md host-check policy | E/host_checks.rs | R212/R220/R225 | Keep: check, authority and repair-routing guard. |
| R228 | **Shown:** host-check receipt binds command/name/host/tree/head/base, so changed base/head reruns; `D/host_checks.rs:555–580`. | pipeline.md §5 | E/host_checks.rs | R210/R225 | Keep: check/merge proof. |
| R229 | **Shown:** lane resume requires continue node, same model/harness/host/worktree, resumable handle and session-age permission; otherwise starts new/fresh with reason; `D/pick.rs:299–353`. | t-1085; session-age rule | E/models_and_titles.rs | R208/R230 | Keep: session identity/context correctness; no lifetime tuning. |
| R230 | **Shown:** size-driven new lane session carries prior handoffs, last final text and open findings; fresh nodes carry no lane state except context-full retry restoration; `D/pick.rs:403–482`. | harness.md compaction; not found | E/models_and_titles.rs | R229/R33 | Keep: do not lose outstanding work on rollover. |
| R231 | **Shown:** held same-revision/model launch writes no duplicate start, while refusal rewrites latest session-pick reason; `D/pick.rs:232–276,493–550`. | t-899; refused-resume comment | E/models_and_titles.rs | R229/R209 | Keep: event-count loop brakes must not count admission retries as work. |
| R232 | **Shown:** incapable runner refuses diagnose/review/verify/plan/plan-verify before step side effects; `D/pick.rs:735–754`. | D-474-1 | E/models_and_titles.rs | R203/R12 | Keep: result/review authority. |
| R233 | **Shown:** closing save failure parks without removing work; workflow permission failures remain held for approved push; `D/close.rs:234–276`. | close save policy; not found | E/merge_follow_ups.rs | R04/R219 | Keep: permission and unrecoverable-data boundary. |
| R234 | **Shown:** close records stop before asking runner, ends every unfinished job through its run host; unreachable host leaves job open and close waits; `D/close.rs:344–444`. | t-1221; restart-boundary comment | E/merge_follow_ups.rs | R04/R204/R217 | Keep: no removal under live job or premature slot release. |
| R235 | **Shown:** quota conditions preserve holder reasons and do not clear on a pass that never reached admission; `D/conditions.rs:250–293`. | condition ownership comment; not found | E/models_and_titles.rs | R207/R90 | Keep: spend/alert state must not clear from unrelated waits. |
| R236 | **Shown:** queued clock resets on head change or queue-gone event; read-only clear suppresses write but first queued sighting records start; `D/conditions.rs:338–387`. | queue-stretch comment; not found | E/ci_stall.rs | R83/R84 | Keep: distinct continuous queue stretch, not elapsed ticket age. |
| R237 | **Shown:** findings-derived park is transactionally reselected and stale finding ids suppress park; gap alert and park share transaction; `D/conditions.rs:492–572`. | contracts.md fenced append | Q/rounds.rs | R14/R15/R16 | Keep: review/ruling race protection. |
| R238 | **Shown:** missing-CI park waits out start window, suppresses while queued/requested runs exist, rereads clock under claim, and describes workflow cause; `D/conditions.rs:590–644`. | D-596-1 | E/ci_wait.rs | R49/R222 | Keep: no false failure while CI is admitted but queued. |
| R239 | **Shown:** review epoch is reread under shared gate before external act; stale status reasks review once per epoch and head; only review-worker jobs record trusted actor; `D/conditions.rs:674–783`. | identities.md amendment 2026-12-06; ticket 6 | E/placed_reviews.rs | R12/R217 | Keep: review/permission guard. |
| R240 | **Shown:** failed successful-job commit saves WIP immediately, forgets pending job end and leaves job unfinished for next attempt; ordinary WIP save failure does not fail job; `D/conditions.rs:864–965`. | contracts.md rule 11; parks.md §3 | E/ci_merge_save.rs | R205/R233 | Keep: unrecoverable-data and atomic recovery boundary. |
| R241 | **Shown:** verdict read failures remain pending; all head runs must complete; cached failures require same run attempts and nonpending old verdict; `D/ci_verdict.rs:307–390`. | fail-closed verdict comment | E/ci_verdict.rs | R12/R222 | Keep: merge/check guard. |
| R242 | **Shown:** main forgiveness reads newest fully decided push head, including attempt identity; fix-main targets are not forgiven; completeness mode refuses missing/build/unaccounted results; `D/ci_verdict.rs:391–541`. | order.md §4; CI throughput measures | E/ci_verdict.rs | R241/R194 | Keep: merge/check guard; no relaxation from unread main. |
| R243 | **Shown:** successful verdict overlays failed Actions, pending overlays only while running, failure retains failed checks or adds yard/ci; `D/ci_verdict.rs:629–669`. | verdict overlay contract | E/ci_verdict.rs | R241/R242/R12 | Keep: merge/check gate, not duplicate presentation alone. |
| R244 | **Shown:** masked forgiven failures after merged target fix record once; failed observation logs and does not block verdict; `D/ci_verdict.rs:543–583`. | CI measure 4 | E/ci_verdict.rs | R242 | Keep: diagnostic evidence; not a new merge exception. |
| R245 | **Shown:** repair adopts only job newer than failed check and placement; earlier running repair finishes without consuming placed attempt, except explicit stop still parks; `D/repair.rs:26–83,210–223`. | t-912/t-1037/t-1534 | E/check_failures.rs | R214/R220 | Keep: owner placement and spend guard. |
| R246 | **Shown:** blocked-on-main repair spends no round; unchanged repair grants one recheck, not second repair; absent author/ruling parks; `D/repair.rs:26–45,164–205`. | parks.md §3a | E/check_failures.rs | R214/R245 | Keep: bounded repair and authority. |
| R247 | **Shown:** generated-only conflict runs regenerate without model unless ruling requires fix; rerooted checkout recreates merge before new repair; stopped/question/never-started jobs are not accepted repairs; `D/repair.rs:241–358`. | t-912; parks.md §2 | E/merge_generated.rs | R219/R245 | Keep: merge/ruling and result identity. |
| R248 | **Shown:** merge repair requires clean tree, marker-free nongenerated files and actual merge of expected head/main or later main, allowing single-parent follow-ups; `D/repair.rs:408–549`. | D-399-1; t-802 | E/merge_repairs.rs | R12/R247 | Keep: merge/review guard. |
| R249 | **Shown:** failed repair resets only after successful WIP save; renumber failure restores job head; repeated repairs notify without stopping; `D/repair.rs:541–624`. | t-542/t-802; parks.md §3 | E/merge_repairs.rs | R205/R248 | Keep: data preservation and diagnostic notice; no automatic split. |
| R250 | **Shown:** red-main reads count configured checks, distinguish running from outside-only failure, and look back to newest decided head; `D/repair.rs:676–746`. | repos.md §4; order.md §4 | E/ci_wait.rs | R242/R246 | Keep: merge/check routing boundary. |
| R251 | **Shown:** local base failure with green CI files host defect and advances atomically only when every suspect fails base or base times out; otherwise parks; `D/repair.rs:783–851`. | host-failure policy comment; not found | E/check_failures.rs | R212/R246 | Keep: existing local-check exception still requires CI gate. |
| R252 | **Shown:** plan-verify excludes planner families subject to model-list fallback; wrong output refuses success and plan result/note append together; `D/plan_steps.rs:10–62`. | pipeline.md §1; models.md §3 | Q/plan_placed.rs | R12/R241 | Keep: review/result guard. |
| R253 | **Shown:** gave-up fallback applies once per ticket only to ordinary build, blocked-other, unpinned, clean unchanged start/end and available next entry; moves transactionally with failed job end; `D/gave_up.rs:130–156,191–268`. | models.md §3 | E/models_and_titles.rs | R206/R229 | Keep: spend/permission/data guard; not ordinary retry budget. |
| R254 | **Shown:** model pin belongs to effective node list, no-longer-listed pin names refusal/wait rather than silent replacement; parked check/merge without failed model cannot pin; `D/model_pin.rs:20–61,112–199`. | D-185-1; models.md §3 | E/models_and_titles.rs | R253/R207 | Keep: owner model authority and spend. |
| R255 | **Shown:** verify resumes only its own review-node chain, never second review/refused retry; changed files/over-200-line fix/unread diff/no reviewer/model-age/harness refusal start fresh; `D/verify_resume.rs:21–41,134–246`. | D-1086-1; pipeline.md §4 reviewers | E/second_review_carry.rs | R208/R229/R239 | Keep: review independence and scope, not an ordinary lane resume. |

### Slot and service recovery details

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R256 | **Shown:** ci-ended commitment refuses already-ended/empty/merged head, excludes yard's own status and old rerun attempts; external observation fires only outside yard wait with unchanged record; `D/ci_ended.rs:28–218`. | roles.md §2a | E/ci_ended.rs | R222/R241 | Keep: wake correctness without circular wait on own verdict. |
| R257 | **Shown:** diagnosis test patch must apply before build; already-applied unsaved commit is saved once, failed save is not repeated into no-progress; `D/diagnosis_test.rs:14–89`. | review-rounds.md §2e | E/ci_mac.rs | R02/R240 | Keep: regression-proof and data-preservation guard. |
| R258 | **Shown:** expired/replaced owner-session ruling text is withheld from resumed park brief; tools-version loss parks instead of launching unpinned; `D/amend.rs:248–312`. | identities.md ticket 18; harness.md | E/ruled_parks.rs | R208/R254 | Keep: permission/authority boundary. |
| R259 | **Shown:** ordinary job cap allows at most one red-main fix per repo over cap, never over zero or ceiling; `S/gate/slots.rs:231–245`. | worker.md §6a | U/job_cap.rs | R90/R98 | Keep: spend/cap guard and scoped exception. |
| R260 | **Shown:** build admission reserves merge-check capacity and fitting red-main/marked priority, except urgent and higher priority cases; `S/gate/slots.rs:247–307`. | DECISION-1102-1 | S/gate/tests/order.rs | R259/R261 | Keep: work-order contract, not unconditional priority starvation. |
| R261 | **Shown:** one lock checks restoring, cap, repo clearing/ceiling, unread gauges, resource guards, spacing and build/test promises; `S/gate/slots.rs:308–372`. | repos.md resource rules; S3/S6 debt | S/gate/tests/jobs.rs | R260/R262 | Keep: spend/resource/admission guard; no setting audit. |
| R262 | **Shown:** reaping claimed holds requires durable expiry or confirmed local command absence; remote holds await worker check; ended jobs release all pools but slot-run holds follow own end; `S/gate/slots.rs:472–557`. | D-848-1; t-1969 | S/gate/tests/jobs.rs | R105/R261 | Keep: live-command protection and bounded cleanup. |
| R263 | **Shown:** ranked job waiters refresh current eligibility; stale pass drops waiter after a pass without request, while build-slot wait preserves place; `S/gate/slots.rs:623–740`. | worker.md §6b | S/gate/tests/order.rs | R259/R260 | Keep: fairness and no reservation by parked work. |
| R264 | **Shown:** ambiguous launch retains job slot until registration confirms absent; listed pending job keeps slot, existing-key reservation is idempotent; `S/gate/slots.rs:743–784`. | worker connection ambiguity comment; not found | U/lost_jobs.rs | R204/R259 | Keep: spend/duplicate-live-job guard. |
| R265 | **Shown:** registration forgets gauges until first fresh reading; restoration separately holds takes until ledger replay completes; `S/gate/slots.rs:806–839`. | D-180-1; t-1230 | S/gate/tests/jobs.rs | R105/R261 | Keep: distinct evidence barriers; do not collapse into host-connected. |
| R266 | **Shown:** slot wait refreshes fix/mark/priority before free admission, rejects out-of-order stale reads and rereads when slot freed during read; `S/gate/slots.rs:1040–1132`. | t-686/t-1509; DECISION-1102-1 | S/gate/tests/order.rs | R260/R263 | Keep: owner ordering and asynchronous-read race guard. |
| R267 | **Shown:** withdrawn wait takes nothing; grant persists hold before recording in-memory allocation; bounded/gone wait retains queue place only under order rules; `S/gate/slots.rs:1019–1038,1133–1218`. | durable grant comment; not found | S/gate/tests/jobs.rs | R261/R266 | Keep: stop and restart/cap safety. |
| R268 | **Shown:** first slot claim rereads CPU ceiling, renews unclaimed deadline while held, persists pid before claim; restored starts never move spacing clock backward; `S/gate/slots.rs:1233–1303`. | repos.md §5; CPU guard | S/gate/cpu_tests.rs | R261/R267 | Keep: resource start guard and restart spacing. |
| R269 | **Shown:** repo cache clear excludes all live builds and blocks new takes while clearing; confirmed stop alone frees slots; `S/gate/slots.rs:1319–1368`. | repos.md cache clearing; not found | S/gate/tests/jobs.rs | R261/R262 | Keep: data/check and live-slot boundary. |
| R270 | **Shown:** absent higher-ranked checks retain bounded turn; fitting equal waiters keep FIFO and only capacity they can actually use; spacing permits one next start; `S/gate/slots/order.rs:241–316`. | t-1509; slot-order rule | S/gate/tests/order.rs | R260/R266 | Keep: fairness; absent place is not an unbounded resource hold. |
| R271 | **Shown:** split-test admission independently checks test cap/restoring/unread/CPU and combined build/test memory/disk promises under same lock; restart restores held test slot identity; `S/gate/slots/test_slots.rs:60–106,147–164,180–242`. | ci-throughput.md §5 | S/gate/tests/test_slots.rs | R261/R265 | Keep: resource/check guard; no cap tuning. |
| R272 | **Shown:** successful split build frees build pool before tests; after test-slot wait rereads awaits-test to suppress stopped check; start-test failure frees test slot; `S/gate/gated.rs:379–445`. | ci-throughput.md §5 | S/gate/tests/test_slots.rs | R271/R267 | Keep: stop and resource boundary across two phases. |
| R273 | **Shown:** startup restores unfinished slots before admission; missing no-handle job is stopped by key before not-started end; stop failures keep reservation and retry, unread find fails startup; `S/pass.rs:368–504`. | worker.md §5; t-1230 | U/lost_jobs.rs | R262/R264/R265 | Keep: late-supervisor and duplicate-job guard. |
| R274 | **Shown:** registration ends absent jobs lost except no-handle claimed launch; review-worker jobs are excluded from lane-host recovery; `S/pass.rs:516–556`. | worker.md §5 | U/lost_jobs.rs | R273/R239 | Keep: placement and launch-in-flight identity. |
| R275 | **Shown:** restored slot-run hold preserves deadline, renews overdue unclaimed live guard, conservatively retains unread guards and sets aside surviving command directory before reuse; `S/pass.rs:573–663`. | D-848-1/D-848-5 | U/slot_wait.rs | R262/R268 | Keep: live-process and unrecoverable-data guard. |
| R276 | **Shown:** unconfirmed deployment defers local recovery/admission, confirmation restores before releases; remote hosts await registration; `S/pass.rs:710–774`. | worker.md §9a | U/job_cap.rs | R170/R265/R273 | Keep: deployment/startup boundary. |
| R277 | **Shown:** spent-by read error preserves unfinished job unless find confirms none; stopped queued check with no slot/handle ends explicitly; ended jobs free all pools; `S/pass.rs:780–835`. | t-1969; usage-loss comment | U/lost_jobs.rs | R204/R262/R273 | Keep: spend accounting and stop completion. |
| R278 | **Shown:** failed stop remains retry debt, except recorded-stop plus confirmed absence/supervisor-gone ends lost; missing listed key clears old retry and slots; `S/pass.rs:891–934`. | t-888 | U/lost_jobs.rs | R277/R264 | Keep: bounded recovery without freeing unknown live work. |
| R279 | **Shown:** each launch/resume/check-command reads current config; running handle continues on original runner; invalid new config refuses start, caps applied from current config; `S/pass.rs:316–331,1003–1132`. | live reload contract | S/gate/tests/jobs.rs | R90/R261 | Keep: admission authority; do not silently reuse withdrawn configuration. |

### Admission identities, placement and graph-walk detail

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R280 | **Shown:** unknown token or removed configured role refuses commands; reviewer/helper/owner-token identities have narrower command lists before ordinary authorization; `S/authz.rs:148–193,1069–1151`. | identities.md token scopes | U/enforce.rs | R110/R281 | Keep: permission boundary; helper reads do not grant lane authority. |
| R281 | **Shown:** worker close requires its own live claim and merged PR; ticket block/place/hold and host mark require role/admin; `S/authz.rs:230–316`. | identities.md §3; pipeline.md contract changes | U/enforce.rs | R04/R06/R126 | Keep: stop/reroute authority. |
| R282 | **Shown:** run permits role, own lane or worker's own claim; explicit holder is admin-only; `S/authz.rs:344–364`. | identities.md | U/enforce.rs | R90/R281 | Keep: launch permission, not merely a launch-cap check. |
| R283 | **Shown:** round acknowledgement, head approval and receipt invalidation require role/admin; `S/authz.rs:365–378`. | pipeline.md §5; second-review authority | U/enforce.rs | R18/R70/R210 | Keep: review/check authority. |
| R284 | **Shown:** override/ruling/proof waiver requires role/admin; model move and recheck allow owner too; ordinary lane unpark is own ticket and only the allowed park reasons; `S/authz.rs:380–435`. | models.md §3; identities.md | U/enforce.rs | R10/R213/R254 | Keep: scope of recovery is a permission, not generic retry. |
| R285 | **Shown:** priority, main-fix and host marks cannot be granted by a lane filing a ticket; newer authority rows remain applied regardless of warn enforcement; `S/authz.rs:206–220,1171–1330`. | order.md §§2/4; identities.md §3 | U/enforce.rs | R260/R281 | Keep: permission and admission-priority guard. |
| R286 | **Shown:** issued worker identity must still be live; file-token fallback is only for never-issued identity; trusted review identity and live scope are rechecked for each line; `S/workers/register.rs:231–398`. | identities.md worker/review trust | S/workers/tests/dead_holds.rs | R104/R105/R280 | Keep: connection lifetime does not extend revoked authority. |
| R287 | **Shown:** down review worker counts only after trust; stop while disconnected is permitted only under split/trusted lease policy after expiry, otherwise registration is required; `S/hosts.rs:217–297`. | worker.md lease policy | U/hosts.rs | R95/R105/R274 | Keep: process/permission protection; connectivity alone is insufficient. |
| R288 | **Shown:** host-down alert is once per outage; matching card closes only on connection; changed refusal is noted once; role runner availability remains independent; `S/hosts.rs:299–450`. | worker.md; not found for dedup origin | U/hosts.rs | R83/R104/R287 | Keep: distinct outage evidence, not evidence of redundant CI clocks. |
| R289 | **Shown:** forgetting host requires remote/disconnected host and lease grace, holds registration fence, parks lost work and releases claims/ends jobs; `S/hosts.rs:452–496`. | worker.md host forget | U/hosts.rs | R287/R290 | Keep: explicit authority and recovery/data boundary. |
| R290 | **Shown:** stop routes to recorded job host when repo disappeared or placement differs; missing unknown host is down, never local fallback; `S/live_lanes.rs:54–105,652–668`. | t-1776; host placement contract | U/placed_host.rs | R95/R289 | Keep: stop the real process, not another checkout's job. |
| R291 | **Shown:** role jobs use owner/account runner, not confined lane worker; slot helpers route to recorded host; `S/live_lanes.rs:406–464`. | roles.md §7; harness.md §1 | U/role_rows.rs | R110/R127 | Keep: permission/account and placement boundary. |
| R292 | **Shown:** explicit stop judges absence before stop tombstone, only for already-launched/nonclaimed nonreview work; failed stop is tolerated only when already confirmed gone; `S/live_lanes.rs:593–637`. | t-857/t-888 | U/lost_jobs.rs | R95/R278/R290 | Keep: no false absence from a stop's own tombstone. |
| R293 | **Shown:** forgotten ticket uses local clone for git/bundle rather than lost host; normal remote pass uses claim-bound lane token and failure to issue token fails launch; `S/live_lanes.rs:311–320,582–590,674–689,741–761`. | host-forget and identities contracts | U/lane_tokens.rs | R289/R290/R280 | Keep: data placement and permission boundary. |
| R294 | **Shown:** current config and trust select each new job/review runner; other-host checks require currently connected worker; running jobs retain their original runner; `S/live_lanes.rs:850–959`. | settings.md reload; repos.md §2 | U/job_cap.rs | R279/R286 | Keep: admission authority; no settings values audited. |
| R295 | **Shown:** reload holds account-change fence across busy-session/helper check and replace; active role account/runner change refuses; `S/reload.rs:96–127,135–169`. | roles.md §7 | inline S/reload.rs | R127/R291 | Keep: account/permission boundary, not a default-setting audit. |
| R296 | **Shown:** reload rechecks install/tokens/review trust before publication; failure leaves old live configuration; successful reload resumes activation scheduling and wakes dispatcher; `S/reload.rs:101–127,173–193`. | settings.md reload contract | inline S/reload.rs | R286/R295 | Keep: trusted-start boundary; fixed-key settings themselves out of scope. |
| R297 | **Shown:** role removal serializes reload, stages reversible file moves, checks no work again before revoking tokens/closing topics; racing work restores configuration; `S/roles_d.rs:273–435`. | roles.md removal amendment | inline S/roles_d.rs | R126/R295 | Keep: permission and unrecoverable-work guard. |
| R298 | **Shown:** helper wait binds caller to activation/role authority; helper kill requires caller/admin; `V/commands.rs:832–1022`. | roles.md helpers | U/role_rows.rs | R110/R291 | Keep: lifecycle permission; exact helper ownership still enforced at store boundary. |
| R299 | **Shown:** job end binds lane/reviewer token to exact job; lane stop runs under start fence, records stop/park before attempting process stop and retains retry debt; `V/commands.rs:992–1047,1390–1510`. | identities.md; stop-first command contract | U/lane_tokens.rs | R91/R278/R280 | Keep: verdict fencing and stop/admission race guard. |
| R300 | **Shown:** commands that start/stop sessions, rotate authority or restart workers require deployment confirmation; `V/checks.rs:490–530`. | worker.md §9a | V/deploy_start_tests.rs | R170/R276/R299 | Keep: deployment permission/availability fence. |
| R301 | **Shown:** resolution chooses full-review reset on unconflicted changes, excess added/dropped lines, binary conflict or always-full path; uncounted paths skip only numeric counts; `C/measure.rs:54–86`. | conductor-holes.md §4; t-802 | inline C/measure.rs | R43/R65/R70 | Keep: review guard; always-full is checked before uncounted exclusion. |
| R302 | **Shown:** post-merge follow-up changes count under same line/path rules, but only merge resolution determines unconflicted-file trigger; `C/measure.rs:54–86,175–206`. | t-802 | inline C/measure.rs | R301/R222 | Keep: review reset includes repair's later commits. |
| R303 | **Shown:** answer target must be an on-demand job node no later than asking node; repair/CI-fix cannot be invoked this way; `C/pipeline.rs:515–551`. | pipeline.md answer contract | inline C/pipeline.rs | R06/R284 | Keep: reroute guard, not arbitrary graph teleport. |
| R304 | **Shown:** generic job/command limit uses visit count and acknowledgement, excluding fix/repair/CI-fix which have their own counters; `C/pipeline.rs:580–604`. | pipeline.md node limits | inline C/pipeline.rs | R18/R19/R60 | Keep: spend guard; distinct counters are intentional. |
| R305 | **Shown:** absent worktree selects claim before graph; explicit sent-back job overrides ordinary walk; placement at member starts at its group; `C/pipeline.rs:653–684`. | pipeline.md placement/answer contract | Q/pipeline.rs | R06/R303 | Keep: explicit reroute with authority checked at writer. |
| R306 | **Shown:** only matching park nodes consume ordered park releases; skipped when predicate does not match; `C/pipeline.rs:699–704`. | pipeline.md park nodes | Q/pipeline.rs | R13/R305 | Keep: unpark releases one intended gate, not every future park. |
| R307 | **Shown:** findings carried across review/group approvals return to merge guard rather than silently publishing; job node alone clears carried flag; `C/pipeline.rs:718–744`. | pipeline.md group/review contract | E/group_checks.rs | R14/R16/R310 | Keep: review guard across configured edges. |
| R308 | **Shown:** group runs every review even after failed check; check pass stands only on current head since latest fix; `C/pipeline.rs:773–802`. | D-1738-1 | E/group_checks.rs | R194/R307 | Keep: review/check guard; failing check is input to group's fix. |
| R309 | **Shown:** job revisits need matching run count; placements owe fresh build/fix/repair; outstanding fix verification precedes another fix; `C/pipeline.rs:809–901,1012–1037`. | t-1037/t-898; D-921-1 | Q/pipeline.rs | R304/R305/R310 | Keep: spend/review and placement contract. |
| R310 | **Shown:** fix may pass with no findings/group failure/owed fix only when head CI passed; CI-fix remains owed only while failure stands on that head; `C/pipeline.rs:887–905`. | D-803-1; CI throughput §3 | E/fix_ci.rs | R60/R307/R309 | Keep: scoped no-work test, not unconditional skip. |
| R311 | **Shown:** plan and plan-verdict visits count from latest plan placement, each revisit needs its own result; `C/pipeline.rs:908–924,995–1009`. | t-1198/t-1260 | inline C/pipeline.rs | R251/R305 | Keep: review/loop guard; old plan cannot satisfy new placement. |
| R312 | **Shown:** check revisit needs its own current-head result; nonreceipted command ignores passes before fix and counts each visit; `C/pipeline.rs:927–963`. | pipeline.md command/receipt contract | Q/pipeline.rs | R210/R211/R308 | Keep: check guard; identical tree alone cannot satisfy a nonreceipted command. |
| R313 | **Shown:** second review only runs when due and after open findings; unread review or merge resolution demands review, owning node verifies outstanding fix; `C/pipeline.rs:967–986,1070–1082`. | second-review policy; D-921-1 | Q/pipeline.rs | R70/R80/R309 | Keep: review guard, not generic job revisiting. |
| R314 | **Shown:** merge guard requires head, configured check, every owed review, resolved merge review, verified fix, no findings, pushed PR and green CI; order respects reviews-before-publish shape; `C/pipeline.rs:1130–1177`. | pipeline.md merge guard | Q/pipeline.rs | R12/R65/R69/R307 | Keep: merge/review/check guards regardless of graph edges. |
| R315 | **Shown:** review counts only after all covering placements; coverage walks nonjob edges/groups and excludes implicit second-review coverage; `C/pipeline.rs:1193–1278`. | D-1773-1 | Q/pipeline.rs | R305/R313/R314 | Keep: placement cannot silently reuse prior review. |
| R316 | **Shown:** placement refuses commit-dependent node without recorded head and second-review placement when no due review or role approval replaces it; `C/pipeline.rs:1283–1327`. | second-review authority; pipeline.md placement | Q/pipeline.rs | R283/R305/R315 | Keep: review/permission and executable-placement guard. |
| R317 | **Shown:** last completed node missing/type-changed in current pipeline parks changed graph; legacy events map to explicit default node names with narrow compatibility fallback; `C/pipeline.rs:1372–1452`. | pipeline.md position derivation | inline C/pipeline.rs | R05/R305 | Keep: persisted progress must not silently reinterpret changed graph. |

### Role-session lifecycle detail

The engine calls the store for due improvement/status/stand-up scheduling and startable-row eligibility. Those are store-owned policies, not duplicated scheduling implementations inside service; R318 identifies the call boundary without claiming that reading the caller proves each store policy.

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R318 | **Shown:** tick queues due improvement/status/stand-up work, polls running activations/helpers before sweeping roles, then reads startable rows; rechecks global activation hold before each launch; `yard/src/activations.rs:50–90`. | roles.md §§3–5; R5 | A/tests/pass.rs | R113/R125/R319 | Keep: scheduling/hold ordering; exact store eligibility is a called boundary. |
| R319 | **Shown:** failed queued start ends failed; already-running row survives ambiguous launch for key recovery, rather than starting a duplicate; `yard/src/activations.rs:91–106`. | contracts.md rule 11 | A/tests/unstarted.rs | R264/R318/R320 | Keep: spend and live-session guard. |
| R320 | **Shown:** explicit stop wins; completed result is judged before age timeout; failed cut is interrupted only if older than service run and never seen alive in it; `yard/src/activations.rs:129–161,252–261`. | D-1114-1/2 | A/tests/ends.rs | R113/R114/R319 | Keep: do not retry owner-stop or misclassify completed work. |
| R321 | **Shown:** live activation records usage and stops on confirmed compactions beyond restored count; unknown compaction observation does not invent a count; `yard/src/activations.rs:162–223,265–282`. | roles.md §10 | A/tests/compaction.rs | R114/R320 | Keep: session-state and spend accounting boundary. |
| R322 | **Shown:** stop/timeout/compaction or missing handle stops key before row end; helpers cancel first, kept helpers survive except explicit stop; unread result leaves row running; `yard/src/activations.rs:118–220`. | roles.md §§3/10; harness.md §1 | A/tests/helpers.rs | R111/R112/R321 | Keep: late launch, stop and delegated-spend guard. |
| R323 | **Shown:** reminder batch drops overflow to next sweep; shared sweep splits capacity overflow before moving normal-model members out of cheap part; `yard/src/activations.rs:914–949`. | roles.md sweep/reminder contract | A/tests/sweeps.rs | R125/R318/R324 | Keep: omitted reminders must not be marked delivered. |
| R324 | **Shown:** start requires charter/model, reads cursors before brief and marks decision horizon before loading decisions; prior reset, model/harness/age and hooks determine fresh versus resumed session; `yard/src/activations.rs:1038–1243`. | roles.md §§3/10; D-172-1/2; D-tokens-1 | A/tests/resume.rs | R127/R323/R325 | Keep: permission/read-horizon and session compatibility. |
| R325 | **Shown:** first failed nonresumed run may resume once; compacted/repeated failed resume starts fresh; unknown prior usage with unread owner words prevents one-line recovery; `yard/src/activations.rs:1183–1243`. | roles.md §3; D-tokens-1 | A/tests/resume.rs | R320/R324 | Keep: bounded retry and owner-message preservation. |
| R326 | **Shown:** stand-up adopts improvement session only if unset/unreset topic conversation, settled result, known warm supervisor finish, same model/harness and resumable handle; no-hook unknown/large context refuses adoption; `yard/src/activations.rs:1244–1260,1718–1760`. | roles.md §4 | A/tests/standup.rs | R324/R325 | Keep: no resurrection of reset or stale conversation. |
| R327 | **Shown:** empty activation batch is skipped after brief; moved owner thread records required normal-model move and owner-thread identity; new owner words move cheap nonowner-thread run to normal fresh start; `yard/src/activations.rs:881–909,1275–1297,1550–1574`. | D-1777-2; owner-word model policy | A/tests/wake_models.rs | R323/R324 | Keep: spend/owner-message contract, not model setting retuning. |
| R328 | **Shown:** account lookup and runner readiness precede start mark; activation token binds account with supervisor-bounded expiry; authority/auto-mode file must load before launch; `yard/src/activations.rs:1303–1368`. | roles.md §§1/7 | A/tests/starts.rs | R291/R295/R319 | Keep: permission/account and spend/time boundary. |
| R329 | **Shown:** one-line restart is allowed only if nothing new was missed; otherwise resume prompt includes new writes/posts/owner words and met commitments; only listed event advances cursor; `yard/src/activations.rs:1407–1549`. | D-1475-1; roles.md §§2a/10 | A/tests/resume.rs | R324/R325/R330 | Keep: no dropped decision/message from abbreviated resume. |
| R330 | **Shown:** carry-seen failure falls back fresh; failed resume restores prior horizon then starts fresh; fresh/resume record their actual delivered messages/cursors and mark activation restarted only after handle exists; `yard/src/activations.rs:1576–1697`. | roles.md §10 | A/tests/resume.rs | R319/R324/R329 | Keep: authority horizon and delivery accounting. |
| R331 | **Shown:** one-line prompt retains old fixed hash/write/action cursor; actual prompt deliveries and owner messages are recorded, not fresh brief's unsent content; `yard/src/activations.rs:961–1010`. | roles.md §10 shown-sequence contract | A/tests/resume.rs | R329/R330 | Keep: resume cannot claim unread authority. |

### Event-fold reset and recovery detail

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R332 | **Shown:** diagnosis chooses local/CI/host proof; refused host is no proof; rediagnose/capture clears earlier proof and cause ruling, capture returns to ordinary diagnosis list; `C/position/fold.rs:360–426`. | review-rounds.md diagnosis/proof; D-823-11 | Q/pipeline.rs | R14/R24/R324 | Keep: proof and ruling scope; host mark repairs refusal only for diagnosed host (`:1649–1666`). |
| R333 | **Shown:** ticket reopen resets work state but retains questions, ruled-out causes, captures and once-only role/round history; `C/position/fold.rs:430–450`. | quiet-close/reopen policy | Q/pipeline.rs | R01/R04/R332 | Keep: explicit reopening is not budget/history erasure. |
| R334 | **Shown:** failed check supersedes pass on same head; comparison attaches only to matching job; successful check resets repair/unnamed streak and settles owed work; `C/position/fold.rs:484–571`. | D-244-1; t-702 | E/check_repeat.rs | R42/R212/R312 | Keep: check/review and scoped failure evidence. |
| R335 | **Shown:** placement supersedes answer target but not open findings, resets command/park traversal and placement baselines; parked check failure is retained for later ruling; `C/position/fold.rs:607–665`. | t-1463/t-1260 | Q/pipeline.rs | R305/R306/R315 | Keep: placement reroutes work without settling findings or spending ruling. |
| R336 | **Shown:** main-red retry does not spend repair; unchanged repair owes one rerun with no second ordinary repair; repaired check clears reviews unless outstanding verify covers its diff; `C/position/fold.rs:674–700`. | D-241-1; check-repeat policy | E/check_repeat.rs | R42/R214/R334 | Keep: spend and review guards. |
| R337 | **Shown:** hand worktree move invalidates check/reviews except diff already awaiting verify; adopted pushed head additionally ends old verify and invalidates CI; same-tree push rebuild alone transfers check/command receipts; `C/position/fold.rs:702–756`. | t-1696; receipt/adopt contract | Q/pipeline.rs | R210/R309/R314 | Keep: explicitly different provenance; never merge invalidation into unconditional reset or reuse. |
| R338 | **Shown:** CI pass clears fallback fix request/failure; main merge clears old repair evidence; repaired merge grants one check repair and records resolution review; full measured resolution resets code/behaviour instead of merge-only review; `C/position/fold.rs:764–883`. | D-52-1/D-241-1; t-1104/t-1587 | E/ci_merge_save.rs | R60/R301/R302 | Keep: merge/review and bounded repair scope. |
| R339 | **Shown:** main-before-rerun records original failure identity and increments unnamed escape but not timeout; grants repair on merged head and ends stale conflict repair; `C/position/fold.rs:887–923`. | t-1226 | E/check_repeat.rs | R42/R214/R338 | Keep: no reset of repeated-failure brake by merging main. |
| R340 | **Shown:** requested rerun invalidates same-head green/failure, unions tests/checks and replaces attempt for same run; suspected flake and blocked CI-fix each spend a CI round; `C/position/fold.rs:925–981,1038–1059`. | ci-throughput.md §3 | E/fix_ci.rs | R60/R61/R241 | Keep: check/spend identity and interruption-safe request accounting. |
| R341 | **Shown:** changed CI-fix after reviewed head creates scoped verify, preserving earlier unverified fix base; graph CI-fix increments CI rounds, not ordinary review rounds; `C/position/fold.rs:1062–1123`. | t-1774 | E/fix_ci.rs | R60/R309/R313 | Keep: review/spend scopes; don't unify counters. |
| R342 | **Shown:** ordinary fix preserves pending verify base, workflow-ruling fix is no review round, first head with no base requires full reviews; check-only fix has own count and combined verify diff; `C/position/fold.rs:1124–1210`. | t-1696; parks.md §3b | E/group_checks.rs | R18/R341/R313 | Keep: review and bounded fix accounting. |
| R343 | **Shown:** verify retains environment evidence only for still-environment findings, excludes settled/deferred ids, grants missing-quote one retry, and counts neither refused nor unsent findings toward stuck; `C/position/fold.rs:1219–1326`. | D-203-1; review-rounds.md §1d; t-616 | Q/rounds.rs | R14/R15/R16/R313 | Keep: review/evidence and bounded retry safeguards, not equivalent empty verdicts. |
| R344 | **Shown:** deferred/settled findings cannot reopen through later verify; cause correction changes environment/spec-gap handling without another finding; `C/position/fold.rs:1327–1347`. | t-757 | Q/rounds.rs | R14/R15/R343 | Keep: recorded ruling/finding authority. |
| R345 | **Shown:** park holds refusal/stuck brake until unpark, retains surveyor ruling's unfinished fix, ends conflict repair only on conflict/environment/denied; `C/position/fold.rs:1371–1399`. | parks.md; D-239-4 | E/ruled_parks.rs | R02/R11/R16/R346 | Keep: recovery scope; generic reset would erase unfinished decision. |
| R346 | **Shown:** unpark clears loss streaks; CI-job substitution re-requires proof while explicit waiver clears it; environment unpark re-verifies once and rolls back only previously counted findings; `C/position/fold.rs:1400–1454`. | review-rounds.md §2c; environment retry contract | E/ruled_parks.rs | R284/R332/R343 | Keep: proof/authority and bounded accounting. |
| R347 | **Shown:** decision-bearing spec-gap ruling releases named surveyor holds; workflow close-save release retries save, other parked unmerged close is cleared and needs fresh close request; `C/position/fold.rs:1455–1487`. | t-616; parks.md §3b | E/ruled_parks.rs | R04/R15/R258 | Keep: scoped authority and data-preservation boundary. |
| R348 | **Shown:** plain check unpark reruns without new repair; ruling repairs retained failure; scoped recheck runs check first; conflict/workflow/surveyor rulings each owe different action, and later ruling restores placed-over failure; `C/position/fold.rs:1488–1608`. | D-239-1/2/4; t-912/t-263 | E/ruled_parks.rs | R214/R284/R335 | Keep: distinct permission/retry scopes, not one retry switch. |
| R349 | **Shown:** ruling can owe another fix after stuck/round/CI brake but does not replace absolute round maximum; unpark resets refusal/stuck counters only for held reason; `C/position/fold.rs:1609–1632`, `C/position.rs:399–430`. | D-239-4; rounds contract | Q/round_limit.rs | R18/R19/R345 | Keep: spend limit and explicitly scoped recovery. |
| R350 | **Shown:** cancelled main-fix run is tracked per attempt; confirmed cancel refusal removes only identical attempt, never a newer cancellation; `C/position/fold.rs:1639–1649`. | ci-throughput.md §6 | E/ci_verdict.rs | R241/R340 | Keep: CI/check identity guard. |
| R351 | **Shown:** head change or completed check/command clears loss streak; head/unpark/placement clears visit results and only current-head still-valid pass/failure counts; `C/position/fold.rs:1673–1708`. | loss-streak and graph-visit contract | Q/pipeline.rs | R212/R213/R312/R334 | Keep: bounded retry reset, not every event resets budget. |

### Command-admission and delivery boundaries

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R352 | **Shown:** helper wait is marked read only after successful response delivery, not merely command completion; reader disconnect ends wait without pretending delivery; `S/server.rs:168–228,1223–1235`. | harness.md kept-reader contract | U/closed_peer.rs | R112/R140/R298 | Keep: completion wake must survive undelivered answer. |
| R353 | **Shown:** revoking worker tokens holds all worker gates; first rotated-token use does same, old connection closes before command returns; `S/server.rs:392–402,478–488`. | identities.md amendment 2026-12-06 | U/tokens.rs | R286/R280 | Keep: permission revocation must fence in-flight lines. |
| R354 | **Shown:** network commands require live bearer regardless of enforcement mode; retired token always refuses; unread token store cannot fall back for role/lane/reviewer/helper tokens; `S/server.rs:287–311,491–554`. | identities.md | U/enforce.rs | R280/R286 | Keep: permission boundary; legacy fallback is not permission to broaden scoped tokens. |
| R355 | **Shown:** revoked token exception permits only scoped own-job slot free; ordinary authorization still handles every other command; `S/server.rs:435–473`. | owner-stop revokes token before slot guard ends | U/lane_tokens.rs | R262/R280/R354 | Keep: resource release exception, not renewed launch authority. |
| R356 | **Shown:** activation-purpose restrictions gate improve/status/stand-up writes; improve/stand-up depend on enforced mode, status always checks; helper bypass does not grant role writes; `S/server.rs:555–592`. | roles.md §§3/4 | A/tests/standup.rs | R280/R324 | Keep: permission boundary; no mode change proposed. |
| R357 | **Shown:** lane cannot post board messages, set priority/main-fix/host marks in any enforcement mode; reviewer and owner-token restricted lists also always hold; `S/server.rs:593–637`. | console-api.md board; order.md §4 | U/enforce.rs | R285/R354 | Keep: don't turn repository text into role instructions. |
| R358 | **Shown:** caller identity replaces typed filer/by; claimed-name mismatches refuse with scoped admin exceptions, helper restrictions always enforced; `S/server.rs:365–390,638–681`. | identities.md; t-837/D-837-1 | U/enforce.rs | R281/R284/R357 | Keep: authority cannot be forged in command arguments. |
| R359 | **Shown:** unconfirmed deployment refusal records no activation refusal and executes nothing; normal refusal records activation evidence, success alone wakes relevant dispatcher work; `S/server.rs:345–364,404–430`. | worker.md §9a; roles.md §4 | V/deploy_start_tests.rs | R276/R300 | Keep: deployment barrier must not look like role misbehaviour. |
| R360 | **Shown:** helper options refuse output without slot, kept/slot edit conflicts, repo without edit/slot, or edit without repo before helper launch; `S/server.rs:835–875`. | harness.md helper/edit contract | A/tests/edit.rs | R110/R135 | Keep: executable route and permission boundary. |
| R361 | **Shown:** job stop reads worktree first, tolerates unread only for host-down lease path, then fences starts; dequeues recorded stop and frees only jobs actually ended even if stop fails; `S/server.rs:893–947`. | D-857-1; stop/start race | U/lost_jobs.rs | R287/R292/R299 | Keep: data/process and resource boundary. |
| R362 | **Shown:** adding CI-ended/main-green commitment first reads current external state before writing trigger; paths are refused in server request in favour of supplied content; `S/server.rs:695–710`. | roles.md §2a; content-only command boundary | E/ci_ended.rs | R256/R318 | Keep: no missed already-satisfied wake or unauthorized local-path read. |

### Deployment-helper and durable-identity detail

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R363 | **Shown:** install polling deduplicates by deployment order/host, forgets earlier orders, retries only missing answer; returned helper answer is evidence independent of connection; `S/deploy/helpers.rs:183–230`. | worker.md §9a | S/deploy/tests.rs | R156/R173/R174 | Keep: uncertainty and idempotence boundary. |
| R364 | **Shown:** desired worker update excludes own host, pre-install/ending/left-out running deploy; completed keep updates omitted hosts, rollback follows own restored build; build prefix must match running service; `S/deploy/helpers.rs:278–339`. | worker.md §9a | S/deploy/tests.rs | R156/R175/R363 | Keep: fleet consistency, not generic retry. |
| R365 | **Shown:** unanswered update order reissues and alerts once; terminal refusal/wrong running build alerts but does not repeatedly install; fetch token is scoped read-only to deploy's recorded repo; `S/deploy/helpers.rs:91–109,239–270,348–407`. | worker.md §9a | S/deploy/tests.rs | R286/R363/R364 | Keep: permission and bounded retry/alert boundary. |
| R366 | **Shown:** placed-stop groups by actual execution/review host, continues other hosts after one fails and returns first failure; already-ended requested key frees all pools; `S/stop_placed.rs:23–80`. | t-1776/D-1776-1 | U/placed_host.rs | R290/R292/R278 | Keep: one unreachable host must not prevent confirmed stops elsewhere. |
| R367 | **Shown:** token issue/revoke/list admin-only; role issue needs configured role and bound account; rotate needs valid own role/worker/owner token and preserves scope, lane cannot rotate; `S/tokens.rs:34–162,177–209`. | identities.md | U/tokens.rs | R280/R353 | Keep: launch/stop authority; expiry values remain outside this audit. |
| R368 | **Shown:** cached lane credential is reused only for live claim generation and live token; issuance transaction refuses raced stop/lapsed claim and removes stale cache; `S/tokens.rs:239–282`. | identities.md claim-bound tokens | U/lane_tokens.rs | R293/R355/R367 | Keep: stopped lane cannot mint replacement authority. |
| R369 | **Shown:** only checks automatically take build slots; activation/helper/summary do not take ticket-job slots and have separate limits; job rank uses effective priority, fix/urgent/host mark then claim age/id; `S/gate.rs:25–95,100–151`. | D-340-1; DECISION-1102-1 | S/gate/tests/order.rs | R132/R259/R260 | Keep: separate spend/resource pools, not exemptions from all limits. |
| R370 | **Shown:** build main-fix priority requires open marked ticket and repo actually red; unread mark/priority/red-main data falls back plain ordering; `S/gate.rs:231–271`. | order.md amendment 2026-12-12 | S/gate/tests/order.rs | R260/R266/R369 | Keep: no uncertain evidence grants exceptional admission. |

### Adoption, review replacement and evidence readers

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R371 | **Shown:** adoption requires last effective head-moved park, worktree/pushed/PR facts and nonblank note; host is read before PR, then one immutable PR head is used; `C/adopt.rs:26–78,142–149`. | adopt.rs contract; incident not found | E/adoption_and_notes.rs | R290/R338 | Keep: explicit recovery authority, not ordinary unpark. |
| R372 | **Shown:** adoption requires clean stable worktree and descendant heads, unless explicit rewritten permission; even rewritten cannot discard never-pushed work; recheck follows ancestry fetch; `C/adopt.rs:168–210`. | adopt.rs contract; incident not found | E/adoption_and_notes.rs | R371/R373 | Keep: work preservation and review invalidation. |
| R373 | **Shown:** move uses reset-keep after fresh clean/head check; adopt+unpark writes atomically only at unchanged event seq/head/ancestry; failed write restores old head only while still at adopted head; `C/adopt.rs:82–138,220–251`. | adopt.rs contract; incident not found | E/adoption_and_notes.rs | R371/R372 | Keep: raced human commit must not be overwritten; unread post-reset head recovery remains conservative evidence to inspect before altering. |
| R374 | **Shown:** only newest review of same kind/node/head supersedes omitted open findings permanently, removing stuck/surveyor counts; other head/node and pre-placement findings survive; `C/supersede.rs:18–55`. | review-rounds.md §1i | C/supersede.rs | R335/R343 | Keep: review scope; inline public-fold tests read, not run. |
| R375 | **Shown:** size excludes generated/lock/snapshot paths and pairs nonblank moved text only across counted paths, ignoring leading indent; saturation bounds arithmetic; `C/split.rs:49–114`. | t-1151; t-1195 | C/split.rs; E/split.rs | R119/R218 | Keep: governs split backstop, not an independent file-size gate; no threshold/settings audit. |
| R376 | **Shown:** hand PR verdict skips forks unread and ticket-owned branches; pending never posts, same head/state/description/runs suppresses duplicate post; one failed PR read does not stop the others; `C/hand_verdict.rs:39–114`. | ci-throughput.md §1 | E/ci_verdict.rs | R377–R379 | Keep: CI/merge guard and artifact trust boundary. |
| R377 | **Shown:** no/unfinished/cancelled/unconcluded run leaves verdict pending; non-test failures cannot be forgiven, except failed build parts covered by a failed report job; skipped report jobs are skipped; `C/verdict.rs:168–215`. | ci-throughput.md §1; D-858-1 | C/verdict/tests.rs; E/ci_verdict.rs | R59/R378/R379 | Keep: merge gate. |
| R378 | **Shown:** missing/unreadable artifacts, failed-job unrun binaries, failure without failed test and stale quarantine entries fail independently; successful report job vouches for binaries with no cases; `C/verdict.rs:216–294`. | t-983; t-1252; ci-throughput.md prerequisites | C/verdict/tests.rs | R377/R379 | Keep: no blanket known-main forgiveness. |
| R379 | **Shown:** only exact full test identity on known-failing main is forgiven in that mode; fixes-main targets never forgiven and flake-fail includes retries that passed; unread main yields no forgiveness; `C/verdict.rs:354–386,414–426`. | ci-throughput.md §1 | C/verdict/tests.rs; E/flake_policy.rs | R377/R378 | Keep: merge check; target suffix compatibility is explicit. |
| R380 | **Shown:** workflow edit must differ from both remote and base; permissions compared semantically at all YAML levels against remote else base; new file asks, whole deletion does not, unparsed changes ask; `C/workflow_edit.rs:41–61,97–140`. | D-161-1 | C/workflow_edit.rs | R67/R219 | Keep: permission guard, including flow mappings and merge resolutions. |
| R381 | **Shown:** workflow refusal is recognized separately even when blob comparison allowed push; `C/workflow_edit.rs:77–90`. | t-1170 via D/filing.rs tests | C/workflow_edit.rs; D/filing.rs | R380/R67/R219 | Keep: upstream refusal cannot be converted into success. |
| R382 | **Shown:** latest verify quote is carried to fix; previously-fixed findings left open carry survival note; an answer other than fixed or saying already without normalized 40-character reason quote records smell, not permission to close; `C/fix_quotes.rs:29–75,110–152`. | t-292/D-292-1; t-1816 | C/fix_quotes.rs | R343/R344 | Keep: evidence/review boundary, not a retry budget. |
| R383 | **Shown:** strict event reader fails with ticket/seq/name; lenient summaries log/count dropped rows and expose latest in status; `C/event_read.rs:48–100`. | t-1090 | C/event_read.rs | strict conductor history versus lenient status summaries | Keep: a brake cannot silently skip unread evidence; no generic lenient-reader consolidation. |
| R384 | **Shown:** missing-CI path-filter explanation defaults may-run on unknown syntax or empty changed paths; only all relevant triggers dropping all paths establishes ignored; `C/path_filter.rs:24–129`. | parks.md §2 | C/path_filter.rs | R49 | Keep: conservative cause, not authorization to bypass CI. |

### Final service lifecycle boundaries

| Id | Decision and evidence at source commit | Origin | T footprint | Reads / overrides | Verdict and reason |
|---|---|---|---|---|---|
| R385 | **Shown:** shared start fence spans record read through runner start; Stop waits for existing starts, commits park alone, then scans jobs; stopped fence blocks later starts; `S/gate/starts.rs:54–106,135–143`. | console-api.md stop-lane | S/gate/tests/jobs.rs | R30/R143/R361 | Keep: owner's Stop guarantee; no replacement by a stale preflight read. |
| R386 | **Shown:** global and repo pauses compose with OR; stored pause and post commit before memory updates; restart restores both, resume clears only global pause; `S/mod.rs:349–433`. | settings.md pause semantics (values excluded) | S/tests.rs | R90/R92/R387 | Keep: independent operator controls; second pause preserves original time. |
| R387 | **Shown:** issue poll/import serialize per repo; polling rechecks pause before each issue, import must reread config after waiting; `S/mod.rs:504–542`. | move.md §5 | S/tests.rs | R386 | Keep: admission while import waits; issue synchronization internals outside this audit. |
| R388 | **Shown:** failed stop keeps original since time and blocks by key until confirmed stopped; slot pool created for awaited host starts restoring and installs durable ledger; `S/mod.rs:560–589,624–661`. | t-888; t-1230 | U/lost_jobs.rs; S/gate/tests/jobs.rs | R95/R105/R366 | Keep: restart cannot lend an unconfirmed live hold. |
| R389 | **Shown:** deploy requires no existing deploy and all non-omitted workers connected; own host cannot be omitted, review worker counts only with trust and live token; begin atomically refuses raced deploy; `S/deploy/checks.rs:28–35,74–77,102–162`. | worker.md §9a | S/deploy/tests.rs | R156/R363 | Keep: coherent stop/drain/install boundary. |
| R390 | **Shown:** deploy/rollback refuses changed noninstalled units unless hand step acknowledged; comparison requires connected code host, running build and known repo; `S/deploy/checks.rs:169–200`. | worker.md §9a | S/deploy/tests.rs | R389/R391/R393 | Keep: update must not strand worker/startup contract. |
| R391 | **Shown:** deploy picks green completed push run only; no green in newest 50 blocks even named older green; named hash must be full, already-running build refuses; `S/deploy_pick.rs:44–90,150–158`; `S/deploy/start.rs:65–89`. | worker.md §9a | S/deploy_pick/tests.rs; S/deploy/tests.rs | R389/R390 | Keep: deployment check, not ordinary ticket retry. |
| R392 | **Shown:** deploy stop refuses while builds changing or already kept; accepted stop revokes under worker fence, restores caps and alerts chief unless caller is chief; `S/deploy/start.rs:246–295`. | worker.md §9a | S/deploy/tests.rs | R156/R363/R389 | Keep: no half-updated fleet resume. |
| R393 | **Shown:** rollback requires recorded current kept deploy, unchanged schema and helper's previous build; migration names backup but never automatically restores it; `S/deploy/rollback.rs:52–94`. | worker.md §9a | S/deploy/tests.rs | R389/R390/R392 | Keep: unrecoverable post-migration records must not be discarded. |
| R394 | **Shown:** untrusted request line has byte ceiling and whole-line deadline rather than resetting deadline for each byte; `S/lines.rs:12–22,54–65`. | lines.rs contract; incident not found | S/lines.rs | R352/R353 | Keep: request-admission protection, not role timeout. |
| R395 | **Shown:** cancelled run hides only same run at/before recorded attempt or cancelled later attempt; later independently failed attempt remains real; `C/position/facts.rs:24–43`. | t-913 | E/fix_cancel.rs | R350/R351 | Keep: CI/review guard, legacy no-attempt payload remains readable. |
| R396 | **Shown:** placed check drops owed repair/failure but keeps repair limits and surveyor/workflow ruling; park failure is recovered only from matching step/reason/log evidence; `C/position/facts.rs:570–637`. | t-1463; t-912; facts.rs contracts | Q/pipeline.rs; Q/rounds.rs | R335/R346 | Keep: no generic clear-all reset. |
| R397 | **Shown:** mark-ready records one rate-limited retry, claim loss aborts, other/refused or repeated failures park; `D/pr.rs:94–127`. | D-631-1 | E/ci_wait.rs | R12/R216 | Keep: merge guard. Comment mentions transient 5xx/timeout, but actual special retry matches RateLimited only; listed below, not corrected. |
| R398 | **Shown:** second-review approval must match current head and configured role/admin; carry requires only first-parent main merges plus byte-identical diff; unread comparison carries nothing; `D/pr.rs:180–220,324–369`. | DECISION-1062-1 | E/second_review_carry.rs | R195/R313/R399 | Keep: review/permission guard. |
| R399 | **Shown:** check-changing paths require role approval, not ordinary second review; placement invalidates review coverage; different-family rule rechecks subsequent authors; per-head alert precedes due event and resolves on approval/no-path/standing review; `D/pr.rs:173–322`. | t-1158; move.md second-review | E/nodes_and_second_review.rs; E/placed_reviews.rs | R398/R315 | Keep: check/review/permission guard, no alert suppression on uncertain reads. |
| R400 | **Shown:** tier rereads events and set tier at each launch; first deep-path touch records permanent raise; missing issue required by subject template parks; `D/pr.rs:377–400,583–609`. | repos.md subjects; D-655-1 | E/models_and_titles.rs | launch model selection and PR subject prerequisites | Keep: rerouting and explicit missing-input stop; settings values excluded. |
| R401 | **Shown:** unrecorded rebuilt push requires recognized parent shape and equal tree readings before preserving checks/reviews; `D/pr.rs:783–834`. **Shown:** two failed tree reads compare equal through `.ok()` after the shape check. **Suspected:** caller-visible preservation of unproved review/check evidence; prove public push recovery under paired read failures before changing this path. | D-894-1; incident for paired-read case not found | E/adoption_and_notes.rs | R338/R402 | Keep: review-preservation guard; require successful tree equality if reproducing uncertainty, never remove it. |
| R402 | **Shown:** moved placement discards stale host worktree, uses explicitly saved start rather than abandoned WIP; missing no-save/no-branch case takes lane back before fresh checkout; reroot+head update atomic; `D/pr.rs:849–949`. | D-396-1 | U/placed_host.rs | R290/R401 | Keep: protects intentionally abandoned work from resurrection. |
| R403 | **Shown:** unpark reads clean changed head before judging old CI; pending merge repair reroot is recorded; main merge keeps eligible reviews while other head move invalidates; unrecorded-head recovery makes same distinction; `D/pr.rs:965–1033`. | parks.md recovery | E/adoption_and_notes.rs | R338/R402 | Keep: review and recovery identity. |
| R404 | **Shown:** ordinary review notes never hold merge; post failure logs best effort, but pre-PR notes replay strictly before PR-open event, retrying by job marker and normalized text; `D/notes.rs:46–132`. | D-554-1; review-rounds.md §1j | E/adoption_and_notes.rs | PR-open durability marker and review-note replay | Keep: differing failure policy follows durable recording order, not duplicate retry machinery. |
| R405 | **Shown:** form-ending kinds never use text status; reviewers/diagnose/plan/plan-verify require tool-capable runner; reviewer and plan-verify dirty work is discarded rather than WIP-saved; `D/forms.rs:623–666`. | t-1198; pipeline.md forms | D/tests.rs | R28/R66 | Keep: review/result authority and distinct work ownership. |
| R406 | **Shown:** resumed news includes edited ticket only on revision mismatch and decisions after prompt time, restores full ticket/decisions/open findings after compaction; missing description/title parts notify filer but never park; `D/forms.rs:11–72,176–210`. | pipeline.md §4; descriptions.md §3/7 | D/tests.rs | resumed prompt revision and compaction recovery | Keep: prompt freshness and nonblocking description policy. |
| R407 | **Shown:** socket identity comes from uid plus live token/claim, never supplied by-name argument; retired-role, lost-claim lane and wrong-account activation tokens stay retired even for permissive mode; `S/actor.rs:83–133`. | D-159-1; t-1999 | S/actor.rs; U/enforce.rs | R354/R367/R368 | Keep: permission guard. |
| R408 | **Shown:** network bearer accepts only unbound live job/worker/owner or activation token; reviewer requires live claim and running scoped job, helper requires running scoped job; `S/actor.rs:141–200`. | identities.md §1/2; t-1211 | S/actor.rs; U/lane_tokens.rs | R407/R353/R355 | Keep: no network uid/admin fallback. |
| R409 | **Shown:** unregistered-worker connection cap, whole-register deadline, registered line cap and silence timeout bound admission; unproven rejection discloses only refused; `S/workers.rs:43–57,99–140,149–220,415–445`. | worker.md; t-719 | S/workers/tests.rs | R286/R394 | Keep: worker admission protection, values not retuned. |
| R410 | **Shown:** registration and host-forget serialize; duplicate connection refused; pending connection participates in revoke fence before insertion, issued-token use completes rotation; `S/workers.rs:241–279`. | identities.md worker rotation; worker.md | S/workers/tests.rs | R286/R367/R411 | Keep: permission/stop race boundary. |
| R411 | **Shown:** unconfirmed deploy defers stop/end/read/remove of ordinary host work; review worker owns no placed lane work; ordinary host cap becomes zero and awaits gauges before registered answer; `S/workers.rs:281–330`. | worker.md §9a | S/deploy/tests.rs; S/workers/tests.rs | R389/R410/R412 | Keep: restored store must not forget destructive work done during unconfirmed update. |
| R412 | **Shown:** forgotten worktree cleanup and job-slot reconciliation finish before connection insertion; early replies later run under live-token gate; failed cleanup/hold refuses registration; `S/workers.rs:337–390`. | worker.md registration; t-1230 | S/workers/tests/dead_holds.rs | R105/R411/R416 | Keep: no launch beside unknown live hold. |
| R413 | **Shown:** each registered line passes live-token gate; issued row supersedes file token on heartbeat; gauges/guards/capacity update correct pool and Finished wakes dispatcher; `S/workers.rs:429–445,481–492,517–587`. | identities.md amendment 2026-12-06 | S/workers/tests.rs | R408/R410/R412 | Keep: revoked worker cannot continue supplying launch/review evidence. |
| R414 | **Shown:** review receipt only for ordered Started or positive Find/Result with nonce/head; receipt written before answer reaches waiter; unread store gives no receipt/token/count; `S/workers.rs:599–700`. | identities.md amendment 2026-12-06 | S/workers/tests.rs | R413/R69 | Keep: review guard; store validates receipt identity, not inferred from a connection alone. |
| R415 | **Shown:** registration stops running/pending ticket jobs when closed/closing/unplaced, but valid cross-host check belongs to live placed run; activation/summary/helper are left to own lifecycle engine; `S/workers.rs:765–818`. | worker.md registration; t-1220 helper distinction | S/workers/tests.rs | R366/R410/R411 | Keep: cannot use ticket zero to stop role sessions. |
| R416 | **Shown:** forgotten cleanup is sequential, acks heartbeats and retains early other replies; returned ticket may keep lane worktree and remove only scratch; error ends registration for retry; `S/workers.rs:834–936`. | hosts.rs left-on contract; worker.md | S/workers/tests/dead_holds.rs | R292/R412/R415 | Keep: admission must wait for proven cleanup. |
| R417 | **Shown:** registration reconciles launch holds with listed nonlost jobs; first reservation retries only while exact connection alive and clears awaiting only on success; `S/workers.rs:958–1035,1088–1101`. | worker.md §6a | S/workers/tests.rs; U/lost_jobs.rs | R105/R388/R412 | Keep: no timeout-based release of unproved work. |
| R418 | **Shown:** worker token file checked only before issued rows exist; status ignores unused replacements and reports actual used token's expiry; review live token additionally needs review scope; `S/workers/tokens.rs:15–45,71–100,136–148`. | identities.md amendment 2026-12-06 | S/workers/tests.rs | R367/R410/R413 | Keep: permission/alert truth, not replacement-issued-equals-restored assumption. |



| R419 | **Shown:** console unpark refuses missing/not-parked ticket or stale supplied park topic; open blockers require explicit confirmation; nonblank bounded owner note becomes an owner ruling, otherwise ordinary unpark; `S/console/writes.rs:710–719,1486–1539`. | console-api.md; D-114-2; t-470 | S/console/tests/parks.rs | R345–R349/R420 | Keep: owner authority and stale-action guard; absent topic is the existing compatibility path, not a proposed relaxation. |
| R420 | **Shown:** park-move requires known role, nonblank reason and matching supplied park topic before store move; `S/console/writes.rs:957–973`. | console-api.md; incident not found | S/console/tests/parks.rs | R419/R421 | Keep: park ownership and permission boundary; does not itself unpark the ticket. |
| R421 | **Shown:** console lifecycle writes require live owner session and one-use request-bound challenge; signed mode additionally verifies assertion; session/challenge/credential are checked again in write transaction, including after revocation; `S/console/passkey.rs:174–200,235–272,393–417,475–605`; `S/console.rs:619–628,1100–1147`. | identities.md §4; console-api.md | S/console/tests/passkey.rs; S/console/tests/writes.rs | R143/R145/R419/R420 | Keep: permission boundary; no signed-writes value change or authentication redesign. |
| R422 | **Shown:** network command route accepts POST JSON with header bearer only, rejects embedded token, limits concurrent waits, forwards authorization to server and marks helper delivery only after successful response to present reader; `S/console.rs:476–500,1010–1084`. | console-api.md network command; harness.md kept-reader contract | S/console/tests/command.rs | R352/R354/R421 | Keep: admission and completion boundary; general read/asset connection limits are not separate ticket policy. |

**Coverage boundary:** inventory completion and exclusions are recorded in the coverage map below. A shown leaf is not a claim of production incidence, complete concurrent-state exploration or passing tests. Suspected outcomes remain retained until their named proof is established.


## Coverage map and exclusions

**Shown, source census:** the module declarations and production call boundaries below were checked against the source commit. This is a directory-coverage map, not a claim that every concurrent interleaving is proved. The inventory includes both caller summaries and finer leaf decisions; their shared ranges/footprints are not additive. Tests listed as targets were not necessarily read in full, and none were executed. Unknown origin remains `not found`; an owning-document reference alone is not proof of an incident.

| Source boundary | Disposition |
|---|---|
| `C/mod.rs:8–30` conductor module census | Every production module is assigned below; test-only modules are proof targets, not additional running rules. |
| `C/drive.rs`, `C/position.rs`, `C/position/fold.rs`, `C/position/facts.rs`, `C/pipeline.rs` | Main selector, event resets, claims/waits and graph walk: R01–R21 plus detailed graph/fold/recovery rows R301–R317, R332–R351, R395–R396. The earlier summary rows remain searchable entry points. |
| `C/pipeline_load.rs`, `C/review_gate.rs`, `C/rounds.rs` | Configuration admission, merge/review proof and spend controls: R18–R21, R69, R115–R117, R161–R169. `pipeline_load/{group,limits,plan}.rs` are test modules, not extra production loaders. |
| `C/adopt.rs`, `C/supersede.rs`, `C/split.rs`, `C/hand_verdict.rs`, `C/verdict.rs`, `C/workflow_edit.rs`, `C/fix_quotes.rs`, `C/event_read.rs`, `C/path_filter.rs` | Leaf recovery, review, size, CI and workflow evidence decisions: R371–R384. `C/measure.rs` feeds merge-review scope, already inventoried with merge/fold callers; its tests define the change categories. |
| `C/event.rs`, `C/evidence.rs`, `C/step.rs` | Payloads/evidence/display vocabulary, historic reasons and wait/outcome schemas. Their lifecycle effects are counted at fold/selector/caller, not as another rule for each enum variant. Compatibility survives simplification. |
| `C/describe.rs:1–306`, `D/red_main_brief.rs:1–53` | PR/brief text construction and escaping, not independent scheduling gates. Red-main admission is inventoried at the caller. |
| `C/settings.rs:1–14,30–40` | Effective-settings adapter and per-key getters/defaults, excluded from the settings audit here. Consumers' stop/retry/permission rules remain in inventory. `settings_tests.rs` is test-only. |
| `D/steps.rs`, `plan_steps.rs`, `run_job.rs`, `forms.rs`, `pick.rs`, `model_pin.rs`, `verify_resume.rs`, `strays.rs` | Build/plan/review/fix execution, result authority, model/reviewer selection and session carry: R22–R39, R65–R66, R117–R120 and detailed execution/admission rows, including R405–R406. |
| `D/checks.rs`, `check_repeat.rs`, `group_check.rs`, `host_checks.rs`, `generated.rs`, `repair.rs`, `diagnosis_test.rs`, `overlap.rs` | Local/host checks, repairs, conflict resolution and overlap: R24–R26, R40–R48, R71–R75 and their later leaf refinements. |
| `D/ci_fix.rs`, `fix_ci.rs`, `ci_repeat.rs`, `ci_excepted.rs`, `ci_verdict.rs`, `fix_cancel.rs`, `mac_only.rs`, `quarantine.rs`, `wait_ci.rs` | CI fallback and configured repair, repeat/flake/main evidence, cancellation and routing: R49–R64 plus later CI completion/recovery rows. No budgets or exceptions are coalesced by this audit. |
| `D/dispatch.rs`, `merging.rs`, `merge_readback.rs`, `pr.rs`, `notes.rs` | Publish/merge/receipt/PR rebuilding and note durability: R67–R81 and detailed dispatch/merge rows, R397–R404. |
| `D/conditions.rs`, `ci_ended.rs`, `main_green.rs`, `questions.rs`, `close.rs`, `amend.rs`, `gave_up.rs`, `dispatch_stop.rs`, `context_full.rs`, `lost_hub.rs`, `slot_wait.rs` | Notices, commitments, splitting/close, revision/ruling and recovery: R29–R39, R82–R88, R118–R119 and detailed completion/recovery rows. |
| `D/filing.rs:1–646` | Merge/workflow park text, follow-up ticket constructors, citation and title parsing. Actual filing/deferral/sighting decisions are inventoried at steps/pr callers; this file does not independently start a session, grant a workflow permission or release a park. Inline tests cover its text/parsing. |
| `S/mod.rs`, `daemon.rs`, `pass.rs`, `live_lanes.rs`, `reload.rs`, `roles_d.rs` | Service start, dispatch passes, durable hold/slot restore, pause, stop and role-session eligibility: R89 onward and detailed service rows, R385–R388. `S/pass/settings.rs:9–27` rereads host facts through dispatcher adapters; mark eligibility is counted at launch/host guards, not again as a getter. |
| `S/gate.rs`, `gate/{gated,slots,starts}.rs`, `gate/slots/{order,test_slots}.rs`, `slot.rs`, `hold.rs`, `dead_holds.rs` | Admission/resource/merge holds, local and placed execution, stop/start fencing and cleanup: initial admission rows plus detailed slot/recovery rows R261–R279 and R385. Test modules are footprints only. |
| `S/actor.rs`, `authz.rs`, `hosts.rs`, `tokens.rs`, `server.rs`, `server/{commands,checks}.rs`, `stop_placed.rs` | Identity, work ownership, command admission and remote stop/control: R280–R300, R352–R362, R366–R370, R407–R408. Administrative credential management in `owner.rs` is a boundary, not a ticket/session scheduler. |
| `S/workers.rs`, `workers/{register,tokens}.rs`, `lines.rs` | Worker admission, trust/revoke fences, reconciliation, reply/receipt identity and transport deadlines: worker/host rows plus R394, R409–R418. Worker test modules do not execute in production. |
| `S/deploy.rs`, `deploy/{run,helpers,checks,start,rollback}.rs`, `deploy_pick.rs`, `tools.rs`, `quick_check.rs` | Updates that fence starts, deployment confirmation/drain/rollback, tool recovery and startup integrity: R109, R128–R129, R147–R156, R363–R365, R389–R393. Only the owner's existing machines are in scope. |
| `S/console.rs:476–500,619–665,1010–1147`, `console/actions.rs`, `console/writes.rs:710–719,957–1039,1486–1539`, `console/passkey.rs:174–272,393–605` | Owner stop/pause/resume and park/ruling control, their authorization and delivery boundaries: R142–R146, R419–R422. Ordinary board writes delegate to store-owned board rules; no new scheduler hidden in `console/roles.rs` or `console/sessions.rs` (read-only endpoints). General HTTP asset/read quotas and sign-in/enrolment are transport/identity boundaries, not extra pipeline policies. |
| `S/backup_push.rs:1–15`, `S/drops.rs:1–8`, other console read/presentation modules | Backup-copy scheduling, connection-refusal log coalescing and UI reports do not stop/delay/repeat/reroute/alert on a particular ticket or role session. Excluded rather than miscounted as pipeline retry rules. Notification presentation does not resolve the underlying condition. |
| `yard/src/activations.rs`, `A/{helpers,edit,start_failure,wake_model}.rs` | Outside the two requested directories, but read through because the service calls them to start/stop role/helper sessions: R111–R114, R121–R127, R130–R141, R170–R186, R318–R331. Store/dispatcher/harness internals beyond their called contract are not a second audit here. |

No source category above is a proposal to delete tests, alter settings, weaken authority or expand the product beyond its owner. **Suspected:** reachability/impact of each unresolved scenario; the inventory and findings name its settling fixture/command. A directory census establishes coverage of decision sites, not production incidence or correctness of every interaction.

## Pairs and event order

These are not assertions that every possible combination occurred in the live factory. **Shown** means the source precedence is visible; **suspected** means reachability or harm needs the stated fixture. The rule ids are the inventory's cross-reference graph.

| Pair | Ordered events and result | Evidence / what settles it |
|---|---|---|
| R02/R03 → R04 | Repeat threshold is reached → close requested → fold resets both old counter runs → selector reaches close rather than parking on those old runs. | **Shown** `C/position/fold.rs:247–292`; selector order alone does not establish a blocked close. F2's public-event fixture preserves this contract. |
| R52 ↔ R53 | Same test name fails on A → B fails within the window → ancestry unknown or foreign → fallback repair parks shared. | **Shown** no repo predicate and false-on-error reads; F1/F3's fake-port cases settle impact. |
| R43 ↔ R44 | B conflicts → chooses A → B aborts merge and releases lane → A merges/closes/parks or timeout expires → B records done and repairs without picking another A on that attempt. | **Shown** `D/overlap.rs:67–169`; `E/merge_overlap.rs` is the verification target. |
| R43 ↔ R45 | A candidate's chain already reaches B → cycle check rejects it, unless the traversal ends at its length bound first. | **Shown** bounded traversal; **suspected** reachable long-cycle case, F4. |
| R43 ↔ R49 | B deliberately waits on overlap → GitHub has no checks on the conflicting PR → CI-missing clock is suppressed → overlap ends → merge main before starting a fresh missing-check window. | **Shown** `D/overlap.rs:114–129`, `C/drive.rs:805–829`; retain `D/tests.rs:204–253` clock cases. |
| R14 ↔ R15/R16 | Fix has environment findings and a spec gap → environment park wins → rerun verify after host repair → only then ask for a spec ruling. Stuck findings beat surveyor and ordinary round brakes. | **Shown** arm order `C/position.rs:338–408`; **suspected** every mixed form, settle `Q/rounds.rs`/`Q/surveyor.rs`. |
| R18 ↔ R19 | Role acknowledges or rules → an owed round bypasses acknowledgement hold → absolute max still stops it. | **Shown** `C/position.rs:399–430`, `C/rounds.rs:69–86`; never collapse max into acknowledgement. |
| R32 ↔ R33/R34 | Failure has a context-full signal and a no-result/cut/quota signal → retry precedence chooses its scope → later recovery must not create another retry on top. | **Shown** classifier order `D/run_job.rs:977–1029`; **suspected** all combined signals, F6. |
| R35 ↔ R36 | Reviewer loses hub → verdict closes → wait for recovery without spending retry → exact old session stop attempted → at most one retry may proceed even if stop is unconfirmed. | **Shown** leaf decisions; **suspected** restart at every write boundary; `D/lost_hub.rs`, `D/run_job.rs`, reviewer recovery fixtures. |
| R29 ↔ R98/R99 | Job times out waiting for slot → matching transient timeout creates wait → host drains to cap zero → wait persists → worker registers/restores holds → turnover/free capacity permits another ask. | **Shown** `D/slot_wait.rs`; **suspected** cross-host restart interleavings, `E/slot_waits.rs`/`U/slot_wait.rs`. |
| R42 ↔ R57 | Main moves → check or CI merges it → same failure survives → repeat identity sends repair instead of another main refresh. An unnamed local failure uses its own bounded escape. | **Shown** local/CI identity predicates differ; **suspected** log-parser edge cases, `E/check_repeat.rs`/`E/ci_wait.rs`. |
| R60 ↔ R61 | Fix_ci suspects flake → round is counted before rerun request → request refused or waits → next pass retries the owed request, not a fresh model job. | **Shown** `D/fix_ci.rs:39–41,132–180`; **suspected** all interruption points, `E/fix_ci.rs`. |
| R76 ↔ R77/R78 | Merge is otherwise ready or waiting on checks → explicit ticket hold replaces that displayed merge wait → red main/release wrapper still checks immediately before sending merge. | **Shown** `C/drive.rs:834–872`, `S/hold.rs:89–180`; don't mistake display precedence for replacing admission. |
| R78 ↔ R79 | Release has not been read → ordinary merge held → earliest marked fix may pass → record cannot be written → red hold still refuses merge. | **Shown** `S/hold.rs:105–176`; `U/release_hold.rs` settles end-to-end policy. |
| R71 ↔ R72 | Merge request loses its reply → lock stays held during readback → another ticket waits → outcome or unknown-state park is recorded before release. | **Shown** readback control; **suspected** all failed-write cases; `E/merge_lock.rs`. Removing this wait can race a merge. |
| R83 ↔ R84/R85 | Check remains queued → queued and CI clocks advance; stall may also qualify → running sighting suppresses ordinary stall only under its own conditions. | **Shown** separate observations; **suspected** noise frequency; `E/ci_stall.rs` and `parks.md`, F7. |
| R90 ↔ R91/R92 | Job queues → owner stops or repo pauses while it waits → launch rereads under fence → no new process starts; an existing job may finish. | **Shown** boundary intent and reread; **suspected** all queue transitions; `S/gate/tests/jobs.rs` and `U/job_cap.rs`. |
| R95 ↔ R96 | Stop reply/result unreadable → keep reservation → later find confirms absent → mark lost/ended and free; freeing on the first unreadable result would permit duplicate work. | **Suspected** complete remote trace; `D/tests.rs:1081–1157`, `U/lost_jobs.rs`. |
| R105 ↔ R106 | Worker is registering → restoration in flight → dead-hold sweep remembers evidence but frees nothing → later heartbeat rejudges it. | **Shown** `S/dead_holds.rs:30–79`; do not remove the restoring barrier. |
| R111 ↔ R112 | Role ends → ordinary helpers stop; kept helpers survive unless explicit stop → completion commitment wakes role after its reader hold ends. | **Suspected** full ownership/kept trace; `A/helpers.rs` and activation tests must settle it. |
| R113 ↔ R114 | Activation exceeds age but completed while yardd was down → completion wins over elapsed-time timeout; stop still wins and resumes nothing. | **Shown** `yard/src/activations.rs:129–216`; **suspected** startup detection combinations, activation fixtures. |

| R373 ↔ R372 | Adoption reads clean descendant head → fetch/recheck → moves branch → atomic event append loses race → restore old head only if still at adopted head; a later human head must survive. | **Shown** `C/adopt.rs:82–138,168–251`; **suspected** all failure interleavings; extend `E/adoption_and_notes.rs` at public adopt boundary. |
| R374 ↔ R335/R343 | Review opens findings → placement moves scope → later same-kind review omits old finding → pre-placement finding is not superseded merely by that omission; same-scope omissions can supersede permanently. | **Shown** `C/supersede.rs:18–55`; inline public-fold tests distinguish placement/head/node scope. |
| R401 ↔ R338/R403 | Recovery recognizes candidate parent shape → both tree reads error → optional values compare equal → rebuild may be recorded instead of ordinary head invalidation. | **Shown** equality expression `D/pr.rs:793–803`; **suspected** caller-visible preserved evidence, F3's public recovery fixture must settle it. |
| R386 ↔ R387 | Repo import/poll waits for lock → owner pauses while waiting → fresh config/pause is read on entry and before each polled issue; a stale pre-wait snapshot must not admit new work. | **Shown** `S/mod.rs:504–542`; `S/tests.rs` is the future proof target, not an executed test. |
| R410 ↔ R411/R412/R417 | Worker reconnects during unconfirmed deployment → destructive cleanup deferred → ordinary cap zero → restoration/reconciliation before insertion → awaiting reservation cleared only on successful exact-connection reservation. | **Shown** `S/workers.rs:241–390,958–1035,1088–1101`; **suspected** every disconnect boundary; worker/deploy fixtures settle it. |
| R413 ↔ R414 | Token revoked or rotated while reply arrives → live-token fence decides first → only accepted matching nonce/head response may record review receipt → receipt precedes waiter delivery. | **Shown** `S/workers.rs:429–445,599–700`; `S/workers/tests.rs` is the receipt/revoke proof target. Never merge this fence into transport liveness. |
| R390 ↔ R393 | Deploy changes schema → rollback requested → automatic rollback refuses → named backup remains a manual recovery option, not an automatic data restore. | **Shown** `S/deploy/rollback.rs:52–94`; preserve post-migration records; migration/rollback fixture must retain refusal. |
| R419/R420 ↔ R421 | Owner sees park → park moves or session revoked → action arrives → supplied topic or transactional session check refuses stale action; blocker confirmation consumes its challenge and needs a fresh request. | **Shown** `S/console/writes.rs:710–719,1486–1539`, `S/console/passkey.rs:235–272`; park/passkey fixtures must cover races and confirmation. |

## Verdict and removal boundary

**Shown:** no unconditional deletion of a safety rule is justified by the paths read. The safe immediate simplifications are fewer constructions, observations and duplicated explanations, not fewer merge/review/permission/spend checks. The inventory keeps both fallback CI repair and graph-node CI repair because they intentionally count different things. It also keeps overlap timeout, loop brakes, slot restoration, late-verdict fencing and host-check recovery: each closes a different hole.

**Suspected:** the non-guard observation rows marked “merge into” can save maintenance work without changing outcomes. Their named target is the single owner for the observation, not a new persisted state machine. Before executing those steps, read their named fixtures and prove the ordered cases. If equivalence fails, retain both rules and cancel that step. “Remove” is deliberately absent as a rule verdict: neither old-looking comments nor no incident found prove a rule redundant. The plan still removes duplicate implementation, with bounded savings below.

## Plan: eight PR-sized steps

The estimates are **suspected** engineering estimates of net production lines removed, not measured patches. All steps keep tests, settings, existing event names, old payload readers and authority boundaries. Each PR changes its behaviour's owning document in the same PR if behaviour changes. Each leaves main working and can land independently except where noted. Stop a step rather than expand its scope when its equivalence proof fails.

### 1. One gated-runner construction — most low-risk removal first

- Files: `yard/src/service/pass.rs`, `yard/src/service/gate/gated.rs`; owner `yard/docs/contracts.md` only if the constructor contract needs explaining.
- Lines that go: duplicated field assembly at `pass.rs:143–163,245–265`, about 20–35 net lines. This is the largest straightforward boilerplate removal identified, not a measured maximum over unbuilt alternatives.
- Save: one place to wire pause, spend, stop, cap refresh and low-disk clearing; retain explicit local/review pool and host-check arguments (F10).
- Could break: a host check charged to the lane host, reviews charged to the wrong pool, or live admission guards accidentally frozen at pass start. No guard is removed.
- Must still pass: `cargo test service::gate`; `cargo test --test suite end_to_end::host_checks::`; `cargo test --test suite service::job_cap::`. Choose the narrow modules affected by the actual constructor diff.
- Undo: revert the constructor PR; no data or event migration.

### 2. Scope shared-failure evidence to the ticket's repo

- Files: `yard/src/conductor/drive/ci_fix.rs`, `yard/tests/end_to_end/ci_fix.rs`; owner `yard/docs/design/repos.md` for the fallback-repair rule.
- Lines that go: none promised; likely adds a small predicate and fixture. Do not fold this bug fix into a counter refactor.
- Save: removes an accidental cross-repo stop, not the shared-failure brake (F1).
- Could break: a genuine same-repo shared failure no longer recognized. Check the repo before ancestry, not by guessing from commit hashes or test names.
- Must still pass: `cargo test --test suite end_to_end::ci_fix::`, with the new cross-repo case and the existing same-repo six-hour case.
- Undo: revert this PR; parked tickets are not bulk-unparked by it.

### 3. Distinguish unread comparisons from proven ancestry or tree equality

- Files: `yard/src/conductor/drive/ci_fix.rs`, `pr.rs`, existing `ci_fix` and `adoption_and_notes` fake-port fixtures; owner `yard/docs/design/repos.md` for fallback repair and `pipeline.md` for recovery evidence.
- Lines that go: false-on-error coercions at `ci_fix.rs:241–265` and optional-tree equality at `pr.rs:803`, replaced by explicit unknown outcomes; no net saving promised.
- Save: false shared-failure parks and unproved rebuild equivalence (F3). Keep both guards and all spend/review gates.
- Could break: persistent unreadable git history spinning forever, or valid rebuild recovery stopping unnecessarily. Retry uses the existing pass/error policy, not an unbounded inner loop. Keep the 500-commit bound as unknown, not unrelated. Do not infer equal trees from two read failures.
- Must still pass: `cargo test --test suite end_to_end::ci_fix::`; `cargo test --test suite end_to_end::adoption_and_notes::`. Extend fixtures with unknown-then-related/unrelated ancestry and paired tree-read failures through public recovery. If the latter harm is refuted by a caller invariant, record that proof instead of changing its guard.
- Undo: revert this PR; no persistent schema or new event needed.

### 4. Preserve the close/fold counter-reset contract

- Files: existing position tests; `yard/src/conductor/position.rs` and `position/fold.rs` are read-only context. Owner `yard/docs/design/parks.md` only if explanation is missing.
- Lines that go: none. Cancel this step if an existing public-event fixture already proves both counter resets.
- Save: prevents a later simplification from treating selector order as proof that a close is blocked. The fold already resets both old runs; no precedence change is justified by F2.
- Could break: a test built from fabricated private facts could incorrectly require a production change. Exercise public events and keep no-close controls.
- Must still pass: `cargo test conductor::position`; public-event cases at both thresholds followed by close, and existing no-close parks.
- Undo: revert the test/explanation PR; no record rewriting.

### 5. One failure observation, separate retry policies

- Files: `yard/src/conductor/drive/run_job.rs`, `dispatch_stop.rs`, `context_full.rs`, `lost_hub.rs`; owner `yard/docs/design/parks.md` and `models.md` if their named scopes need clarification.
- Lines that go: repeated final-text/stderr/usage loading and classification scaffolding, about 15–30 net lines, **suspected** until the helper is built. Keep quota, context, shared unfinished-job and session-refused budgets separate.
- Save: fewer ways to interpret one job differently (F6/F9). Start with a value passed locally; no new store state, no generic retry loop.
- Could break: a model's quoted error mistaken for a harness signal, valid handoff discarded after kill, retry consumed before hub recovery, or duplicate usage. Retain source-of-signal distinctions, verdict closure and token maxima.
- Must still pass: `cargo test conductor::drive`; `cargo test --test suite end_to_end::models_and_titles::`; targeted existing restart/reviewer fixtures found by the builder. Add only a small overlapping-signal table where existing fixtures do not prove precedence.
- Undo: revert helper and callers together; old event names and counters never change.

### 6. Share CI failure evidence without merging the repair budgets

- Files: `yard/src/conductor/drive/ci_fix.rs`, `ci_repeat.rs`, `fix_ci.rs`, existing CI fixtures; owner `yard/docs/design/ci-throughput.md` and `repos.md` for their respective policies.
- Lines that go: duplicated log-to-failure evidence assembly only, about 10–25 net lines, **suspected**. Fallback `ci_fix_sent`, configured fix_ci rounds and flake owed state remain separate.
- Save: one observation of failed checks/logs feeds both policies (F5), with no change to which policy a pipeline selects. Can follow step 3 to reuse its explicit unknown evidence.
- Could break: matching a log by name across attempts, an unread log interpreted as empty, fix-first bypass lost, or a blocked configured fix not counted.
- Must still pass: `cargo test --test suite end_to_end::ci_fix::`; `cargo test --test suite end_to_end::fix_ci::`; `cargo test --test suite end_to_end::fix_first::`; `cargo test conductor::verdict` if the evidence type touches verdict input.
- Undo: revert the shared evidence helper and its call sites, not the earlier repo/unknown fixes.

### 7. One pending-CI observation, keep each notice's meaning

- Files: `yard/src/conductor/drive/conditions.rs`, `drive.rs` clock helpers only as required, existing CI/stall fixtures; owner `yard/docs/design/parks.md` and `pipeline.md` for the watch's separate rule.
- Lines that go: duplicate pending-check/queued/head extraction, about 5–15 net lines, **suspected**. No notice, recipient or timeout is deleted, and the dispatcher watch is not moved into the conductor.
- Save: one definition of the observed head/required checks, not one generic clock (F7). Preserve “not read” as different from “cleared.”
- Could break: a new head inheriting old queue age, a failed read closing a condition, or one holder clearing a repo-wide notice too early.
- Must still pass: `cargo test --test suite end_to_end::ci_stall::`; `cargo test --test suite end_to_end::ci_wait::`; `cargo test conductor::drive` for clock tests. No live-store query is needed to prove semantics.
- Undo: revert this PR; existing condition names remain readable throughout.

### 8. Close the overlap-chain uncertainty without weakening overlap

- Files: `yard/src/conductor/drive/overlap.rs`, `yard/tests/end_to_end/merge_overlap.rs`; owner `yard/docs/design/conductor-holes.md` section 4.
- Lines that go: the arbitrary traversal-success interpretation at `overlap.rs:242–252` only if F4's public-path reproduction succeeds; likely no net line saving. Otherwise keep the code and record the acyclicity proof.
- Save: remove a proof obligation tied to a fleet-size assumption. Keep ranking, pushed-path evidence, generated exclusions, timeout and the mandatory repair after a completed wait.
- Could break: an acyclic long chain being held unnecessarily, or repeatedly choosing a new predecessor so the escape never fires. An unknown chain is not permission to start another repair indefinitely.
- Must still pass: `cargo test --test suite end_to_end::merge_overlap::`; `cargo test --test suite end_to_end::merge_generated::`; retain the existing no-checks clock test `cargo test conductor::drive::tests::the_ci_missing_window_runs_from_the_end_of_an_overlap_wait`.
- Undo: revert traversal and its regression together; never rewrite an open overlap record.

**Suspected total saving:** roughly 50–110 net production lines from the four equivalence-preserving helper steps; the correctness steps may add lines. That is a small result relative to the footprint, and preferable to claiming thousands of shared lines removable. No test-line saving is proposed. The yard role should file only the actionable steps it accepts after reading this snapshot; this audit creates no tickets.

## Unknowns requiring unavailable evidence

These questions do not stop the audit and do not authorize store access from a lane.

- **Suspected, live store:** how many shared-failure parks join different repos, how many ancestry reads failed, and which parks were later ruled wrong? A repo-labelled, six-hour failure/park report would settle F1/F3's frequency. No private payloads belong in the public document.
- **Suspected, live settings:** which repos actually select fallback repair versus a graph `fix_ci` node, and which have overlap waits or required queued checks? The source supports both; this audit does not assume which is active.
- **Shown, local source:** appending `CloseRequested` resets both old no-progress counter runs (`position/fold.rs:247–292`). No live-store question is needed to establish that reset; unusual later sequences remain separate fixture work, not a claimed incident.
- **Suspected, live store/logs:** are long overlap chains possible in practice, and what is the extra spend of `may_still_run` reviews? Absence in a short observation is not a proof to remove either guard.
- **Suspected, GitHub:** are the same-named logs/attempts in F5 from the exact runs the source expects, and how often are logs unavailable? No run was fetched, no artifact downloaded and no GitHub sign-in attempted. A future incident investigation should name its run and log explicitly.
- **Suspected, local fake-port proof:** whether paired tree-read errors can reach caller-visible review/check preservation through `D/pr.rs:783–834` (R401). The equality expression is shown; no public-path reproduction was run. Use `cargo test --test suite end_to_end::adoption_and_notes::` after adding the paired-read case in a future implementation ticket.
- **Suspected, executions forbidden here:** the proposed regressions and all “must still pass” commands above. The commands are the evidence to obtain during the corresponding implementation ticket, not missing work to conceal with a pass claim.

## Documents to reconcile later, not corrected here

- **Shown:** `yard/docs/spec.md:105–128` is explicitly superseded for conductor behaviour yet still describes a two-try conflict policy and an always-fresh review rule. `D/overlap.rs`, `D/repair.rs`, and `D/verify_resume.rs` implement more specific policies. List this as superseded prose, not a new contradiction to resolve by changing code.
- **Shown:** `yard/docs/design/conductor-holes.md` section 2 retains the old last-message-block proposal beneath its explicit superseded notice; `D/run_job.rs:766–962` takes forms from the recorded handoff. Do not resurrect `no_block` to unify retries.
- **Shown:** `C/step.rs:5` says park reasons and waits are additions only, and event compatibility also remains an obligation. Removing a rule does not imply deleting its historic reason or payload reader.
- **Suspected:** comments claiming no possible cycle depend on the full ranking/history proof, not simply on the bounded traversal. F4 is the work needed before revising that claim.
- **Shown:** `D/pr.rs:94–127` documents a one-retry allowance for transient 5xx/timeout/rate limit, but its special retry branch matches only `PortError::RateLimited`; claim loss is handled separately and other errors park. R397 records the implementation; reconcile the comment with the intended policy in a later ticket, not by silently expanding retries here.
- **Shown:** owner-approval and per-repo review-off policy are labelled not built in `yard/docs/design/pipeline.md:60–62`. They are not counted as running rules, and this audit proposes neither implementing them nor removing existing review checks.

## Footprint ledger

Counts below were measured from the named source commit's files, not from a patch or a test run. The product/test split is before the first top-level test-module declaration (including a named module such as `posting_tests`); an out-of-line declaration counts its `cfg`, optional path attribute and module line as test scaffolding, and its file is counted separately. Source regions still include small test-only hooks inside production functions. This is a reproducible physical envelope, not a semantic count or a removable-line estimate. A zero test count on a source module does not mean its behaviour is untested: the inventory names external fixtures. Counts for shared files must never be added once per row.

| Module / test file | Product lines | Test lines |
|---|---:|---:|
| `A/edit.rs` | 379 | 0 |
| `A/start_failure.rs` | 54 | 0 |
| `A/wake_model.rs` | 393 | 0 |
| `A/helpers.rs` | 861 | 0 |
| `A/tests/callers.rs` | 0 | 258 |
| `A/tests/helpers.rs` | 0 | 492 |
| `A/tests/kept.rs` | 0 | 688 |
| `A/tests/edit.rs` | 0 | 259 |
| `A/tests/owner_threads.rs` | 0 | 772 |
| `A/tests/pass.rs` | 0 | 323 |
| `A/tests/resume.rs` | 0 | 574 |
| `A/tests/standup.rs` | 0 | 1535 |
| `A/tests/sweeps.rs` | 0 | 461 |
| `A/tests/unstarted.rs` | 0 | 448 |
| `A/tests/wake_models.rs` | 0 | 611 |
| `C/drive.rs` | 1385 | 2 |
| `C/pipeline_load.rs` | 1315 | 636 |
| `C/position.rs` | 724 | 2 |
| `C/position/fold.rs` | 1738 | 0 |
| `C/review_gate.rs` | 226 | 53 |
| `C/rounds.rs` | 120 | 46 |
| `C/step.rs` | 393 | 0 |
| `D/check_repeat.rs` | 255 | 208 |
| `D/checks.rs` | 1119 | 0 |
| `D/ci_ended.rs` | 262 | 0 |
| `D/ci_excepted.rs` | 174 | 19 |
| `D/ci_fix.rs` | 309 | 0 |
| `D/ci_repeat.rs` | 309 | 197 |
| `D/ci_verdict.rs` | 670 | 23 |
| `D/conditions.rs` | 965 | 0 |
| `D/context_full.rs` | 133 | 81 |
| `D/dispatch.rs` | 937 | 0 |
| `D/dispatch_stop.rs` | 191 | 0 |
| `D/fix_cancel.rs` | 248 | 66 |
| `D/fix_ci.rs` | 584 | 72 |
| `D/gave_up.rs` | 269 | 0 |
| `D/generated.rs` | 157 | 24 |
| `D/group_check.rs` | 234 | 0 |
| `D/host_checks.rs` | 555 | 26 |
| `D/lost_hub.rs` | 172 | 0 |
| `D/mac_only.rs` | 149 | 18 |
| `D/main_green.rs` | 95 | 0 |
| `D/merge_readback.rs` | 269 | 0 |
| `D/merging.rs` | 612 | 0 |
| `D/model_pin.rs` | 199 | 0 |
| `D/overlap.rs` | 253 | 0 |
| `D/pick.rs` | 780 | 0 |
| `D/plan_steps.rs` | 89 | 0 |
| `D/quarantine.rs` | 105 | 0 |
| `D/questions.rs` | 78 | 0 |
| `D/repair.rs` | 852 | 0 |
| `D/run_job.rs` | 1411 | 0 |
| `D/slot_wait.rs` | 105 | 0 |
| `D/steps.rs` | 2006 | 0 |
| `D/strays.rs` | 85 | 19 |
| `D/tests.rs` | 0 | 1716 |
| `D/verify_resume.rs` | 248 | 125 |
| `D/wait_ci.rs` | 68 | 0 |
| `E/check_failures.rs` | 0 | 1437 |
| `E/check_repeat.rs` | 0 | 573 |
| `E/ci_ended.rs` | 0 | 498 |
| `E/ci_fix.rs` | 0 | 725 |
| `E/ci_mac.rs` | 0 | 289 |
| `E/ci_merge_save.rs` | 0 | 139 |
| `E/ci_stall.rs` | 0 | 283 |
| `E/ci_verdict.rs` | 0 | 1201 |
| `E/ci_wait.rs` | 0 | 1516 |
| `E/fix_cancel.rs` | 0 | 500 |
| `E/fix_ci.rs` | 0 | 1656 |
| `E/fix_first.rs` | 0 | 426 |
| `E/flake_policy.rs` | 0 | 218 |
| `E/group_checks.rs` | 0 | 610 |
| `E/host_checks.rs` | 0 | 1754 |
| `E/merge_conflicts.rs` | 0 | 1543 |
| `E/merge_follow_ups.rs` | 0 | 589 |
| `E/merge_generated.rs` | 0 | 530 |
| `E/merge_lock.rs` | 0 | 1467 |
| `E/merge_overlap.rs` | 0 | 565 |
| `E/merge_repairs.rs` | 0 | 1523 |
| `E/models_and_titles.rs` | 0 | 1653 |
| `E/nodes_and_second_review.rs` | 0 | 1573 |
| `E/placed_reviews.rs` | 0 | 434 |
| `E/ruled_parks.rs` | 0 | 1169 |
| `E/second_review_carry.rs` | 0 | 338 |
| `E/slot_waits.rs` | 0 | 1206 |
| `E/split.rs` | 0 | 463 |
| `E/split_receipts.rs` | 0 | 98 |
| `Q/ci_merge.rs` | 0 | 1064 |
| `Q/diagnose.rs` | 0 | 624 |
| `Q/gap_ruling.rs` | 0 | 64 |
| `Q/pipeline.rs` | 0 | 1250 |
| `Q/plan_placed.rs` | 0 | 68 |
| `Q/round_limit.rs` | 0 | 129 |
| `Q/rounds.rs` | 0 | 1492 |
| `Q/surveyor.rs` | 0 | 507 |
| `S/console/actions.rs` | 433 | 0 |
| `S/console/tests/pause.rs` | 0 | 151 |
| `S/daemon.rs` | 800 | 61 |
| `S/dead_holds.rs` | 134 | 433 |
| `S/deploy.rs` | 321 | 2 |
| `S/deploy/checks.rs` | 200 | 0 |
| `S/deploy/rollback.rs` | 152 | 19 |
| `S/deploy/run.rs` | 710 | 38 |
| `S/deploy/start.rs` | 295 | 0 |
| `S/deploy/tests.rs` | 0 | 369 |
| `S/deploy_pick/tests.rs` | 0 | 220 |
| `S/gate/cpu_tests.rs` | 0 | 246 |
| `S/gate/gated.rs` | 800 | 0 |
| `S/gate/slots.rs` | 1457 | 0 |
| `S/gate/slots/order.rs` | 317 | 0 |
| `S/gate/slots/test_slots.rs` | 243 | 0 |
| `S/gate/tests/jobs.rs` | 0 | 1778 |
| `S/gate/tests/order.rs` | 0 | 578 |
| `S/gate/tests/test_slots.rs` | 0 | 401 |
| `S/hold.rs` | 532 | 213 |
| `S/pass.rs` | 1133 | 0 |
| `S/quick_check.rs` | 172 | 2 |
| `S/quick_check/tests.rs` | 0 | 223 |
| `S/reload.rs` | 228 | 1362 |
| `S/roles_d.rs` | 435 | 985 |
| `S/slot.rs` | 714 | 2532 |
| `S/tools.rs` | 714 | 885 |
| `S/workers/register.rs` | 398 | 0 |
| `S/workers/tests/dead_holds.rs` | 0 | 447 |
| `U/job_cap.rs` | 0 | 1557 |
| `U/lost_jobs.rs` | 0 | 363 |
| `U/main_hold.rs` | 0 | 757 |
| `U/release_hold.rs` | 0 | 513 |
| `U/role_rows.rs` | 0 | 641 |
| `U/slot_wait.rs` | 0 | 490 |
| `S/deploy/helpers.rs` | 408 | 2 |
| `S/stop_placed.rs` | 81 | 0 |
| `S/tokens.rs` | 282 | 0 |
| `S/gate.rs` | 516 | 5 |
| `A/tests/ends.rs` | 0 | 688 |
| `A/tests/compaction.rs` | 0 | 817 |
| `A/tests/starts.rs` | 0 | 419 |
| `D/amend.rs` | 426 | 0 |
| `D/diagnosis_test.rs` | 89 | 0 |
| `D/filing.rs` | 646 | 157 |
| `D/close.rs` | 582 | 0 |
| `S/server.rs` | 1236 | 28 |
| `U/closed_peer.rs` | 0 | 85 |
| `U/tokens.rs` | 0 | 370 |
| `C/measure.rs` | 86 | 121 |
| `C/pipeline.rs` | 1532 | 286 |
| `S/authz.rs` | 1331 | 2 |
| `S/authz/tests.rs` | 0 | 1828 |
| `S/hosts.rs` | 500 | 0 |
| `S/live_lanes.rs` | 1048 | 0 |
| `U/enforce.rs` | 0 | 770 |
| `U/hosts.rs` | 0 | 1033 |
| `U/placed_host.rs` | 0 | 630 |
| `U/lane_tokens.rs` | 0 | 562 |
| `V/checks.rs` | 538 | 0 |
| `V/commands.rs` | 1555 | 0 |
| `V/deploy_start_tests.rs` | 0 | 629 |
| `V/kept_tests.rs` | 0 | 65 |
| `yard/src/activations.rs` | 1857 | 2 |
| `C/adopt.rs` | 251 | 0 |
| `C/event_read.rs` | 101 | 40 |
| `C/fix_quotes.rs` | 155 | 173 |
| `C/hand_verdict.rs` | 114 | 0 |
| `C/path_filter.rs` | 242 | 80 |
| `C/position/facts.rs` | 782 | 0 |
| `C/split.rs` | 114 | 158 |
| `C/supersede.rs` | 56 | 90 |
| `C/verdict.rs` | 677 | 3 |
| `C/verdict/tests.rs` | 0 | 798 |
| `S/console.rs` | 2097 | 2 |
| `S/console/writes.rs` | 1539 | 0 |
| `S/console/passkey.rs` | 908 | 0 |
| `S/console/tests/parks.rs` | 0 | 472 |
| `S/console/tests/passkey.rs` | 0 | 1718 |
| `S/console/tests/writes.rs` | 0 | 2460 |
| `S/console/tests/command.rs` | 0 | 1518 |
| `S/workers/tests.rs` | 0 | 2194 |
| `C/workflow_edit.rs` | 140 | 176 |
| `D/forms.rs` | 711 | 0 |
| `D/notes.rs` | 132 | 0 |
| `D/pr.rs` | 1033 | 0 |
| `E/adoption_and_notes.rs` | 0 | 1746 |
| `S/actor.rs` | 352 | 314 |
| `S/deploy_pick.rs` | 207 | 3 |
| `S/gate/starts.rs` | 143 | 0 |
| `S/lines.rs` | 66 | 43 |
| `S/mod.rs` | 1145 | 2 |
| `S/tests.rs` | 0 | 622 |
| `S/workers.rs` | 1102 | 2 |
| `S/workers/tests.rs` | 0 | 2194 |
| `S/workers/tokens.rs` | 148 | 0 |
