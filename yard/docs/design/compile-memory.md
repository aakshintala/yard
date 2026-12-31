# What Yard's library tests cost to compile (t-2576)

Compiling `rustc --crate-name yard --test` peaked near 7 GiB, so a few such builds reached the lane user's memory limit.
No compiler setting reached the under-3-GB aim.
The gate evidence for the store extraction passes on split `e8313f201` plus the F-9775–F-9778 fixes against main `44f184e5f`: standalone store test rustc 2.200 GB, whole cold build 6.788 GB, and paired median edit ratios 0.608x for yard and 0.679x for store including dependent yard.
Earlier commit pairs and unpaired misses below are historical, not current gate evidence.

## Before and after

Linux, `/usr/bin/time -v` peak of the largest process, dependencies already built, one run each on a shared host, so times vary with load.
"Cold" builds `yard` from nothing; "one line" rebuilds after appending a comment to `src/lib.rs`.
No setting was changed, so "after" is the same as main.

| Commit | Cold | One line |
|---|---|---|
| `d239678d1` (26 December, 7:54 pm Pacific) | 6.38 GiB, 174 s | 4.90 GiB, 33 s |
| `82b4d5eb3` (main, 28 December, 5:54 pm Pacific) | 6.93 GiB, 260 s | 5.19 GiB, 36 s |
| after compiler-settings study (no setting changed) | 6.93 GiB, 260 s | 5.19 GiB, 36 s |

### Store extraction comparison (t-2932)

| Target / revision | Cold test compile peak / time | One line in library root | One line in store |
|---|---|---|---|
| Unsplit yard, supplied Linux `82b4d5eb3` baseline | 6.93 GiB / 260 s | 5.19 GiB / 36 s | Not measured |
| Store crate, latest t-3057 split | 1.956 GiB / 47.343 s | Not applicable | Store-only edit 35.508 s, report-only feature-resolution change |
| Remaining yard / whole workspace, historical unpaired t-3057 split | Largest yard test rustc 5.735 GiB; whole build 150.551 s and aggregate peak 6.565 GB | 20.344 / 26.073 s; not paired gate evidence | 24.222 / 41.583 s; not paired gate evidence |
| Historical paired t-3057 split vs main `e7476d657ac8` | Retained memory passes above | Median 12.161 / 18.735 s = 0.649x, passes | Median 14.174 / 18.834 s = 0.753x, passes |
| Historical split `b6a2e1796` vs main `2bf70024f` | Store rustc 1.969 GiB; whole build 204.044 s, aggregate 6.278 GB | Median 24.811 / 44.253 s = 0.561x, passes | Median 37.017 / 53.773 s = 0.688x, passes |

The design fallback at `80a0b52d2` makes no before/after saving claim.
No compilation was run for this docs-only dependency audit.
Configured opening, effective-settings caching, pipeline interpretation, live token masking and cross-layer tests need separate cuts before the crate move; see [store-crate.md](store-crate.md) for each reference, its destination and five proposed pieces.
Its measurement protocol requires a same-host unsplit baseline, store and remaining-library peaks, and combined one-line rebuilds for both library and store edits.
The historical Linux figures cannot serve as a same-host baseline for an experiment on the Mac.

Between the two supplied December measurements, the peak grew by about 0.5 GiB.
`yard/src` gained about 35,000 net lines over 208 commits in that time, and no merge added more than 1,500, so this is steady growth and not one merge (inferred from line counts; merges were not compiled one by one).

## Unsplit baseline and extraction measurement stop (t-3057)

Measured on 30 December 2026 on the box (Linux x86_64), source commit `500968c864701d65c01f4a05b99da03e1436b45c`, before moving storage.
Compiler: `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, LLVM 23.1.1, target `x86_64-unknown-linux-gnu`.
Cargo's test/dev profile is unchanged: workspace opt-level 0 and line tables, dependency overrides from Cargo.toml, `CARGO_INCREMENTAL=1`, no requested features, locked dependency resolution including dev-dependencies.
Cargo parallelism is its default (24 affinity CPUs, no explicit jobs cap); test threads are 4, though no tests execute in the timed command.

Every compile ran through `yard slot run --`, with a job-local target and `RUSTC_WRAPPER` invoking `/usr/bin/time -v` separately for each rustc process.
The command inside the slot was `cargo test -p yard --lib --no-run --locked`.
External dependencies were prepared once; workspace artifacts for yard, yard-values and harness were then cleaned in that private target before the cold case.
Linking is included; external dependency compilation is excluded.
The cold case includes workspace dependencies.
Each one-line case appends one comment, in `src/lib.rs` or `src/store/events.rs`; each comment is restored and the unchanged build warmed before the next observation.
The target stays warm between edits.
Slot waiting is excluded.
No compiler setting was changed.

| Unsplit case | Largest rustc RSS, bytes (GiB) | That rustc wall, s | Cargo path wall, s | Sampled whole-path peak, bytes |
|---|---|---|---|---|
| Cold library tests | 7,785,607,168 (7.251) | 92.68 | 96.657 | 7,771,848,704 |
| Library comment, observation 1 | 5,350,461,440 (4.983) | 14.43 | 14.726 | 5,364,879,360 |
| Library comment, observation 2 | 5,286,342,656 (4.923) | 14.12 | 14.673 | 5,163,233,280 |
| Store comment, observation 1 | 5,717,794,816 (5.325) | 16.16 | 16.707 | 5,647,888,384 |
| Store comment, observation 2 | 5,708,410,880 (5.316) | 15.92 | 16.194 | 5,708,410,880 |

All largest rustc records above are `--crate-name yard --test`.
Cargo-path wall includes the measurement launch/poll overhead (up to 0.5 s).
Whole-path RSS is the sum of Cargo and its descendants' resident pages from `/proc`, sampled every 0.5 seconds; it can double-count shared pages and miss a short per-process peak, so it is not interchangeable with time's per-process high-water RSS.
These are library-test compile measurements, **not** the final whole-workspace-with-tests peak required after extraction.
The repeated edit observations expose some shared-host noise; there is no paired split comparison or savings claim.
The compiled unsplit yard library lists 7,351 tests; tests were listed, not executed.

D-3057-1 permits yard-owned Config extension traits; D-3057-3 supplies access-only repo names as plain opening data and moves daemon-version assembly to yard.
Both standalone store and yard library test executables now compile.
The historical extraction stops below are superseded by the completed D-3057-5 audit and paired measurements.

### First split measurements and original gate (superseded by D-3057-4 below)

Measured on the same box, compiler, target and unchanged profile as above, source HEAD `500968c864701d65c01f4a05b99da03e1436b45c` plus the uncommitted t-3057 extraction.
`CARGO_INCREMENTAL=1`, default Cargo parallelism, no explicit requested features; yard's dev-dependency enables store's `test-support` feature.
Every compile ran through `yard slot run -- env CARGO_TARGET_DIR=<job-local-target> CARGO_INCREMENTAL=1 RUSTC_WRAPPER=<per-process-time-wrapper> python3 <sampler> <label> <command>`.
The wrapper and 0.5-second descendant-RSS sampler are the same as baseline.
Commands in the table include linking, exclude test execution and slot wait.
The fresh split target prepared external dependencies once before cleaning only yard-store, yard-values and harness artifacts for store's cold case.

| Split case / command | Largest rustc RSS, bytes (GiB) | That rustc wall, s | Cargo path wall, s | Sampled whole-path peak, bytes |
|---|---|---|---|---|
| Store cold: `cargo test -p yard-store --lib --no-run --locked` | 2,089,349,120 (1.946), yard_store test | 18.26 | 22.315 | 2,140,700,672 |
| Yard preparation: `cargo test -p yard --lib --no-run --locked` | 6,170,624,000 (5.747), yard test | 77.09 | 161.695 | 6,207,963,136 |
| Appended root comment: `cargo test -p yard --lib --no-run --locked` | 4,254,121,984 (3.962), yard test | 13.13 | 13.714 | 4,311,539,712 |
| Appended store comment, including dependant: same yard command | 4,235,915,264 (3.945), yard test | 22.31 | 27.138 | 4,182,716,416 |

Yard preparation includes newly needed external dependencies and is **not** a dependency-prepared cold yard comparison.
Store's independent compile passes the 3,000,000,000-byte gate.
The root edit is 0.931x unsplit's first 14.726-second observation.
**The store edit misses the gate:** 27.138 / 16.707 = **1.624x**, above 1.20x (20.0484 seconds).
It also exceeds the second unsplit observation's 19.4328-second allowance.
Storage's library rustc accounts for 4.08 seconds (842,948,608-byte peak), followed by yard's test rustc at 22.31 seconds (20.37 user CPU seconds, 4.28 system CPU seconds).
These two compiles account for almost all the Cargo path; no additional external dependency was compiled on the edit.
The remaining bottleneck is rebuilding the dependent yard test crate, not compiling store alone.

An exploratory root insertion took 61.924 seconds and 7,081,672,704 bytes in yard's test rustc.
It shifted source spans unlike the baseline's appended comment and is excluded from the paired gate.
Restoring that insertion took 64.34 rustc seconds; restoring the later appended comment took 24.07 rustc seconds.
Shared-host noise and incremental invalidation remain material; these are observations, not a diagnosis of which compiler phase regressed.
Both measurement comments were removed.

Per the original ticket this first result stopped for yard's role.
D-3057-4 accepted that 1.624x result for memory saved and authorized completion with a revised **1.75x median store-edit** limit; yard-root stays **1.20x** and store tests stay below **3,000,000,000 bytes**.
The repeated measurements below supersede the first observation for the current gate.
Ports still needs its own decision; undo is reverting the PR.

### Repeated amended-gate measurements (t-3057, D-3057-4)

Same box, compiler, target, profile, default Cargo jobs and sampler as the saved unsplit baseline above.
Source: `6c56c79a2` (main merged into the saved extraction) plus uncommitted extraction follow-ups, on 30 December 2026.
The commands still run inside `yard slot run`, using a private target, `CARGO_INCREMENTAL=1` and the per-process `/usr/bin/time -v` wrapper.
External dependencies were prepared by the full all-targets compile; `cargo clean -p yard -p yard-store -p yard-values -p harness` removed only workspace artifacts before each cold case.
Test execution and slot wait are excluded; linking and workspace dependencies are included.
RSS sampling sums Cargo's descendants every 0.5 seconds, as for baseline.

| Case / command | Largest rustc RSS, bytes | That rustc wall, s | Cargo path wall, s | Sampled aggregate peak, bytes |
|---|---|---|---|---|
| Store cold: `cargo test -p yard-store --lib --no-run --locked` | 2,100,518,912 (1.956 GiB), store test | 36.94 | 47.343 | 2,139,529,216 |
| Whole cold: `cargo test --all-targets --no-run --locked` | 6,157,844,480 (5.735 GiB), yard test | 114.48 | 150.551 | 6,565,208,064 |
| Root append 1: `cargo test -p yard --lib --no-run --locked` | 4,309,934,080, yard test | 19.93 | 20.344 | 4,227,944,448 |
| Root append 2: same command | 4,193,697,792, yard test | 25.57 | 26.073 | 4,236,451,840 |
| Store append 1, dependent yard included: same command | 4,221,702,144, yard test | 21.17 | 24.222 | 4,249,812,992 |
| Store append 2, dependent yard included: same command | 4,222,869,504, yard test | 36.22 | 41.583 | 4,238,761,984 |
| Store-only append: `cargo test -p yard-store --lib --no-run --locked` | 2,101,989,376, store test | 27.75 | 35.508 | 2,042,884,096 |
| Root top insertion: `cargo test -p yard --lib --no-run --locked` | 7,110,946,816, yard test | 64.40 | 64.930 | 7,184,740,352 |
| Store top insertion, dependent yard included: same command | 5,087,580,160, yard test | 23.06 | 28.385 | 4,990,455,808 |

Append observations modify `src/lib.rs` or `store/src/store/events.rs` by one comment at the end; each is removed and the unchanged build warmed before the next.
Top insertion uses one comment before the first line, then the same restore/warm protocol.
Every temporary comment was removed.
The store-only case follows a yard build and changes feature resolution back to store alone: it includes workspace yard-values (7.20 s) and harness (1.80 s), not only the test rustc.
It is report-only, not a gate comparison.

**The amended gates are missed.**
Root observations are 1.382x and 1.777x the corresponding saved 14.726 / 14.673 seconds, both above 1.20x.
Store's median is 32.9025 seconds versus the unsplit 16.4505: **2.000x**, above 1.75x.
Its allowed median would be 28.788375 seconds.
Store library rustc takes 2.59 / 4.64 seconds, peaking at 847,151,104 / 823,709,696 bytes; yard's dependent test rustc takes 21.17 / 36.22.
No external dependency recompiled in the combined edit observations.
Time remains concentrated in yard's test rebuild.
Variation is substantial; no cause of shared-host noise or compiler-phase regression has been established.

Store's own cold test rustc passes the 3 GB limit.
The complete cold workspace-with-tests sample is below 7 GB, so that run requires no crate cap; no profile or Cargo parallelism was changed.
The report-only root insertion exceeds 7 GB even in one rustc; it is not a cold whole-build cap measurement or an edit-time gate.
No unsplit insertion pair was measured: the renewed gate miss stops further implementation/measurement under D-3057-4.
No capped-build result is claimed.

D-3057-5 supersedes that historical stop.
The identity-map/filter audit, focused helper and fixture tests, 44 application-owned integration tests and final all-target clippy now pass.
The report-only unsplit insertion pair was dropped.
No test or assertion was removed or weakened.


### Historical CPU records and paired protocol (D-3057-5)

The earlier wall/RSS observations remain history, not gate evidence.
Reading the saved per-rustc time records gives these user/system CPU seconds (CPU can exceed wall time because rustc is multithreaded):

| Historical observation | rustc | User CPU s | System CPU s |
|---|---|---:|---:|
| Unsplit cold | yard test | 161.48 | 7.79 |
| Unsplit root 1 / 2 | yard test | 14.04 / 13.54 | 2.67 / 2.56 |
| Unsplit store 1 / 2 | yard test | 18.88 / 18.17 | 2.98 / 3.02 |
| First split root append | yard test | 12.39 | 2.46 |
| First split store append | yard_store lib; yard test | 3.12; 20.37 | 0.90; 4.28 |
| Repeated root append 1 / 2 | yard test | 17.97 / 22.25 | 4.16 / 5.08 |
| Repeated store append 1 | yard_store lib; yard test | 2.02; 19.01 | 0.51; 4.22 |
| Repeated store append 2 | yard_store lib; yard test | 3.83; 31.68 | 0.81; 5.79 |
| Latest store cold | yard_store test | 59.97 | 3.12 |
| Latest whole cold | yard test | 184.45 | 9.70 |

D-3057-5 retains the 2.10 GB store and 6.57 GB whole-build memory evidence unless materially changed.
It requires at least five alternating, back-to-back pairs per root/store append case, each pair in one slot, with each unchanged side warmed first.
The unsplit copy is main `e7476d657ac8`, last merged into split HEAD `838530cc5` plus the fixture/map/document changes in this PR.
Each side has a private target, the same saved wrapper/sampler and incremental setting.
Record every start load average and rustc CPU time; compare median wall times at 1.20x root and 1.75x store including dependent yard.
D-3057-6 starts every slot in the worktree and changes directory inside its command.
The report-only unsplit top-insert comparison is no longer required.

### Historical paired observations against e7476d657ac8 (D-3057-5)

Measured on the same Linux x86_64 box, rustc 1.99.1 (58cf8f9c3), target x86_64-unknown-linux-gnu, unchanged test/dev profile and locked features, `CARGO_INCREMENTAL=1`, default Cargo jobs.
Command on both sides: `cargo test -p yard --lib --no-run --locked`.
Slot launches from the worktree; its command changes directory for unsplit.
Both sides use private targets, the saved `/usr/bin/time -v` rustc wrapper and 0.5-second descendant-RSS sampler.
Linking and dependent workspace compilation are included; test execution, warm/restore compiles and slot waiting are excluded.
No external dependency recompiled in a measured edit.
Each edit appends one comment to `src/lib.rs` or store `events.rs`, then truncates that comment and warms the unchanged tree.
Both sides are warmed before their edit.
Pair 1 also needed an initial split preparation before its split edit; the warm-up is excluded.
One slot covers both sides of each pair; odd pairs run unsplit first and even pairs split first.
Load columns are 1/5/15-minute start averages.
CPU columns are user/system seconds, one entry for **every** measured rustc; `yard` is the test crate and `store` is the yard_store library.

| Case/pair/side | Cargo wall s | Start load 1/5/15 | rustc user/system CPU s | Sampled peak bytes |
|---|---:|---|---|---:|
| root 1 unsplit | 17.238 | 2.23/3.44/3.35 | yard 20.20/3.00 | 5938573312 |
| root 1 split | 12.137 | 4.14/3.56/3.39 | yard 11.21/2.43 | 4319096832 |
| root 2 unsplit | 18.735 | 2.34/3.14/3.26 | yard 22.96/3.54 | 5725253632 |
| root 2 split | 11.631 | 2.70/3.26/3.30 | yard 10.51/2.09 | 4292747264 |
| root 3 unsplit | 18.244 | 1.76/2.89/3.17 | yard 22.98/3.82 | 5670420480 |
| root 3 split | 12.161 | 1.78/2.77/3.12 | yard 11.10/2.32 | 4228628480 |
| root 4 unsplit | 25.859 | 1.77/2.61/3.04 | yard 33.15/4.37 | 5670518784 |
| root 4 split | 13.171 | 1.60/2.65/3.06 | yard 11.91/2.41 | 4273070080 |
| root 5 unsplit | 20.274 | 2.63/2.79/3.07 | yard 24.85/3.69 | 5876862976 |
| root 5 split | 12.662 | 2.69/2.78/3.06 | yard 11.68/2.47 | 4288647168 |
| store 1 unsplit | 18.265 | 1.94/2.58/2.98 | yard 22.51/3.42 | 5688205312 |
| store 1 split | 14.174 | 1.65/2.43/2.91 | store 1.52/0.43; yard 11.24/2.44 | 4195659776 |
| store 2 unsplit | 18.834 | 1.73/2.34/2.85 | yard 23.46/3.49 | 5733474304 |
| store 2 split | 14.178 | 1.81/2.41/2.89 | store 1.38/0.37; yard 11.40/2.41 | 4243873792 |
| store 3 unsplit | 18.300 | 1.91/2.31/2.82 | yard 23.34/3.50 | 5744967680 |
| store 3 split | 13.706 | 1.73/2.22/2.77 | store 1.26/0.34; yard 11.45/2.61 | 4273745920 |
| store 4 unsplit | 20.417 | 1.36/2.03/2.67 | yard 25.30/3.61 | 5699719168 |
| store 4 split | 13.727 | 1.44/2.11/2.72 | store 1.42/0.34; yard 11.60/2.51 | 4164751360 |
| store 5 unsplit | 19.363 | 1.66/2.04/2.65 | yard 24.18/4.07 | 5845741568 |
| store 5 split | 15.850 | 2.51/2.17/2.67 | store 1.98/0.45; yard 12.39/2.57 | 4304740352 |

Root medians: unsplit **18.735 s**, split **12.161 s**, **0.649x**, passing 1.20x.
Store medians: unsplit **18.834 s**, split **14.174 s**, **0.753x**, passing 1.75x including dependent yard.
All 20 measured commands succeeded; all probe comments were removed.
No cap is needed by the retained 6.565 GB whole-build observation.
The fixture-only repair does not materially change that compile or store's 2.10 GB result, so D-3057-5 retains both memory passes.
Those observations established the gates for that earlier source pair, not for the later merge or incremental performance on another machine.
Ports still needs a decision.

## Historical gates after merging main 2bf70024f (F-9467)

This replaces the earlier pair's gate evidence, not its historical observations.
Source: split `b6a2e1796ab629a12cc9764439f5f3dfa5a0f48c`, with no code edits; unsplit archive `2bf70024f0ea4c3bd21372bd25b01cd1947aeebd`, its last merged main.
Measured 30 December on the same Linux x86_64 box, rustc 1.99.1 (58cf8f9c3 2026-10-13), target x86_64-unknown-linux-gnu.
Profiles, dependency features and Cargo concurrency are unchanged; `CARGO_INCREMENTAL=1` on both.
Fresh private targets `$TMPDIR/t3057-r2-split` and `$TMPDIR/t3057-r2-unsplit` keep this experiment separate from earlier builds.
Dependencies were prepared before timing; `cargo clean -p yard -p yard-store -p yard-values -p harness` removes only workspace artifacts for split cold cases (omit yard-store on unsplit).
Each cold gate below rebuilt only workspace crates.
An initial standalone store preparation also rebuilt external feature variants: 46.612 s, 2,107,359,232-byte store rustc; it is not the prepared cold case below.

All compilations ran in slots launched from the worktree, changing directory inside the command for unsplit.
Both sides use the saved `/usr/bin/time -v` rustc wrapper and 0.5-second aggregate descendant-RSS sampler.
Commands: `cargo test -p yard-store --lib --no-run --locked` for standalone store, `cargo test --all-targets --no-run --locked` for the whole split workspace, and `cargo test -p yard --lib --no-run --locked` for unsplit cold and both sides of every edit pair.
Linking is included, execution and slot waiting are not.
The sampler's peak can be below a rustc high-water mark between samples.

| Prepared cold case | Cargo wall s | Largest rustc | rustc RSS bytes (GiB) | rustc wall s | rustc user/system CPU s | Aggregate sampled bytes |
|---|---:|---|---:|---:|---|---:|
| Standalone store | 39.542 | yard_store test | 2114142208 (1.969) | 31.27 | 50.83/2.75 | 2065072128 |
| Whole split workspace | 204.044 | yard test | 6123556864 (5.703) | 173.22 | 262.42/12.48 | 6277783552 |
| Unsplit yard | 161.033 | yard test | 7787528192 (7.253) | 152.63 | 251.79/11.62 | 7840268288 |

Store passes 3,000,000,000 bytes.
The split whole build passes 7,000,000,000 bytes without a cap; its complete build time is 204.044 s.
Unsplit cold is a baseline, not a split-cap gate.
No cap, profile or test-selection reduction was used.
The remaining yard test rustc is still the largest process.

After checks and these cold measurements, five pairs per case ran, one slot per pair.
Warm each unchanged side before editing, append one comment to `src/lib.rs` or store `events.rs`, measure, truncate the comment, and restore the warm unchanged build.
Odd pairs run unsplit first; even pairs split first.
No external dependency recompiles in any measured pair.
Package-cache lock waits were logged in root 2 split and store 5 unsplit/split; their wall time is retained, with no discarded observations.
Load is 1/5/15-minute averages.
CPU names every measured rustc; `yard_store` is the library, `yard` the test.

| Case/pair/side | Cargo wall s | Start load 1/5/15 | rustc user/system CPU s | Sampled peak bytes |
|---|---:|---|---|---:|
| root 1 unsplit | 52.947 | 19.27/13.42/12.56 | yard 54.55/8.83 | 5795266560 |
| root 1 split | 28.422 | 16.91/14.93/13.22 | yard 24.36/5.50 | 4275015680 |
| root 2 unsplit | 62.380 | 20.15/17.33/14.72 | yard 67.71/10.15 | 5832679424 |
| root 2 split | 26.559 | 19.03/16.72/14.35 | yard 22.36/4.95 | 4243070976 |
| root 3 unsplit | 40.846 | 19.27/21.35/18.34 | yard 46.85/7.78 | 5782482944 |
| root 3 split | 21.605 | 13.44/19.11/17.81 | yard 18.51/5.00 | 4318109696 |
| root 4 unsplit | 31.307 | 14.18/19.47/18.48 | yard 36.26/5.76 | 5797060608 |
| root 4 split | 24.061 | 21.20/21.24/18.98 | yard 20.55/4.41 | 4218101760 |
| root 5 unsplit | 44.253 | 13.15/13.95/15.75 | yard 53.51/7.28 | 5802389504 |
| root 5 split | 24.811 | 15.84/14.38/15.73 | yard 21.59/4.92 | 4299051008 |
| store 1 unsplit | 53.773 | 24.06/20.42/17.91 | yard 60.72/8.77 | 5843755008 |
| store 1 split | 37.017 | 24.13/21.97/18.77 | yard_store 2.43/0.81; yard 28.83/6.47 | 4258443264 |
| store 2 unsplit | 55.628 | 10.25/14.33/16.35 | yard 63.11/9.51 | 5805162496 |
| store 2 split | 33.401 | 10.25/15.26/16.77 | yard_store 3.28/1.20; yard 24.77/5.87 | 4191416320 |
| store 3 unsplit | 62.078 | 19.34/15.97/16.36 | yard 66.66/9.15 | 5847396352 |
| store 3 split | 39.821 | 29.71/21.68/18.42 | yard_store 3.50/1.08; yard 29.77/6.26 | 4225859584 |
| store 4 unsplit | 48.819 | 14.46/17.80/17.99 | yard 50.70/9.41 | 5692964864 |
| store 4 split | 40.911 | 14.03/18.81/18.31 | yard_store 3.40/0.92; yard 31.01/6.60 | 4239327232 |
| store 5 unsplit | 31.619 | 12.34/15.53/16.65 | yard 35.85/6.22 | 5795606528 |
| store 5 split | 29.000 | 9.55/14.09/16.08 | yard_store 2.61/0.68; yard 21.76/5.24 | 4202872832 |

Root medians: **44.253 s unsplit**, **24.811 s split**, **0.561x**, below 1.20x.
Store medians including dependent yard: **53.773 s unsplit**, **37.017 s split**, **0.688x**, below 1.75x.
All 20 measured commands pass; all probe comments are removed.
Higher host loads than the earlier experiment are recorded, not used to adjust observations.
These refreshed results pass all four gates; they promise no fixed wall time on a shared host.
Ports still needs its own decision.
Only measurement documents changed after the pairs.

## Settings tried

An earlier job measured these on `254f5b602`; compare them only with its baseline.

| Setting | Cold | One line |
|---|---|---|
| baseline | 6.56 GiB, 169 s | 5.17 GiB, 23 s |
| test `debug = 0` | 6.39 GiB, 170 s | 5.04 GiB, 37 s |
| test `codegen-units = 16` | 6.99 GiB, 189 s | 5.88 GiB, 81 s |
| `CARGO_INCREMENTAL=0` | 6.76 GiB, 179 s | 6.67 GiB, 245 s |

## Why no setting can do it

`-Ztime-passes` on main, resident memory after each phase of the cold test compile:

| Phase | Test library | Plain library |
|---|---|---|
| macro expansion | 1.4 GiB | 0.7 GiB |
| type check | 3.1 GiB | 1.7 GiB |
| borrow check | 5.1 GiB | 2.7 GiB |
| monomorphization | 6.2 GiB | 3.4 GiB |
| code generation (peak) | 6.9 GiB | 4.1 GiB (118 s in all) |

The test compile passes 3 GiB before any code is generated, so debug information, codegen units and incremental settings cannot bring it under.
`cargo check` of the test library alone peaks at 5.07 GiB (89 s).
Even with every test moved out, the plain library is over the limit.

## Proposed split

Main has about 256,000 lines of library code and 280,000 of tests.
The two measured sizes give about 1.4 GiB plus 10.5 MiB per 1,000 lines.
By that estimate a crate, with its tests, stays under 3 GB up to about 130,000 lines.

The obstacle: 25 top-level modules, nearly all of the code, depend on one another in one cycle.
A crate cannot be cut from it until the upward references are gone.
The largest case is `store`, which should be near the bottom but names `conductor` (47 times), `ports` (43), `dispatcher` (42) and `config` (31).
These are counts of `crate::` paths outside test files and inline test modules.

Crates, bottom first, with lines of code and tests as they are today:

| Crate | Holds | Lines | Estimated peak |
|---|---|---|---|
| types | `types` and the other modules with no upward use | under 10,000 | under 1.6 GiB |
| store | `store` | 127,000 | 2.7 GiB |
| ports | `ports` | 75,000 | 2.2 GiB |
| conductor | `conductor` | 50,000 | 1.9 GiB |
| service | `service` | 97,000 | 2.4 GiB |
| yard | `cli`, `dispatcher`, `worker` and the rest | about 180,000 | 3.3 GiB, so it needs one more cut |

Steps, each its own ticket, measured before the next:

1. Cut store's upward references in the separately reviewable pieces in [store-crate.md](store-crate.md), including test-only and build-time dependencies.
   Then extract and measure store and remaining yard cold and after one-line edits.
   D-3057-4 accepts the first 1.624x store-edit result for memory saved (cold yard test rustc 7.251 to 5.747 GiB, store edit 5.325 to 3.945 GiB at about ten seconds' cost), because memory limits concurrent builds and no other cut is known to avoid dependent yard test recompilation.
   Store tests must stay below 3 GB; yard-root edits stay within 1.20x; the median of at least five paired store edits, dependent yard included, must stay within 1.75x its same-host unsplit median.
   The earlier unpaired repeats are history only under D-3057-5; the completed paired measurements decide the gate, without silently relaxing either limit.
   The full cold workspace sample refreshed after main `44f184e5f` is 6.788 GB; top-insert and store-only probes are report-only.
   Ports still needs its own decision.
   Undo: revert the PR. 2.
   **Ports is not worth an extraction ticket yet:** first require the measured store experiment to pass those limits and identify the remaining memory bottleneck.
   Its estimated peak alone is not a reason.
   If justified, audit and cut ports' upward closure before extraction, then reassess conductor. 3.
   Cut the top: `service` and `cli` use each other today.

UNVERIFIED: every estimated peak above except the measured store extraction.
Store's cold tests and paired rebuild paths are now measured; later cuts still need their own evidence.
The historical all-tests-removed experiment lowered peak from 6.93 to 4.07 GiB but is not an authorized reduction in test selection.

Until the split lands, the ways to stop the kills are fewer builds at once or a higher memory limit.

## Historical gates after merging main 3168078a6 (F-9592)

Measured on the box, Linux x86_64, 30–31 December 2026.
Split source is `9590b22cdc97178308c55bb455844d6860eb3861` plus the F-9589 lint scopes, F-9590 selector regression and F-9591 inventory/document fixes in this PR.
Unsplit source is an archive of last-merged main `3168078a6ddbc23d44e57c05b0da38b1ec83c1c6`, not the older baseline.
Compiler: rustc 1.99.1 (58cf8f9c3 2026-10-13), target `x86_64-unknown-linux-gnu`; unchanged test/dev profiles, default Cargo jobs, locked dependencies, CARGO_INCREMENTAL=1 and no requested features.
Workspace feature unification applies to the whole build.
Separate private targets retain prepared external dependencies.
All compilations used build slots started in the worktree; the unsplit command changes directory inside it.

Commands: standalone `cargo test -p yard-store --lib --no-run --locked`; whole split `cargo test --all-targets --no-run --locked`; unsplit cold and each paired side `cargo test -p yard --lib --no-run --locked`.
Cold cases clean only workspace package artifacts (yard, yard-store where present, yard-values and harness), not external dependencies.
Standalone feature closure was prepared before its cold case.
Linking is included.
The same `/usr/bin/time -v` rustc wrapper and descendant RSS sampler (0.5 s interval) are used throughout.
These are compile-only measurements, not suite runs.

All code, focused tests, all-target clippy and inventories were finished before timing.
Each pair has one slot, warms both unchanged sides before their edits and restores/warms afterward.
A comment is appended to `src/lib.rs` or store `events.rs`; all comments are removed.
Odd pairs run unsplit first, even pairs split first.
Every observation is retained despite shared-host load.
Loads below are 1/5/15-minute averages at each start; CPU is user/system seconds for every rustc compiled in that measured edit.

| Case / pair / side | Cargo wall s | Start load | rustc CPU user/system s | Sampled aggregate bytes |
|---|---:|---|---|---:|
| root 1 unsplit | 25.365 | 8.39/11.35/12.44 | yard 28.10/4.92 | 5922263040 |
| root 1 split | 17.548 | 6.06/10.24/12.00 | yard 15.10/3.66 | 4269731840 |
| root 2 unsplit | 55.660 | 16.51/11.66/11.65 | yard 53.31/14.36 | 5563465728 |
| root 2 split | 28.835 | 11.99/10.16/11.22 | yard 24.35/5.99 | 4279693312 |
| root 3 unsplit | 36.341 | 9.07/10.00/10.98 | yard 39.68/6.79 | 5896974336 |
| root 3 split | 22.254 | 8.20/9.63/10.79 | yard 18.54/4.23 | 4289675264 |
| root 4 unsplit | 35.707 | 13.49/10.94/10.76 | yard 40.78/6.89 | 5781147648 |
| root 4 split | 34.365 | 12.22/10.20/10.52 | yard 29.35/6.25 | 4289785856 |
| root 5 unsplit | 52.296 | 14.26/12.21/11.54 | yard 59.69/9.03 | 5850529792 |
| root 5 split | 23.447 | 14.42/12.90/11.85 | yard 19.59/4.98 | 4273504256 |
| store 1 unsplit | 60.025 | 13.32/11.49/11.38 | yard 66.59/10.62 | 5855559680 |
| store 1 split | 48.455 | 24.06/15.69/12.91 | yard_store 5.15/1.50; yard 33.16/8.08 | 4301922304 |
| store 2 unsplit | 35.458 | 6.66/3.94/6.26 | yard 44.71/6.51 | 5850157056 |
| store 2 split | 25.461 | 6.01/3.28/6.18 | yard_store 2.84/0.84; yard 17.52/4.20 | 4231024640 |
| store 3 unsplit | 34.538 | 10.01/9.95/8.54 | yard 39.16/6.74 | 5760380928 |
| store 3 split | 27.874 | 10.23/9.84/8.63 | yard_store 2.86/0.77; yard 21.34/4.39 | 4268679168 |
| store 4 unsplit | 53.644 | 8.28/11.50/10.76 | yard 59.45/10.92 | 5853888512 |
| store 4 split | 25.399 | 9.33/12.35/10.98 | yard_store 3.42/0.88; yard 18.01/4.59 | 4211294208 |
| store 5 unsplit | 33.367 | 14.03/12.44/11.45 | yard 35.86/6.53 | 5784408064 |
| store 5 split | 31.831 | 11.55/11.91/11.33 | yard_store 2.94/0.84; yard 24.02/5.61 | 4295725056 |

Root medians: 36.341 s unsplit, 23.447 s split, **0.645x** (limit 1.20x).
Store medians including dependent yard: 35.458 s unsplit, 27.874 s split, **0.786x** (limit 1.75x).
No external dependency recompiles in edit cases.

Standalone store test rustc: **2,036,617,216 bytes (1.897 GiB)**, below 3,000,000,000; rustc wall 56.84 s, Cargo 73.825 s.
Whole split cold peak: **6,740,951,040 bytes**, Cargo **193.055 s**, below 7 GB, so no concurrency cap is required.
Largest whole-build rustc is yard test, 6,158,061,568 bytes.
Unsplit cold yard test rustc is 7,885,295,616 bytes, Cargo 214.806 s.
The sampler can miss a short-lived process peak; its aggregate and time's per-process high-water marks are distinct metrics.
The cap applies to the split build, not the unsplit baseline.
All four current gates pass; ports still needs its own decision.
Earlier measurements remain history.

Cold records below give each rustc's kind, CPU user/system seconds, wall time and peak RSS bytes, including build scripts and every test target:

```text
r3-store-cold-prepared 73.825 2060468224
{'name': 'build_script_build', 'kind': 'other', 'user': '0.10', 'system': '0.12', 'wall': '0:00.37', 'rss': 95760384}
{'name': 'harness', 'kind': 'lib', 'user': '5.93', 'system': '0.65', 'wall': '0:04.04', 'rss': 302120960}
{'name': 'yard_values', 'kind': 'lib', 'user': '22.31', 'system': '1.60', 'wall': '0:16.24', 'rss': 801267712}
{'name': 'yard_store', 'kind': 'test', 'user': '83.51', 'system': '4.26', 'wall': '0:56.84', 'rss': 2036617216}
r3-whole-cold 193.055 6740951040
{'name': 'harness', 'kind': 'lib', 'user': '4.47', 'system': '0.50', 'wall': '0:02.52', 'rss': 295206912}
{'name': 'build_script_build', 'kind': 'other', 'user': '0.06', 'system': '0.10', 'wall': '0:00.11', 'rss': 99901440}
{'name': 'yard_values', 'kind': 'lib', 'user': '21.88', 'system': '1.57', 'wall': '0:13.93', 'rss': 818737152}
{'name': 'build_script_build', 'kind': 'other', 'user': '0.09', 'system': '0.11', 'wall': '0:00.14', 'rss': 104435712}
{'name': 'yard_values', 'kind': 'test', 'user': '28.08', 'system': '1.98', 'wall': '0:19.69', 'rss': 922361856}
{'name': 'harness', 'kind': 'test', 'user': '6.40', 'system': '0.74', 'wall': '0:04.36', 'rss': 324608000}
{'name': 'suite', 'kind': 'test', 'user': '4.06', 'system': '0.47', 'wall': '0:02.77', 'rss': 264871936}
{'name': 'canary_run', 'kind': 'test', 'user': '0.50', 'system': '0.20', 'wall': '0:00.37', 'rss': 166957056}
{'name': 'yard_store', 'kind': 'lib', 'user': '42.61', 'system': '2.28', 'wall': '0:29.02', 'rss': 1496055808}
{'name': 'yard_store', 'kind': 'test', 'user': '68.64', 'system': '3.65', 'wall': '0:42.41', 'rss': 2057969664}
{'name': 'yard', 'kind': 'lib', 'user': '129.77', 'system': '6.02', 'wall': '1:20.74', 'rss': 3344117760}
{'name': 'production_runtime', 'kind': 'test', 'user': '0.79', 'system': '0.48', 'wall': '0:00.47', 'rss': 389197824}
{'name': 'yard', 'kind': 'test', 'user': '248.87', 'system': '11.63', 'wall': '2:33.49', 'rss': 6158061568}
{'name': 'yard', 'kind': 'other', 'user': '2.38', 'system': '0.75', 'wall': '0:01.45', 'rss': 1014136832}
{'name': 'yard', 'kind': 'test', 'user': '1.42', 'system': '0.60', 'wall': '0:01.12', 'rss': 884424704}
{'name': 'lane_uid', 'kind': 'test', 'user': '2.16', 'system': '0.68', 'wall': '0:01.39', 'rss': 929415168}
{'name': 'app_store', 'kind': 'test', 'user': '0.35', 'system': '0.22', 'wall': '0:00.49', 'rss': 508952576}
{'name': 'suite', 'kind': 'test', 'user': '41.22', 'system': '2.84', 'wall': '0:23.44', 'rss': 1435557888}
{'name': 'yardd', 'kind': 'other', 'user': '2.13', 'system': '0.70', 'wall': '0:01.22', 'rss': 1081778176}
{'name': 'yardd', 'kind': 'test', 'user': '0.28', 'system': '0.20', 'wall': '0:00.40', 'rss': 510398464}
r3-unsplit-cold 214.806 7882280960
{'name': 'build_script_build', 'kind': 'other', 'user': '0.08', 'system': '0.11', 'wall': '0:00.11', 'rss': 105623552}
{'name': 'yard_values', 'kind': 'lib', 'user': '13.48', 'system': '1.11', 'wall': '0:08.54', 'rss': 848613376}
{'name': 'harness', 'kind': 'lib', 'user': '3.70', 'system': '0.43', 'wall': '0:02.02', 'rss': 303312896}
{'name': 'yard', 'kind': 'test', 'user': '327.60', 'system': '16.36', 'wall': '3:24.95', 'rss': 7885295616}
```


## Gate evidence at split e8313f201 against main 44f184e5f (F-9777)

D-3057-9 retains these pairs across later merges of main; repeat only for this ticket's changes to the crate boundary, dependencies, features or build profile.
A cold whole-build sample after the final code fix checks the close memory gate.

Measured on the box, Linux x86_64, 31 December 2026.
Split source is `e8313f201897f2cf256453a1dd743b067746cbc2` plus the F-9775 release-path fix and F-9776/F-9778 documentation fixes.
Unsplit source is an archive of main `44f184e5f3f9aafe1232020037ba407a699937e8` at that comparison.
Compiler: rustc 1.99.1 (58cf8f9c3 2026-10-13), target `x86_64-unknown-linux-gnu`, unchanged test/dev profiles, default Cargo jobs, locked dependencies, CARGO_INCREMENTAL=1, no requested features; workspace feature unification applies to the whole build.
Each side has its own private target with external dependencies prepared.
All compilations used slots launched from the worktree, changing directory inside for the archive.

Commands: standalone `cargo test -p yard-store --lib --no-run --locked`; whole split `cargo test --all-targets --no-run --locked`; unsplit cold and both paired sides `cargo test -p yard --lib --no-run --locked`.
Cold runs clean only workspace packages yard, yard-store where present, yard-values and harness.
Standalone feature closure was prepared first.
Linking is included; no external dependency recompiles in paired edits.
The same `/usr/bin/time -v` wrapper records every rustc; descendant aggregate RSS is sampled every 0.5 seconds.
Aggregate samples and per-process high-water RSS are distinct: a sample can miss a short-lived process peak.

Release tests (all 11), their negative control, compiled inventory comparison and repository scans finished before timing.
No Rust or Cargo file changed.
Each pair has one slot, warming each unchanged side before its appended comment and restoring/warming afterward.
Root edits append to `src/lib.rs`; store edits append to `src/store/events.rs` in unsplit and `store/src/store/events.rs` in split.
All probe comments were removed.
Odd pairs run unsplit first; even pairs split first.
All observations are retained.
Store pair 4 unsplit includes a Cargo package-cache lock wait; it is not excluded.
Loads are 1/5/15-minute averages; CPU is user/system seconds for every rustc compiled in that measured edit.

| Case / pair / side | Cargo wall s | Start load | rustc CPU user/system s | Sampled aggregate bytes |
|---|---:|---|---|---:|
| root 1 unsplit | 33.125 | 10.49/12.11/13.48 | yard 37.96/6.11 | 5925085184 |
| root 1 split | 19.944 | 8.53/11.26/13.10 | yard 17.03/3.97 | 4421844992 |
| root 2 unsplit | 28.580 | 6.51/10.16/12.58 | yard 32.80/4.51 | 5835665408 |
| root 2 split | 14.238 | 8.23/10.77/12.84 | yard 12.90/2.72 | 4239245312 |
| root 3 unsplit | 25.099 | 5.38/9.17/12.08 | yard 30.10/4.46 | 5798342656 |
| root 3 split | 17.379 | 5.92/8.68/11.76 | yard 15.08/3.24 | 4375961600 |
| root 4 unsplit | 20.849 | 3.43/7.39/11.08 | yard 25.42/3.69 | 5819752448 |
| root 4 split | 13.709 | 4.36/7.96/11.38 | yard 12.39/2.84 | 4252446720 |
| root 5 unsplit | 23.535 | 3.27/6.62/10.59 | yard 28.79/4.21 | 5924704256 |
| root 5 split | 15.260 | 4.06/6.29/10.27 | yard 14.26/3.08 | 4281311232 |
| store 1 unsplit | 21.886 | 3.91/5.95/9.96 | yard 25.87/3.91 | 5761073152 |
| store 1 split | 18.359 | 3.34/5.54/9.65 | yard_store 1.59/0.48; yard 14.87/3.30 | 4399783936 |
| store 2 unsplit | 27.836 | 4.92/5.47/9.26 | yard 31.71/5.11 | 5898031104 |
| store 2 split | 17.326 | 4.27/5.44/9.40 | yard_store 1.63/0.39; yard 14.26/2.95 | 4216922112 |
| store 3 unsplit | 20.894 | 4.42/5.29/8.96 | yard 25.16/3.76 | 5785206784 |
| store 3 split | 19.986 | 4.55/5.15/8.74 | yard_store 1.67/0.44; yard 16.11/3.81 | 4315983872 |
| store 4 unsplit | 30.724 | 5.33/5.23/8.43 | yard 37.60/5.36 | 5888516096 |
| store 4 split | 19.997 | 4.90/5.15/8.55 | yard_store 1.87/0.48; yard 16.57/3.58 | 4251197440 |
| store 5 unsplit | 32.213 | 7.64/5.91/8.43 | yard 38.83/5.56 | 5860384768 |
| store 5 split | 18.892 | 8.80/6.62/8.50 | yard_store 1.84/0.48; yard 15.30/3.52 | 4416372736 |

Root medians: 25.099 s unsplit, 15.260 s split, **0.608x** (limit 1.20x).
Store medians including dependent yard: 27.836 s unsplit, 18.892 s split, **0.679x** (limit 1.75x).
Standalone store test rustc peaks at **2,199,965,696 bytes (2.049 GiB)**, below 3,000,000,000; rustc wall 41.99 s, Cargo 54.568 s.
Whole split cold sampled peak is **6,788,411,392 bytes**, Cargo **195.984 s**, below 7 GB; no concurrency cap is required.
Largest whole-build rustc is yard test at 6,303,866,880 bytes.
Unsplit cold yard test rustc peaks at 7,981,768,704 bytes, Cargo 213.221 s.
The cap applies to the split build, not its unsplit baseline.
All four gates pass.
Ports still needs its own decision.
Earlier measurements remain history.

Cold records: label / Cargo wall seconds / sampled aggregate bytes, then each rustc's kind, CPU user/system seconds, wall time and peak RSS bytes:

```text
r4-store-cold-prepared 54.568 2153324544
{'name': 'build_script_build', 'kind': 'other', 'user': '0.08', 'system': '0.11', 'wall': '0:00.13', 'rss': 101089280}
{'name': 'yard_values', 'kind': 'lib', 'user': '19.57', 'system': '1.44', 'wall': '0:11.99', 'rss': 853803008}
{'name': 'harness', 'kind': 'lib', 'user': '4.92', 'system': '0.53', 'wall': '0:02.78', 'rss': 307179520}
{'name': 'yard_store', 'kind': 'test', 'user': '68.94', 'system': '3.85', 'wall': '0:41.99', 'rss': 2199965696}
r4-whole-cold 195.984 6788411392
{'name': 'harness', 'kind': 'lib', 'user': '5.16', 'system': '0.59', 'wall': '0:02.91', 'rss': 297619456}
{'name': 'build_script_build', 'kind': 'other', 'user': '0.06', 'system': '0.11', 'wall': '0:00.13', 'rss': 100450304}
{'name': 'yard_values', 'kind': 'lib', 'user': '22.30', 'system': '1.58', 'wall': '0:16.51', 'rss': 839876608}
{'name': 'build_script_build', 'kind': 'other', 'user': '0.08', 'system': '0.12', 'wall': '0:00.14', 'rss': 104456192}
{'name': 'yard_values', 'kind': 'test', 'user': '21.40', 'system': '1.60', 'wall': '0:14.65', 'rss': 895242240}
{'name': 'harness', 'kind': 'test', 'user': '6.85', 'system': '0.76', 'wall': '0:04.83', 'rss': 322674688}
{'name': 'canary_run', 'kind': 'test', 'user': '0.48', 'system': '0.21', 'wall': '0:00.35', 'rss': 167628800}
{'name': 'suite', 'kind': 'test', 'user': '3.85', 'system': '0.52', 'wall': '0:02.73', 'rss': 264933376}
{'name': 'yard_store', 'kind': 'lib', 'user': '46.51', 'system': '2.55', 'wall': '0:29.30', 'rss': 1517592576}
{'name': 'yard_store', 'kind': 'test', 'user': '71.82', 'system': '3.66', 'wall': '0:46.01', 'rss': 2209951744}
{'name': 'yard', 'kind': 'lib', 'user': '124.55', 'system': '6.40', 'wall': '1:17.01', 'rss': 3318091776}
{'name': 'production_runtime', 'kind': 'test', 'user': '0.85', 'system': '0.43', 'wall': '0:00.56', 'rss': 396152832}
{'name': 'yard', 'kind': 'test', 'user': '252.86', 'system': '13.24', 'wall': '2:32.36', 'rss': 6303866880}
{'name': 'suite', 'kind': 'test', 'user': '43.80', 'system': '2.96', 'wall': '0:25.72', 'rss': 1454964736}
{'name': 'lane_uid', 'kind': 'test', 'user': '2.34', 'system': '0.78', 'wall': '0:01.91', 'rss': 956137472}
{'name': 'yardd', 'kind': 'other', 'user': '2.33', 'system': '0.78', 'wall': '0:01.64', 'rss': 1106202624}
{'name': 'yardd', 'kind': 'test', 'user': '0.44', 'system': '0.35', 'wall': '0:01.03', 'rss': 474476544}
{'name': 'app_store', 'kind': 'test', 'user': '0.47', 'system': '0.27', 'wall': '0:01.01', 'rss': 474427392}
{'name': 'yard', 'kind': 'test', 'user': '1.47', 'system': '0.62', 'wall': '0:01.37', 'rss': 891756544}
{'name': 'yard', 'kind': 'other', 'user': '2.52', 'system': '0.71', 'wall': '0:01.78', 'rss': 1039749120}
r4-unsplit-cold 213.221 7985336320
{'name': 'build_script_build', 'kind': 'other', 'user': '0.11', 'system': '0.11', 'wall': '0:00.15', 'rss': 105992192}
{'name': 'yard_values', 'kind': 'lib', 'user': '14.59', 'system': '0.97', 'wall': '0:09.37', 'rss': 818941952}
{'name': 'harness', 'kind': 'lib', 'user': '4.13', 'system': '0.45', 'wall': '0:02.28', 'rss': 300072960}
{'name': 'yard', 'kind': 'test', 'user': '317.28', 'system': '15.30', 'wall': '3:23.32', 'rss': 7981768704}
```

## Final cold split sample after F-9789 (D-3057-9)

Source: `3d29a6a4780dbe696a9a7bb0f153d5aef60eed56` plus the F-9789 source-inclusion fix and regressions, 31 December 2026, same Linux x86_64 box and rustc 1.99.1 (58cf8f9c3).
The finished code passed focused tests, all-target clippy, formatting and repository scans before this sample.
No dependencies, features, crate boundary or build profile changed; the paired gate evidence at `e8313f201` against `44f184e5f` therefore stands under D-3057-9.

Command in one build slot: `cargo test --all-targets --no-run --locked`, with `CARGO_INCREMENTAL=1`, default Cargo jobs and unchanged profiles.
External dependencies were prepared in a private target; `cargo clean -p yard -p yard-store -p yard-values -p harness` then removed workspace outputs only.
The same rustc `/usr/bin/time -v` wrapper and descendant-RSS sampler (0.5 s) recorded case `f9789-whole-cold`.
Linking is included; tests are compiled, not executed.
Cargo succeeded in **122.723 s**; aggregate peak was **6,757,351,424 bytes (6.757 GB)**, below **7,000,000,000 bytes**.
No concurrency cap is needed.
Largest process: yard library test rustc, **6,402,486,272 bytes**, 165.61 user / 7.65 system CPU seconds.
Store test rustc was **2,252,554,240 bytes**, 50.88 user / 2.88 system CPU seconds, also below its 3 GB gate.

Per-rustc CPU seconds and peak bytes (build scripts listed separately):

| Target | User s | System s | Peak bytes |
|---|---:|---:|---:|
| harness lib | 3.12 | 0.39 | 312631296 |
| store build script | 0.05 | 0.07 | 101363712 |
| yard-values lib | 11.35 | 0.83 | 839307264 |
| yard build script | 0.04 | 0.08 | 105017344 |
| yard-values test | 13.55 | 1.02 | 943017984 |
| harness test | 3.60 | 0.50 | 323620864 |
| canary_run test | 0.40 | 0.16 | 164978688 |
| harness suite | 2.32 | 0.38 | 270864384 |
| yard-store lib | 26.87 | 1.50 | 1556217856 |
| yard-store test | 50.88 | 2.88 | 2252554240 |
| yard lib | 87.46 | 3.89 | 3386150912 |
| yard lib test | 165.61 | 7.65 | 6402486272 |
| production_runtime | 0.58 | 0.34 | 396349440 |
| lane_uid | 2.13 | 0.72 | 956616704 |
| yardd binary | 1.94 | 0.69 | 1108103168 |
| yardd test | 0.24 | 0.15 | 511623168 |
| yard suite | 32.43 | 2.09 | 1455480832 |
| yard binary | 2.20 | 0.75 | 1044021248 |
| yard binary test | 1.31 | 0.68 | 896258048 |
| app_store test | 0.24 | 0.17 | 512380928 |
