# What fills Yard's build slots

## Rebuilds after edits (t-2694)

On 2026-12-28 at commit `4e636ef59c43c2fd055afe90c57053f7e5ea7dfc`, the Linux x86_64 build box used rustc and cargo 1.99.1.
Three earlier slot requests had timed out after 540 seconds with all slots taken.
A later reserved slot ran the complete lint matrix, but Yard killed the larger command at the repo check timeout before the test matrix finished.
A second combined test run also hit that timeout.
The complete test rows below therefore came from three further slot holds, one per source area.
Each cleaned/kept pair was measured in one hold and at one path; **do not compare pairs from different holds** as though their conditions were the same.
No tests were executed.

For each command and area, warm the command first, then append a changing comment to `src/store/mod.rs`, `src/service/mod.rs` or `src/cli.rs`; restore the file after its series.
The store test series appended one comment line; the other series also added a blank line.
The build path in every hold was `yard/` in this job's worktree, not a slot copy; the target directory belonged to the named slot.
Lint's three pairs ran in hold A, slot 3; test-store in hold B, slot 4; test-service in hold C, slot 3; and test-cli in hold D, slot 4.
Hold A was the first interrupted hold; its lint pairs all completed before the timeout.
Holds B–D each completed normally.
For each clean observation run `cargo clean --offline -p yard -p harness` before the timed command; for each kept observation leave the workspace artifacts from the preceding build.
Commands were `/usr/bin/time -f %e cargo clippy --all-targets -- -D warnings` and `/usr/bin/time -f %e cargo test --all-targets --no-run`.
Times are elapsed seconds, excluding slot waits and explicit cleans.
These are controlled in-command simulations: they do not change or bypass the real between-invocation tree guard, nor demonstrate slot-copy freshness.
Successful series cleaned workspace artifacts afterwards; interrupted slot runs did not record a successful build.
The benchmark edits were restored.

| Command and edit | Clean runs | Clean median | Kept runs | Kept median | Median difference |
|---|---|---:|---|---:|---:|
| Lint, store | 190.84, 103.02, 114.55 | 114.55 | 24.04, 26.43, 26.16 | 26.16 | 88.39 |
| Lint, service | 95.41, 104.01, 135.24 | 104.01 | 26.22, 26.73, 27.83 | 26.73 | 77.28 |
| Lint, cli | 99.00, 93.12, 66.75 | 93.12 | 18.33, 18.32, 18.24 | 18.32 | 74.80 |
| Test build, store | 162.85, 170.30, 174.07 | 170.30 | 29.32, 27.79, 42.94 | 29.32 | 140.98 |
| Test build, service | 165.40, 186.93, 227.58 | 186.93 | 51.14, 40.20, 36.31 | 40.20 | 146.73 |
| Test build, cli | 247.26, 222.52, 165.91 | 222.52 | 34.28, 31.89, 32.85 | 32.85 | 189.67 |

Additional interrupted observations, not included in those medians: the first hold's test-store clean runs were 100.57 and 110.97 s; the next hold's test-store clean runs were 161.74, 235.70 and 324.07 s and kept runs 58.58, 30.91 and 25.44 s, followed by test-service clean runs 250.49 and 268.80 s.
The first killed command left a benchmark comment in store; it was still present during that second hold, so its figures are not a clean single-edit comparison.
The second killed command also left a service comment.
Both were removed before the completed per-area holds.
These elapsed times vary considerably; medians are descriptive, not a production saving guarantee.

**Safety assessment, not an approved rule change.**
The slot copy compares file contents and mode; it removes and copies a changed regular file, keeps unchanged files and removes files no longer seen.
This is not yet proof that every changed input is newer than every relevant artifact: timestamp granularity, future timestamps, symlinks, ignored inputs, generated sources and build scripts need evidence.
Same-path reuse based on a tree change alone is therefore not established safe.
Keep the current cleaning rule until all cases below are demonstrated, including the cross-branch failure t-1171:

| Hazard | Required test or safeguard before relaxing the guard |
|---|---|
| Changed files and times | Build two different trees in the same copy, including old or equal-time sources, rapid rewrites and symlink targets; assert the executable and all relevant build-script outputs reflect the new inputs, not the earlier tree. |
| Removed or renamed files | Remove and rename used modules, manifest entries and build-script inputs; assert a correct rebuild or failure rather than a stale successful binary. |
| Failed or killed build | Interrupt a changed-tree build and retry; verify the absent record forces a clean before retry and no partial artifact is reused. |
| Another path in between (t-1526) | Alternate the slot copy and another path, including identical trees with embedded manifest paths; verify each binary resolves its own path and that path transitions still clean. |
| Nested target directories (t-1259) | Alternate trees while building into nested targets, including an untagged profile; verify every nested binary uses the current tree or the nested target is cleaned. |
| Environment or toolchain | Change compiler, flags, configuration and build-script environment, including inherited toolchains; verify Cargo or an explicit identity guard invalidates all affected artifacts, including nested targets. |

### Reuse probes (t-2789)

The `build_tree::tests::reuse_evidence` tests use small offline Cargo packages and a shared target.
They are controlled probes, not a production slot-copy run.
On the test host, all six passed; a passing test can intentionally demonstrate unsafe reuse.
The cleaning rule remains in force; these results do **not** justify relaxing it.

| Hazard | Observation and remaining safeguard |
|---|---|
| Changed files and times | A changed source dated 2019 produced the **old** executable with the target kept; the existing guard's clean produced the new executable. A relaxation needs a reliable freshness or content-identity safeguard. Equal times, rapid rewrites, symlink targets and build-script outputs are not demonstrated by this probe. |
| Removed or renamed files | Removing a used module made Cargo fail rather than report a stale successful build. Renamed modules, manifest entries and build-script inputs remain untested; a relaxation needs evidence for them as well. |
| Failed or killed build | Preparing a changed tree and leaving it unrecorded made the retry clean and produce the new binary. This simulates the missing record; it does not kill a running compiler or prove partial artifact handling under a real interruption. Retain the missing-record clean. |
| Another path in between | With two identical source trees embedding their manifest paths, a kept target built at the second path printed the **first** path; the path-change clean restored the second path. Actual slot-copy transitions are not demonstrated. Retain the path guard. |
| Nested target directories | With a nested target lacking `CACHEDIR.TAG`, a kept build of the second tree printed **before**, from the first tree; the existing guard's clean restored **after**. Other profiles remain unproven; retain nested-target cleaning. |
| Environment or toolchain | A build script declaring `rerun-if-env-changed` observed both values with its target kept. This does not cover undeclared environment, compiler versions, flags, configuration, inherited toolchains or nested targets. A relaxation needs those inputs tracked or guarded. |

The result for old changed sources is sufficient to reject unconditional reuse; the other probes are not a complete demonstration of their table rows.
A later ticket and the chief's agreement are required before changing the rule.

The copy and Cargo do not by themselves establish this full safety case; recommend **against relaxing the guard until these tests and safeguards pass**.
In particular, if changed inputs cannot be made demonstrably fresh, keeping the build must not be used.

Yard's replay estimates for 454 changes map Rust lines to planned crates: today mean/median 100%/100%, planned split 62%/70%, and split with store, engine, roles and adapters behind small interfaces 52%/46%.
Its assumptions include no interface changes and mapping store files by name.
A separate replay (decision P-17372) estimates mean code bytes recompiled for 455 landings by real top-level imports: links kept 89%, store upward imports cut 77%, store interface alone 84%, both plus ports upward imports cut 64%, and service and cli also untangled 60%.
These models differ and are estimates, not measured timings: **lines or bytes are not seconds**.

The latter replay suggests a rough ceiling of 36% of a measured kept-build lint time per check for the three cuts through ports, assuming compiled bytes and elapsed time scale alike.
Applied to the kept lint medians above, that is about 9.42 s for store, 9.62 s for service, or 6.60 s for cli per check.
With 2,934 check jobs over 639 merged tickets, about 4.6 checks per merged change including failed checks, the corresponding rough figures are 43.3, 44.3 and 30.3 s per merged change, respectively: all below the one-minute bar for these examples.
They are not a measured ceiling in seconds: the formula excludes variability, overhead, interface changes and other costs, and these three edits do not represent the whole change distribution.
On this evidence, do not prioritize even one link cut for build speed alone ahead of establishing safe reuse.

## Measurements on the Linux build box (t-2636)

On 2026-12-27, commit `386631a5fa7d0860f9de86fd4f845be05583d891`, Linux x86_64, rustc and cargo 1.99.1, one `yard slot run` held a slot for the following sequence.
The slot provided `CARGO_TARGET_DIR`; times are `/usr/bin/time` elapsed seconds, excluding slot wait and the explicit cleans.
First run both commands once to warm third-party dependencies, then from `yard/` run `cargo clean --offline -p yard -p harness` before each clean/warm pair:

| Command | Workspace clean | Warm | Difference |
|---|---:|---:|---:|
| `cargo clippy --all-targets -- -D warnings` | 108.16 | 0.35 | 107.81 s |
| `cargo test --all-targets --no-run` | 165.68 | 0.37 | 165.31 s |

These are single observations, not production averages.
Each pair starts separately clean: their differences must not be added as the cost of a check, which runs lint then test without an intervening clean.
No tests were executed.
The first slot request timed out after 540 seconds of waiting; the retry ran successfully.
The final workspace clean removed the experimental artifacts so a slot record cannot vouch for artifacts compiled at the experimental path.

For a job/check approximation in that same slot, a warm job `cargo build` took 0.27 s.
We then simulated the path guard with `cargo clean --offline -p yard -p harness` and ran the check's compile commands, in order, from a `git archive HEAD` copy at a different path, using the same target: clippy took 131.18 s and test `--no-run` 188.86 s.
Clippy checked `harness` and compiled `yard`; test compiled both `harness` and `yard`, with no third-party compile lines.
The tree was the same commit, but the guard requires a clean because the path differs and may be embedded in binaries.
This is a controlled approximation, not an actual conductor check: it excludes its other steps and any different check environment.
The warm job followed a full warm test build, so it does not represent every job.

**Correction (t-2694):** the live Yard check runs lint and only the app's tests; `yard/scripts/local-check.sh`, not the live check, runs `cargo test --all-targets --no-run`.
The pair above remains a measurement of that simulated pair, but its test-build time must not be attributed to each live check.
Using the same 29/74 upper-bound frequency and the 131.18 s cleaned lint observation gives **about 51 s per check**, not 125 s; it is still an optimistic extrapolation from one Linux observation, not a measured saving.
The test build remains relevant to jobs' own builds.
A stable source path is worth investigating only with isolation and freshness validation, never linking artifacts from another branch (see `yard/docs/design/repos.md`, “A shared build directory knows its last tree”).
Storage, checkout cleanup, embedded paths, failed builds, concurrent users and configuration differences must be validated before implementation.

Preferring a ticket's last slot already exists: `preferred_free` (`yard/src/service/gate/slots/test_slots.rs:109`, called at `slots.rs:1180`; `yard/docs/design/ci-throughput.md:279`) gives it that slot when free.
It is not a fix to build and cannot stop a clean when job and check paths differ.

Yard's ruling D-2636-1 examined 74 retained check logs from three hosts, for checks started from 2026-12-26 3:01 pm to 2026-12-27 2:02 pm Pacific, matched with check start events identifying slots and job session logs.
Of these, 71 cleaned:

- 38 involved different code: the ticket's own jobs had no recorded slot build on that host since the slot's last check.
- 4 had a ticket job build since then followed by edited files: probably different code.
- 29 possibly involved the same code at another path: the ticket's own job built since then with no later edit-tool call.

Thus same-code, different-path cleans were **at most 29 of 74 checks (39%)**, not a measured count.
The job build's slot number is absent from these records, another ticket may have built in between, shell edits or a failed earlier build are not seen, and a few job session logs were missing.

The remainder of this report is the earlier investigation; its estimates and proposed measurements are historical where superseded above.

## Earlier investigation: three candidates

Priority is provisional: command-level slot minutes are missing.
Savings overlap; do not add them.
The table does **not establish anything bigger than the owner's when-to-take-a-slot list** (P-15985, P-15990), which yard's role is writing into the briefs.
Same-tree reuse is the clearest separate opportunity, so it comes first; this report neither changes the briefs nor introduces replacement commands.

1. **Reuse validated same-tree builds across the job/check boundary.**
   Estimated optimistic scenario **101 seconds/check**: `(16/26 cleaned) × 164 seconds`, the median positive cargo total in 12 cleaned passing checks.
   This assumes all that cargo time is redundant and avoidable; measured causal savings: none.
   `yard/src/ports/job_runner/build_tree.rs:132` compares the tree and canonical path; `yard/src/cli/slot_run.rs:469` builds a slot copy while `yard/src/ports/job_runner/supervise.rs:502` guards the check's different path.
   Preserve separate verified outputs or unify the source path with correct cleanup and freshness checks; never simply remove the guard.
   Risk: stale binaries or embedded paths.
   Test alternating trees, identical trees at different paths, failures and killed builds; benchmark both paths before filing an implementation.
2. **Apply the brief's narrow-test rule instead of model-initiated whole-workspace runs.**
   Estimated direct saving **0 seconds/check** with the final check unchanged; indirect waiting saving unknown.
   The observed **788-second median waiting budget** is not a predicted saving (26 passing checks; zero intervention runs).
   There were 56 combined whole-workspace lint/test calls and 35 lint-only calls among 442, with 49 slot timeouts.
   `yard/briefs/build.md:5` already requires narrow tests; `yard/scripts/local-check.sh:151–173` supplies the final full lint/test build.
   Audit adherence to the forthcoming list, not final coverage.
   Risk: narrow tests miss affected code.
   Compare selected tests against the changed modules and preserve the final gate; measure held minutes before/after adoption.
3. **Keep proven noncompiling work out of slots, following that same list.**
   Estimated direct saving **0 seconds/check** for an unchanged final gate; queue saving unmeasured, sharing that **788-second observed budget**, not adding another one (26 checks, 442 calls; zero intervention runs).
   The 25 repo/console calls and 50 unseen scripts are candidates for inspection, not 75 proven mistakes.
   `yard/briefs/build.md:5` already excludes formatters and noncompiling script tests; `yard/src/cli/slot_run.rs:137` otherwise holds the whole command.
   Risk: a supposedly cheap script starts a compiler outside resource guards.
   Read every subprocess path; unknown or potentially compiling commands still require a slot.
   Compare classified held time before/after the list, without modifying the briefs here.

## Evidence and limits

Read commit `81f4acafa68585d30f1cd3c5653f13ca5f6e3241`.
Inputs are the ticket's 28 checks and 442 model calls, plus code, not fresh runtime observations.
No builds completed or tests ran: an earlier slot request was cancelled while waiting, before the revised no-slot instruction.
No further slot was requested.

For the 26 successes: wait totals 18,883 seconds, work 7,130; waiting is 72.6% of combined time.
Median wait/work are 788/193 seconds.
These are different aggregates, not a typical check's additive decomposition.
Sixteen were cleaned; four of those have zero reported cargo time.
The other twelve have cargo totals 77–1,121 seconds, median 164.
Zero means missing `Finished` lines, not zero compilation.
Cleaned work median is 158 seconds versus 306.5 uncleaned: comparing these mixed hosts/commands cannot estimate a cleanup penalty.

Models held slots for **26,396 minutes across 10,636 calls** over seven days, excluding checks.
Means were approximately 156, 160 and 90 seconds/call on the two Linux hosts and Mac.
Those means cannot be assigned to command kinds or compared causally with the shorter 442-call window.
Its 171 timeouts consumed approximately 1,550 lane-minutes but **zero compiling slot-minutes**.
Retrying sooner is not capacity creation.
Adding slots is not the first proposal: the primary host is power-limited at 35 W and back at six slots.

## Cleanup and repeated compilation

`build_tree.rs:115–151,184–249` builds a Git tree from a copied index, including untracked nonignored files, and compares `.yard-tree`'s tree plus resolved build path.
Missing/old-format records, changed content or changed paths trigger cleaning.
The record becomes pending before execution and is restored only after success; failure leaves the next build untrusted.
Empty targets need no clean.
Workspace members are cleaned across nested targets, retaining third-party dependencies; failed cleaning removes unit records, or ultimately the target directory.
“Three crates” is a workspace count, not three full dependency rebuilds.

At the time of the earlier report, clippy and test-build penalties were unmeasured.
The separately cleaned pairs above now give single-host measurements, but the earlier table still cannot allocate its cargo totals between the commands or separate necessary from redundant compilation.

Stable `slot_copy` paths already exist (`repos.md:201–223`).
They avoid moving every job's source path, but not changed trees or switching between the job copy and check checkout.
Safe avoidance means reusing only outputs validated for the same source and build identity, or isolated per-identity outputs with storage/eviction costs.
It does not mean one lane trusting another lane's arbitrary artifacts.
Per-ticket target partitions prevent cross-lane workspace reuse but cost disk; stable paths alone cannot avoid cleaning changed trees.

`local-check.sh:151–173` runs clippy on all targets, then `cargo test --all-targets --no-run`, then lists tests and runs selected tests.
Clippy's checking metadata is not a linked test executable: shared parsing/type checking is repeated during code generation, but the whole dependency graph is not necessarily rebuilt twice.
Subsequent identical `cargo test` invocations normally reuse executables; seeing another cargo command is not proof of recompilation.
The app uses its own toolchain/workspace and `${CARGO_TARGET_DIR}/app` (`:95–99,175–189`), with separate clippy, tests and iOS checking on Mac.
They are distinct required products, not interchangeable outputs.
A preceding model build may be narrower, use different flags, or lose reuse at the path/tree guard even in the same slot.

Low core use has several code explanations: `live.rs:1150–1165` sets check jobs/threads to `build_threads`, else `max(cores/builds,1)`, unless environment entries override them.
Thus increasing slots can shrink each check's parallel allowance.
`slot_run.rs:439–469` instead fills configured environment, without computing that share; model tests also inherit the test-thread limit (`live/runner.rs:410–423`).
Cargo's crate graph, a final rustc/link phase, sequential local-check parts, and tests doing waits can all leave only one or two cores busy.
Neither the effective settings nor the processes behind the seven-slot snapshot were supplied; power throttling is additional, not proof of any one code cause.

## What the command mix supports

The categories are text matches, not measured slot-time shares.
For a call holding a slot for T seconds, avoiding unnecessary work saves at most T; T is unknown by kind.

| Kind (calls/no slot) | Implication for the slot-taking list |
|---|---|
| Tests (202/59) | Usually need compilation; retain slots and narrow filters, not blanket rejection |
| Mutation/copied tree (66/25) | Different source variants need separate validation; inspect scope, not automatic reuse |
| Whole lint/tests (56/32) | Strongest count evidence for auditing unnecessary broad model runs |
| Unseen scripts (50/27) | Contents unknown; cannot safely classify as noncompiling |
| Whole lint (35/17) | Audit duplication with final-check lint; keep final gate intact |
| Repo/console scripts (25/9) | Inspect subprocesses: some scans compile lint, others need no slot |
| Compile only (8/2) | Legitimate slot work; same-identity reuse may help |

The data cannot quantify how much the list removes.
In particular, `ci-throughput.md:256` says yard cannot split a command it does not understand: guidance does not make arbitrary shell commands safely splittable.
This report proposes no automatic split or alternative command interface.
Do not cache test results merely because compilation is unchanged.

## Attribution and remaining measurements

The `builds` table currently distinguishes only `check`/`job` (`store/builds.rs:125–143`).
Add a separate `command_kind` column without replacing that distinction.
In the existing `yard slot run` path, conservatively classify direct argv into test, lint, compile, known script or unknown (`slot_run.rs:137,257`); shell wrappers and unseen scripts remain unknown unless inspected.
Carry the bounded label on the existing take request through `service/slot.rs:105` to `Store::note_build`'s insert.
No new entry point or raw secret-bearing command storage is needed.
Store the label with each hold so restart/free retains it.
Group `job_slot_ms`'s existing taken-to-free calculation (`store/builds.rs:422`) by label.
The claim timestamp (`:171–185`) separates preclaim reservation, not preparation; add a command-start marker if preparation needs separate timing.
Classification is attribution, never permission to bypass a slot.
Timed-out waits need separate counts because no build row may exist; audit classification against a sampled log window.

In `.github/workflows/yard.yml`, likely expensive non-test work is clippy (`:243`), nextest's compilation (`:295`), toolchain/cache transfer (`:228–235`), full-history fetch (`:221`), browser download/unzip (`:266–280`), and installer/artifact transfer.
Release jobs compile optimized binaries for three platforms (`:35,81,144`); main also runs macOS/ARM checks.
No cache step appears in those release jobs.
Actual ranking and seconds are **not measured**; workflow timeouts are not durations.
Repeated nextest listing/root-test binary discovery usually reuses builds.
No GitHub run/log was supplied or downloaded.

The earlier report proposed the four timed builds now reported above.
An actual same-ticket conductor job/check pair with paths, tree records and cargo freshness logging remains to be measured; the controlled path-transition approximation is not that production run.
One attributed production window recording held seconds by kind would decide the ranking and queue benefit.
GitHub step durations from one complete `yard.yml` run would replace the workflow ranking guesses.
