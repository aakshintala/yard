# What Yard's library tests cost to compile (t-2576)

Compiling `rustc --crate-name yard --test` peaks near 7 GiB, so a few such builds reach the lane user's memory limit. No compiler setting reaches the under-3-GB aim. The store extraction is now partially tested and measured: store fits below 3 GB, but repeated rebuilds miss the amended t-3057 limits below. The branch remains unfinished, awaiting yard's role's decision.

## Before and after

Linux, `/usr/bin/time -v` peak of the largest process, dependencies already built, one run each on a shared host, so times vary with load. "Cold" builds `yard` from nothing; "one line" rebuilds after appending a comment to `src/lib.rs`. No setting was changed, so "after" is the same as main.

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
| Remaining yard / whole workspace, latest t-3057 split | Largest yard test rustc 5.735 GiB; whole build 150.551 s and aggregate peak 6.565 GB | 20.344 / 26.073 s; both miss 1.20x | 24.222 / 41.583 s, median 2.000x; misses amended 1.75x |

The design fallback at `80a0b52d2` makes no before/after saving claim. No
compilation was run for this docs-only dependency audit. Configured opening,
effective-settings caching, pipeline interpretation, live token masking and
cross-layer tests need separate cuts before the crate move; see
[store-crate.md](store-crate.md) for each reference, its destination and five
proposed pieces. Its measurement protocol requires a same-host unsplit
baseline, store and remaining-library peaks, and combined one-line rebuilds
for both library and store edits. The historical Linux figures cannot serve
as a same-host baseline for an experiment on the Mac.

Between the two supplied December measurements, the peak grew by about 0.5 GiB. `yard/src` gained about 35,000 net lines over 208 commits in that time, and no merge added more than 1,500, so this is steady growth and not one merge (inferred from line counts; merges were not compiled one by one).

## Unsplit baseline and extraction measurement stop (t-3057)

Measured on 30 December 2026 on the box (Linux x86_64), source commit
`500968c864701d65c01f4a05b99da03e1436b45c`, before moving storage.
Compiler: `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, LLVM 23.1.1,
target `x86_64-unknown-linux-gnu`. Cargo's test/dev profile is unchanged:
workspace opt-level 0 and line tables, dependency overrides from Cargo.toml,
`CARGO_INCREMENTAL=1`, no requested features, locked dependency resolution
including dev-dependencies. Cargo parallelism is its default (24 affinity
CPUs, no explicit jobs cap); test threads are 4, though no tests execute in
the timed command.

Every compile ran through `yard slot run --`, with a job-local target and
`RUSTC_WRAPPER` invoking `/usr/bin/time -v` separately for each rustc process.
The command inside the slot was
`cargo test -p yard --lib --no-run --locked`. External dependencies were
prepared once; workspace artifacts for yard, yard-values and harness were
then cleaned in that private target before the cold case. Linking is
included; external dependency compilation is excluded. The cold case
includes workspace dependencies. Each one-line case appends one comment,
in `src/lib.rs` or `src/store/events.rs`; each comment is restored and the
unchanged build warmed before the next observation. The target stays warm
between edits. Slot waiting is excluded. No compiler setting was changed.

| Unsplit case | Largest rustc RSS, bytes (GiB) | That rustc wall, s | Cargo path wall, s | Sampled whole-path peak, bytes |
|---|---|---|---|---|
| Cold library tests | 7,785,607,168 (7.251) | 92.68 | 96.657 | 7,771,848,704 |
| Library comment, observation 1 | 5,350,461,440 (4.983) | 14.43 | 14.726 | 5,364,879,360 |
| Library comment, observation 2 | 5,286,342,656 (4.923) | 14.12 | 14.673 | 5,163,233,280 |
| Store comment, observation 1 | 5,717,794,816 (5.325) | 16.16 | 16.707 | 5,647,888,384 |
| Store comment, observation 2 | 5,708,410,880 (5.316) | 15.92 | 16.194 | 5,708,410,880 |

All largest rustc records above are `--crate-name yard --test`.
Cargo-path wall includes the measurement launch/poll overhead (up to 0.5 s).
Whole-path RSS is the sum of Cargo and its descendants' resident pages from
`/proc`, sampled every 0.5 seconds; it can double-count shared pages and
miss a short per-process peak, so it is not interchangeable with time's
per-process high-water RSS. These are library-test compile measurements,
**not** the final whole-workspace-with-tests peak required after extraction.
The repeated edit observations expose some shared-host noise; there is no
paired split comparison or savings claim. The compiled unsplit yard library
lists 7,351 tests; tests were listed, not executed.

D-3057-1 permits yard-owned Config extension traits; D-3057-3 supplies
access-only repo names as plain opening data and moves daemon-version
assembly to yard. Both standalone store and yard library test executables
now compile. This is still an unfinished extraction, not a merge candidate.

### First split measurements and original gate (superseded by D-3057-4 below)

Measured on the same box, compiler, target and unchanged profile as above,
source HEAD `500968c864701d65c01f4a05b99da03e1436b45c` plus the uncommitted
t-3057 extraction. `CARGO_INCREMENTAL=1`, default Cargo parallelism, no
explicit requested features; yard's dev-dependency enables store's
`test-support` feature. Every compile ran through `yard slot run -- env
CARGO_TARGET_DIR=<job-local-target> CARGO_INCREMENTAL=1
RUSTC_WRAPPER=<per-process-time-wrapper> python3 <sampler> <label> <command>`.
The wrapper and 0.5-second descendant-RSS sampler are the same as baseline.
Commands in the table include linking, exclude test execution and slot wait.
The fresh split target prepared external dependencies once before cleaning
only yard-store, yard-values and harness artifacts for store's cold case.

| Split case / command | Largest rustc RSS, bytes (GiB) | That rustc wall, s | Cargo path wall, s | Sampled whole-path peak, bytes |
|---|---|---|---|---|
| Store cold: `cargo test -p yard-store --lib --no-run --locked` | 2,089,349,120 (1.946), yard_store test | 18.26 | 22.315 | 2,140,700,672 |
| Yard preparation: `cargo test -p yard --lib --no-run --locked` | 6,170,624,000 (5.747), yard test | 77.09 | 161.695 | 6,207,963,136 |
| Appended root comment: `cargo test -p yard --lib --no-run --locked` | 4,254,121,984 (3.962), yard test | 13.13 | 13.714 | 4,311,539,712 |
| Appended store comment, including dependant: same yard command | 4,235,915,264 (3.945), yard test | 22.31 | 27.138 | 4,182,716,416 |

Yard preparation includes newly needed external dependencies and is **not**
a dependency-prepared cold yard comparison. Store's independent compile
passes the 3,000,000,000-byte gate. The root edit is 0.931x unsplit's first
14.726-second observation. **The store edit misses the gate:** 27.138 /
16.707 = **1.624x**, above 1.20x (20.0484 seconds). It also exceeds the second
unsplit observation's 19.4328-second allowance. Storage's library rustc
accounts for 4.08 seconds (842,948,608-byte peak), followed by yard's test
rustc at 22.31 seconds (20.37 user CPU seconds, 4.28 system CPU seconds).
These two compiles account for almost all the Cargo path; no additional
external dependency was compiled on the edit. The remaining bottleneck is
rebuilding the dependent yard test crate, not compiling store alone.

An exploratory root insertion took 61.924 seconds and 7,081,672,704 bytes
in yard's test rustc. It shifted source spans unlike the baseline's appended
comment and is excluded from the paired gate. Restoring that insertion took
64.34 rustc seconds; restoring the later appended comment took 24.07 rustc
seconds. Shared-host noise and incremental invalidation remain material;
these are observations, not a diagnosis of which compiler phase regressed.
Both measurement comments were removed.

Per the original ticket this first result stopped for yard's role. D-3057-4
accepted that 1.624x result for memory saved and authorized completion with
a revised **1.75x median store-edit** limit; yard-root stays **1.20x** and
store tests stay below **3,000,000,000 bytes**. The repeated measurements
below supersede the first observation for the current gate. Ports still
needs its own decision; undo is reverting the PR.

### Repeated amended-gate measurements (t-3057, D-3057-4)

Same box, compiler, target, profile, default Cargo jobs and sampler as the
saved unsplit baseline above. Source: `6c56c79a2` (main merged into the
saved extraction) plus uncommitted extraction follow-ups, on 30 December
2026. The commands still run inside `yard slot run`, using a private target,
`CARGO_INCREMENTAL=1` and the per-process `/usr/bin/time -v` wrapper.
External dependencies were prepared by the full all-targets compile;
`cargo clean -p yard -p yard-store -p yard-values -p harness` removed only
workspace artifacts before each cold case. Test execution and slot wait
are excluded; linking and workspace dependencies are included. RSS sampling
sums Cargo's descendants every 0.5 seconds, as for baseline.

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

Append observations modify `src/lib.rs` or `store/src/store/events.rs` by one
comment at the end; each is removed and the unchanged build warmed before
the next. Top insertion uses one comment before the first line, then the
same restore/warm protocol. Every temporary comment was removed. The
store-only case follows a yard build and changes feature resolution back
to store alone: it includes workspace yard-values (7.20 s) and harness
(1.80 s), not only the test rustc. It is report-only, not a gate comparison.

**The amended gates are missed.** Root observations are 1.382x and 1.777x
the corresponding saved 14.726 / 14.673 seconds, both above 1.20x.
Store's median is 32.9025 seconds versus the unsplit 16.4505: **2.000x**,
above 1.75x. Its allowed median would be 28.788375 seconds. Store library
rustc takes 2.59 / 4.64 seconds, peaking at 847,151,104 / 823,709,696 bytes;
yard's dependent test rustc takes 21.17 / 36.22. No external dependency
recompiled in the combined edit observations. Time remains concentrated
in yard's test rebuild. Variation is substantial; no cause of shared-host
noise or compiler-phase regression has been established.

Store's own cold test rustc passes the 3 GB limit. The complete cold
workspace-with-tests sample is below 7 GB, so that run requires no crate
cap; no profile or Cargo parallelism was changed. The report-only root
insertion exceeds 7 GB even in one rustc; it is not a cold whole-build cap
measurement or an edit-time gate. No unsplit insertion pair was measured:
the renewed gate miss stops further implementation/measurement under
D-3057-4. No capped-build result is claimed.

Before that stop, 1,437 standalone store tests and 415 focused yard tests
passed, including all 44 store integration tests. All-target clippy passed
before the latest discovery/build-fixture edits, and the full workspace's
compiled test list includes yard-store. The complete identity map/filter
audit, unsplit insertion pair, remaining focused tests and final lint are
unfinished. No test or assertion was intentionally removed or weakened;
the branch is not ready to merge.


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

The test compile passes 3 GiB before any code is generated, so debug information, codegen units and incremental settings cannot bring it under. `cargo check` of the test library alone peaks at 5.07 GiB (89 s). Even with every test moved out, the plain library is over the limit.

## Proposed split

Main has about 256,000 lines of library code and 280,000 of tests. The two measured sizes give about 1.4 GiB plus 10.5 MiB per 1,000 lines. By that estimate a crate, with its tests, stays under 3 GB up to about 130,000 lines.

The obstacle: 25 top-level modules, nearly all of the code, depend on one another in one cycle. A crate cannot be cut from it until the upward references are gone. The largest case is `store`, which should be near the bottom but names `conductor` (47 times), `ports` (43), `dispatcher` (42) and `config` (31). These are counts of `crate::` paths outside test files and inline test modules.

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

1. Cut store's upward references in the separately reviewable pieces in [store-crate.md](store-crate.md), including test-only and build-time dependencies. Then extract and measure store and remaining yard cold and after one-line edits. D-3057-4 accepts the first 1.624x store-edit result for memory saved (cold yard test rustc 7.251 to 5.747 GiB, store edit 5.325 to 3.945 GiB at about ten seconds' cost), because memory limits concurrent builds and no other cut is known to avoid dependent yard test recompilation. Store tests must stay below 3 GB; yard-root edits stay within 1.20x; the median of at least two store edits, dependent yard included, must stay within 1.75x its same-host unsplit median. The repeats above miss both edit limits, so stop for yard's role rather than silently relaxing them. The full cold workspace sample is 6.565 GB; top-insert and store-only probes are report-only. Ports still needs its own decision. Undo: revert the PR.
2. **Ports is not worth an extraction ticket yet:** first require the measured store experiment to pass those limits and identify the remaining memory bottleneck. Its estimated peak alone is not a reason. If justified, audit and cut ports' upward closure before extraction, then reassess conductor.
3. Cut the top: `service` and `cli` use each other today.

UNVERIFIED: every estimated peak above. No split was built, so its gain is not measured; the only measured figure is that taking all tests out lowers the peak from 6.93 to 4.07 GiB. Also UNVERIFIED: the rebuild limit. A line changed in `store` would rebuild every crate above it, which may be slower than today.

Until the split lands, the ways to stop the kills are fewer builds at once or a higher memory limit.
