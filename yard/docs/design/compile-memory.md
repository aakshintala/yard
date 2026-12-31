# What Yard's library tests cost to compile (t-2576)

Compiling `rustc --crate-name yard --test` peaks near 7 GiB, so a few such builds reach the lane user's memory limit.
The aim is under 3 GB, without a one-line rebuild becoming more than 20% slower.
No setting reaches it.
A split is proposed, but not yet measured.
t-2932 delivered the permitted [reference-by-reference cut design and pieces](store-crate.md), not an extraction: store's upward dependency work does not fit one reviewable change.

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
| Store crate after extraction | Not measured; crate not built | Not applicable | Not measured |
| Remaining yard library after extraction | Not measured; crate not built | Not measured | Not measured, including dependent rebuilds |

The design fallback at `80a0b52d2` makes no before/after saving claim.
No compilation was run for this docs-only dependency audit.
Configured opening, effective-settings caching, pipeline interpretation, live token masking and cross-layer tests need separate cuts before the crate move; see [store-crate.md](store-crate.md) for each reference, its destination and five proposed pieces.
Its measurement protocol requires a same-host unsplit baseline, store and remaining-library peaks, and combined one-line rebuilds for both library and store edits.
The historical Linux figures cannot serve as a same-host baseline for an experiment on the Mac.

Between the two supplied December measurements, the peak grew by about 0.5 GiB.
`yard/src` gained about 35,000 net lines over 208 commits in that time, and no merge added more than 1,500, so this is steady growth and not one merge (inferred from line counts; merges were not compiled one by one).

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
   Then extract and measure store and the remaining library, cold and after a library edit and a store edit.
   Retain the move only if store's tests compile below 3 GB and no one-line path is more than 20% slower than its same-host baseline.
2. **Ports is not worth an extraction ticket yet:** first require the measured store experiment to pass those limits and identify the remaining memory bottleneck.
   Its estimated peak alone is not a reason.
   If justified, audit and cut ports' upward closure before extraction, then reassess conductor.
3. Cut the top: `service` and `cli` use each other today.

UNVERIFIED: every estimated peak above.
No split was built, so its gain is not measured; the only measured figure is that taking all tests out lowers the peak from 6.93 to 4.07 GiB.
Also UNVERIFIED: the rebuild limit.
A line changed in `store` would rebuild every crate above it, which may be slower than today.

Until the split lands, the ways to stop the kills are fewer builds at once or a higher memory limit.
