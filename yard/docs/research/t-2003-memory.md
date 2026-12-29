# t-2003: Linux memory diagnosis

Status: D-2003-3 approves shipping the bounded completion fix and fixture,
with no allocator change and no further workload required first. **The live
excess has not been reproduced, and this PR is not shown to cure it.**
No allocator policy, trim location, alert rule or memory limit changes here.

## What ran

The branch contains t-1989's hot-read index (`bb35e3c33`, migration
`202612251120_hot_reads.sql`). The existing `tests/yardd_memory.rs` harness
was extended, not replaced. It starts the real `yardd`, opens its real SQLite
store, waits for its startup backup, and exercises:

- 13,300 posts, 2,800 decisions, 31,700 jobs, 153,000 ticket events,
  592,000 session events and 16,400 session runs;
- 22 running model jobs, represented by null job states and live handles;
- the actual dispatcher and deliverer, running every two seconds;
- a fake lane worker over the actual worker listener, registering the 22
  jobs, sending capacity and heartbeats, and answering messages and token
  queries; **44 decisions were delivered** in each combined comparison;
- 16 concurrent console clients making 24 reads each, over tickets, system,
  inbox and topics, followed by eight one-second samples without clients.

Each stage prints `RssAnon`, `VmHWM`, thread count and anonymous smaps regions
of at least 1 MiB. These are process measurements, not a sum of Rust object
sizes. A temporary two-second `mallinfo2` sampler and periodic `malloc_info`
dump supplied allocator figures. **That instrumentation was removed.**

Run from `yard/`, inside a build slot:

```sh
cargo test --test suite service::remote_lane:: -- --nocapture
cargo test --test suite yardd_memory:: -- --nocapture
```

Those same commands produced the before and after measurements below. The
before run temporarily restored `remote.rs` exactly to `80120cf07`; the
expanded workload and diagnostic printouts were otherwise unchanged. The
retention test is expected to fail before the fix, so its failure must not
prevent the second command running. The final run passes both commands.

## Before and after (KiB, Linux, 2026-12-27)

| Process/load | Before now | Before peak | After now | After peak |
|---|---:|---:|---:|---:|
| Result-retention test process | 169,396 | 233,324 | 12,860 | 65,872 |
| Real yardd, combined workload after clients stop | 36,460 | 214,976 | 34,936 | 211,336 |

The retention test delivers 8,192 review results with about 18 KiB of finding
text each. Its anonymous growth was **165,556 KiB before**, failing its
64 MiB regression ceiling, and **8,892 KiB after**, passing. The ceiling is
less than half the service's 150 MiB own-memory limit, leaving most of that
allowance for the store and live requests; it is not a measured allocation
of the live service's budget. These process readings include the other tests
in that file, so neither growth nor peak is an exact measurement of the map.
The file took 0.28 seconds before and 0.20 seconds after on this host; this is
not a controlled CPU benchmark.

The combined fixture was already inside both limits before the change. Its
after figures are **34 MiB now and 206 MiB peak**. This is a startup workload
lasting about a minute, **not an hour-long production observation**. In
particular it does not explain the live 243–474 MiB readings or 584 MiB peak.

## In use versus freed

The temporary allocator instrumentation gave the following separate runs,
before the final metadata-only refinement. The fake worker sent no full
`finished` results in those runs, so neither cache variant retained result
bodies there.
Numbers below are MiB, rounded, except the allocator columns, which are
bytes from a late low-allocation sample. All used the same SQL seed.

| Load / allocator | RssAnon at final sample | VmHWM | In use (`uordblks`) | Freed (`fordblks`) |
|---|---:|---:|---:|---:|
| Combined, normal arenas | 35 | 216 | 7,475,648 | 79,728,192 |
| Combined, `MALLOC_ARENA_MAX=2` | 64 | 221 | 6,828,240 | 196,316,976 |
| No concurrent console burst, four warm-up reads | 48 | 211 | 8,245,136 | 75,325,552 |
| Dispatcher/deliverer and console, no connected worker | 66 | 230 | 6,294,992 | 66,691,632 |
| No configured repo and no worker, with console | 61 | 225 | 6,230,464 | 52,182,592 |

Allocator samples and process samples were not atomic. `arena` and
`fordblks` describe allocator address space, **not resident pages**; adding
freed bytes to RssAnon would double-count pages, many already returned by
`malloc_trim`. The combined normal-arena run ended around 87 MB of allocator
arena space, with only about 7.5 MB in use, and roughly 35 MiB resident
anonymous memory. Its dump contained 28 arenas. The two-arena run confirmed
two arenas, but retained more resident memory and had no smaller peak.
**There is no evidence here for limiting arenas to two.**

The samples also separate some sources of the temporary allocations:

- The combined run was about 12 MiB at listen, then 51 MiB with dispatcher,
  deliverer and worker running before the console burst. After the burst it
  was about 18 MiB, then about 33 MiB while those threads continued.
- Without the concurrent burst, delivering the initial decisions briefly
  raised a sample to 126 MiB with 24 threads; it fell to about 48 MiB and ten
  threads. Delivery really ran: the worker counted 44 messages. Per-job
  delivery threads are therefore a transient source in this seed, not a
  demonstrated retained-result leak.
- Dispatcher logs report the existing 16 MiB pass-history bound and three
  histories that did not fit it. No new dispatcher or store reads were added.
- Removing the worker did not remove the residual free arena space: the
  dispatcher/deliverer and console runs also reached 28 arenas. Arena count
  alone is not evidence that worker-link owns the excess.

**UNVERIFIED:** individual allocator heap numbers have not been mapped to
specific thread stacks or allocation call sites. These stage comparisons
identify participating loads, not a full allocation profile. The fake worker
is one connection, not a reproduction of every live worker and job's traffic.

## The bounded result fix

A connection retains at most 128 completion snapshots within an 8 MiB
conservative accounting budget. Keys over 4 KiB and snapshots over the
budget are not retained. Accounting traverses fields and collection entries,
charging 256 bytes per serialized node plus string lengths, without encoding
or scanning string bodies. This bounds cloned results and their keys while
leaving most of the 150 MiB allowance for other work. Old results fall back
to the worker for waits, results, sends and tokens. Recent non-review results
preserve the original output, file lengths and manifest, so copying a file
that disappeared or was truncated still uses the advertised snapshot. Review
receipts always query the worker. A generation change wakes uncached waits;
a disconnect during that query returns no completion rather than failing work.

The earlier before/after figures above measured the metadata-only variant.
Review found that variant lost the original file-copy snapshot. The corrected
bounded snapshot cache avoids the initial wire-size cache's string encoding
pass (which took about nine seconds in the test file). Its five remote-lane
tests took 0.25 seconds, retaining 25,776 KiB of anonymous growth with a
96,708 KiB process peak. These are test-process figures, not a claim that the
live service's excess has been cured. No allocator policy or trim point changed.

The remote tests cover memory growth, retrieval after eviction, oversized
completion keys and disconnect during fallback. Existing worker result-copy
tests cover vanished and truncated files. The daemon fixture waits for observed
delivery with a deadline rather than sleeping a fixed eight seconds. No tests
were deleted, skipped or weakened. Limits remain 150 and 300 MiB.

## Coverage limits and the decision to ship

- Code-host main-run reads cannot complete in this hermetic fixture. The
  daemon logs `reading finished main run of example/widgets: github: the
  key for the agents App: cannot read the key file`, and the analogous
  `reading main` error. No GitHub sign-in or artifact download was attempted.
  The rest of the workload was measured despite these failures.
- An early fake worker returned null for its slot-directory query. That was
  corrected to an empty sequence; the final before/after runs do not have
  the `invalid type: null, expected a sequence` error.
- Bodies are synthetic text with varied, bounded lengths. Tickets and
  session events are spread round-robin. The counts are the requested ones;
  live skew, body-size percentiles, burst timing, allocator thread histories
  and code-host responses are not known. The SQL does not copy private data.
- The no-repo mode still runs the dispatcher and deliverer: it is not a
  thread-disabled experiment. The no-console switch now omits warm-ups as
  well as the burst; the allocator run in the table preceded that refinement
  and included four warm-up reads, as labelled.
- Slot requests that timed out were retried. They supply no memory evidence.
- No hour-after-deploy reading was taken; that belongs to yard's role.

Both local limits are met without an allocator change. D-2003-3 directs
shipping the bounded completion fix and fixture because unbounded retained
results are a real defect, proved by the failing regression test. It does
not require another workload before shipping, and the expected missing App
key in the lane is not pursued.

The role's later live readings on 2026-12-27, about 10:45 am to 12:45 pm
Pacific, were 283–394 MB now and 558 MB peak, still far above the fixture.
**This PR is not shown to cure that live excess.** Yard's role will read the
live figure an hour after deploy under commitment C-602. If it is still over
the limit, a new bug starts by measuring in-use against freed memory in the
live service. The measurements here do not establish unchanged service CPU
under every production workload.
