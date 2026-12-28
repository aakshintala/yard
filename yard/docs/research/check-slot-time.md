# What fills Yard's build slots

## Measurements on the Linux build box (t-2636)

On 2026-12-27, commit `386631a5fa7d0860f9de86fd4f845be05583d891`, Linux x86_64, rustc and cargo 1.99.1, one `yard slot run` held a slot for the following sequence. The slot provided `CARGO_TARGET_DIR`; times are `/usr/bin/time` elapsed seconds, excluding slot wait and the explicit cleans. First run both commands once to warm third-party dependencies, then from `yard/` run `cargo clean --offline -p yard -p harness` before each clean/warm pair:

| Command | Workspace clean | Warm | Difference |
|---|---:|---:|---:|
| `cargo clippy --all-targets -- -D warnings` | 108.16 | 0.35 | 107.81 s |
| `cargo test --all-targets --no-run` | 165.68 | 0.37 | 165.31 s |

These are single observations, not production averages. Each pair starts separately clean: their differences must not be added as the cost of a check, which runs lint then test without an intervening clean. No tests were executed. The first slot request timed out after 540 seconds of waiting; the retry ran successfully. The final workspace clean removed the experimental artifacts so a slot record cannot vouch for artifacts compiled at the experimental path.

For a job/check approximation in that same slot, a warm job `cargo build` took 0.27 s. We then simulated the path guard with `cargo clean --offline -p yard -p harness` and ran the check's compile commands, in order, from a `git archive HEAD` copy at a different path, using the same target: clippy took 131.18 s and test `--no-run` 188.86 s. Clippy checked `harness` and compiled `yard`; test compiled both `harness` and `yard`, with no third-party compile lines. The tree was the same commit, but the guard requires a clean because the path differs and may be embedded in binaries. This is a controlled approximation, not an actual conductor check: it excludes its other steps and any different check environment. The warm job followed a full warm test build, so it does not represent every job.

**Recommendation:** use one stable source path for job and check builds of the same verified tree and build identity, with isolation and freshness validation, never linking artifacts from another branch (see `yard/docs/design/repos.md`, “A shared build directory knows its last tree”). A warm lint plus test pair here took 0.72 s versus 320.04 s for the simulated cleaned path transition: **319.32 s is an observed upper-bound opportunity for this particular pair**, not a measured saving from an implemented fix. Applying that one Linux pair to all hosts and the upper bound below gives a ceiling of **29 × 319.32 / 74 = about 125 s per check on average**, not a measured saving of a built fix. The independent clean/warm pairs have different starting states. Storage, checkout cleanup, embedded paths, failed builds, concurrent users and configuration differences must be validated before implementation.

Preferring a ticket's last slot already exists: `preferred_free` (`yard/src/service/gate/slots/test_slots.rs:109`, called at `slots.rs:1180`; `yard/docs/design/ci-throughput.md:279`) gives it that slot when free. It is not a fix to build and cannot stop a clean when job and check paths differ.

Yard's ruling D-2636-1 examined 74 retained check logs from three hosts, for checks started from 2026-12-26 3:01 pm to 2026-12-27 2:02 pm Pacific, matched with check start events identifying slots and job session logs. Of these, 71 cleaned:

- 38 involved different code: the ticket's own jobs had no recorded slot build on that host since the slot's last check.
- 4 had a ticket job build since then followed by edited files: probably different code.
- 29 possibly involved the same code at another path: the ticket's own job built since then with no later edit-tool call.

Thus same-code, different-path cleans were **at most 29 of 74 checks (39%)**, not a measured count. The job build's slot number is absent from these records, another ticket may have built in between, shell edits or a failed earlier build are not seen, and a few job session logs were missing.

The remainder of this report is the earlier investigation; its estimates and proposed measurements are historical where superseded above.

## Earlier investigation: three candidates

Priority is provisional: command-level slot minutes are missing. Savings overlap; do not add them. The table does **not establish anything bigger than the owner's when-to-take-a-slot list** (P-15985, P-15990), which yard's role is writing into the briefs. Same-tree reuse is the clearest separate opportunity, so it comes first; this report neither changes the briefs nor introduces replacement commands.

1. **Reuse validated same-tree builds across the job/check boundary.** Estimated optimistic scenario **101 seconds/check**: `(16/26 cleaned) × 164 seconds`, the median positive cargo total in 12 cleaned passing checks. This assumes all that cargo time is redundant and avoidable; measured causal savings: none. `yard/src/ports/job_runner/build_tree.rs:132` compares the tree and canonical path; `yard/src/cli/slot_run.rs:469` builds a slot copy while `yard/src/ports/job_runner/supervise.rs:502` guards the check's different path. Preserve separate verified outputs or unify the source path with correct cleanup and freshness checks; never simply remove the guard. Risk: stale binaries or embedded paths. Test alternating trees, identical trees at different paths, failures and killed builds; benchmark both paths before filing an implementation.
2. **Apply the brief's narrow-test rule instead of model-initiated whole-workspace runs.** Estimated direct saving **0 seconds/check** with the final check unchanged; indirect waiting saving unknown. The observed **788-second median waiting budget** is not a predicted saving (26 passing checks; zero intervention runs). There were 56 combined whole-workspace lint/test calls and 35 lint-only calls among 442, with 49 slot timeouts. `yard/deploy/briefs/yard/build.md:5` already requires narrow tests; `yard/scripts/local-check.sh:151–173` supplies the final full lint/test build. Audit adherence to the forthcoming list, not final coverage. Risk: narrow tests miss affected code. Compare selected tests against the changed modules and preserve the final gate; measure held minutes before/after adoption.
3. **Keep proven noncompiling work out of slots, following that same list.** Estimated direct saving **0 seconds/check** for an unchanged final gate; queue saving unmeasured, sharing that **788-second observed budget**, not adding another one (26 checks, 442 calls; zero intervention runs). The 25 repo/console calls and 50 unseen scripts are candidates for inspection, not 75 proven mistakes. `yard/deploy/briefs/yard/build.md:5` already excludes formatters and noncompiling script tests; `yard/src/cli/slot_run.rs:137` otherwise holds the whole command. Risk: a supposedly cheap script starts a compiler outside resource guards. Read every subprocess path; unknown or potentially compiling commands still require a slot. Compare classified held time before/after the list, without modifying the briefs here.

## Evidence and limits

Read commit `81f4acafa68585d30f1cd3c5653f13ca5f6e3241`. Inputs are the ticket's 28 checks and 442 model calls, plus code, not fresh runtime observations. No builds completed or tests ran: an earlier slot request was cancelled while waiting, before the revised no-slot instruction. No further slot was requested.

For the 26 successes: wait totals 18,883 seconds, work 7,130; waiting is 72.6% of combined time. Median wait/work are 788/193 seconds. These are different aggregates, not a typical check's additive decomposition. Sixteen were cleaned; four of those have zero reported cargo time. The other twelve have cargo totals 77–1,121 seconds, median 164. Zero means missing `Finished` lines, not zero compilation. Cleaned work median is 158 seconds versus 306.5 uncleaned: comparing these mixed hosts/commands cannot estimate a cleanup penalty.

Models held slots for **26,396 minutes across 10,636 calls** over seven days, excluding checks. Means were approximately 156, 160 and 90 seconds/call on the two Linux hosts and Mac. Those means cannot be assigned to command kinds or compared causally with the shorter 442-call window. Its 171 timeouts consumed approximately 1,550 lane-minutes but **zero compiling slot-minutes**. Retrying sooner is not capacity creation. Adding slots is not the first proposal: the primary host is power-limited at 35 W and back at six slots.

## Cleanup and repeated compilation

`build_tree.rs:115–151,184–249` builds a Git tree from a copied index, including untracked nonignored files, and compares `.yard-tree`'s tree plus resolved build path. Missing/old-format records, changed content or changed paths trigger cleaning. The record becomes pending before execution and is restored only after success; failure leaves the next build untrusted. Empty targets need no clean. Workspace members are cleaned across nested targets, retaining third-party dependencies; failed cleaning removes unit records, or ultimately the target directory. “Three crates” is a workspace count, not three full dependency rebuilds.

At the time of the earlier report, clippy and test-build penalties were unmeasured. The separately cleaned pairs above now give single-host measurements, but the earlier table still cannot allocate its cargo totals between the commands or separate necessary from redundant compilation.

Stable `slot_copy` paths already exist (`repos.md:201–223`). They avoid moving every job's source path, but not changed trees or switching between the job copy and check checkout. Safe avoidance means reusing only outputs validated for the same source and build identity, or isolated per-identity outputs with storage/eviction costs. It does not mean one lane trusting another lane's arbitrary artifacts. Per-ticket target partitions prevent cross-lane workspace reuse but cost disk; stable paths alone cannot avoid cleaning changed trees.

`local-check.sh:151–173` runs clippy on all targets, then `cargo test --all-targets --no-run`, then lists tests and runs selected tests. Clippy's checking metadata is not a linked test executable: shared parsing/type checking is repeated during code generation, but the whole dependency graph is not necessarily rebuilt twice. Subsequent identical `cargo test` invocations normally reuse executables; seeing another cargo command is not proof of recompilation. The app uses its own toolchain/workspace and `${CARGO_TARGET_DIR}/app` (`:95–99,175–189`), with separate clippy, tests and iOS checking on Mac. They are distinct required products, not interchangeable outputs. A preceding model build may be narrower, use different flags, or lose reuse at the path/tree guard even in the same slot.

Low core use has several code explanations: `live.rs:1150–1165` sets check jobs/threads to `build_threads`, else `max(cores/builds,1)`, unless environment entries override them. Thus increasing slots can shrink each check's parallel allowance. `slot_run.rs:439–469` instead fills configured environment, without computing that share; model tests also inherit the test-thread limit (`live/runner.rs:410–423`). Cargo's crate graph, a final rustc/link phase, sequential local-check parts, and tests doing waits can all leave only one or two cores busy. Neither the effective settings nor the processes behind the seven-slot snapshot were supplied; power throttling is additional, not proof of any one code cause.

## What the command mix supports

The categories are text matches, not measured slot-time shares. For a call holding a slot for T seconds, avoiding unnecessary work saves at most T; T is unknown by kind.

| Kind (calls/no slot) | Implication for the slot-taking list |
|---|---|
| Tests (202/59) | Usually need compilation; retain slots and narrow filters, not blanket rejection |
| Mutation/copied tree (66/25) | Different source variants need separate validation; inspect scope, not automatic reuse |
| Whole lint/tests (56/32) | Strongest count evidence for auditing unnecessary broad model runs |
| Unseen scripts (50/27) | Contents unknown; cannot safely classify as noncompiling |
| Whole lint (35/17) | Audit duplication with final-check lint; keep final gate intact |
| Repo/console scripts (25/9) | Inspect subprocesses: some scans compile lint, others need no slot |
| Compile only (8/2) | Legitimate slot work; same-identity reuse may help |

The data cannot quantify how much the list removes. In particular, `ci-throughput.md:256` says yard cannot split a command it does not understand: guidance does not make arbitrary shell commands safely splittable. This report proposes no automatic split or alternative command interface. Do not cache test results merely because compilation is unchanged.

## Attribution and remaining measurements

The `builds` table currently distinguishes only `check`/`job` (`store/builds.rs:125–143`). Add a separate `command_kind` column without replacing that distinction. In the existing `yard slot run` path, conservatively classify direct argv into test, lint, compile, known script or unknown (`slot_run.rs:137,257`); shell wrappers and unseen scripts remain unknown unless inspected. Carry the bounded label on the existing take request through `service/slot.rs:105` to `Store::note_build`'s insert. No new entry point or raw secret-bearing command storage is needed. Store the label with each hold so restart/free retains it. Group `job_slot_ms`'s existing taken-to-free calculation (`store/builds.rs:422`) by label. The claim timestamp (`:171–185`) separates preclaim reservation, not preparation; add a command-start marker if preparation needs separate timing. Classification is attribution, never permission to bypass a slot. Timed-out waits need separate counts because no build row may exist; audit classification against a sampled log window.

In `.github/workflows/yard.yml`, likely expensive non-test work is clippy (`:243`), nextest's compilation (`:295`), toolchain/cache transfer (`:228–235`), full-history fetch (`:221`), browser download/unzip (`:266–280`), and installer/artifact transfer. Release jobs compile optimized binaries for three platforms (`:35,81,144`); main also runs macOS/ARM checks. No cache step appears in those release jobs. Actual ranking and seconds are **not measured**; workflow timeouts are not durations. Repeated nextest listing/root-test binary discovery usually reuses builds. No GitHub run/log was supplied or downloaded.

The earlier report proposed the four timed builds now reported above. An actual same-ticket conductor job/check pair with paths, tree records and cargo freshness logging remains to be measured; the controlled path-transition approximation is not that production run. One attributed production window recording held seconds by kind would decide the ranking and queue benefit. GitHub step durations from one complete `yard.yml` run would replace the workflow ranking guesses.
