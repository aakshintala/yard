# yardd memory under a larger active queue (t-2752)

## Evidence and reproduction

The supplied live evidence is anonymous memory of yardd itself: 361 MB
RssAnon, 29 MB RssFile, 56 MB swap, 586 MB VmHWM and 87 threads. It is not
an attribution to children or file pages. The job cannot sample the live
service. The previous fixture's 36 MiB settled / 261 MiB peak did not
reproduce that load.

Run the enlarged fixture from `yard/`, in a build slot:

```sh
YARD_MEMORY_LIVE_SCALE=1 cargo test --test suite yardd_memory:: -- --nocapture
```

It retains the existing 1,500-ticket, 13,300-post, 31,700-job,
592,000-session-event and 16,400-session-run store, but has 622 open tickets
(600 plus the 22 running jobs' tickets), 612,000 ticket events (408 per
ticket), and 33 connected fake workers. Twenty-two jobs remain running on
the original worker; the others exercise worker connection, capacity and
heartbeat paths. It waits for actual decision delivery, runs the existing
16-client console burst and backup, then continues worker traffic after
console reads end. It samples RssAnon, VmHWM, threads, anonymous mappings
and glibc accounting by phase. It does not launch model tools.

These are synthetic data, not a copy of the live store. The measurement
includes 41 daemon threads, not the live 87, and does not reproduce
activation startup or job-end traffic. It is not an hour-long live test.

## Holders

Two holders were found; they are distinct:

1. **Live decoded histories in console ticket reads.** `read_open` built a
   vector of every open ticket's raw rows, decoded events and folded facts.
   Both the ticket list and System's merge counts kept it until the last
   ticket had been read. At this scale that is 253,776 open-ticket event
   rows, plus their decoded copies, per request. Three heavy reads could
   hold those histories at the same time. Closed list pages likewise kept
   all their histories. Rendered list rows do not need those histories to
   stay alive. Streaming one ticket at a time removes this multiplier;
   sorting retains only the small response rows and original group/id keys.
   No response fields, list order, page cursors or admission caps change.
2. **Freed pages in glibc arenas after dispatcher work.** Before the fix,
   just after workers connected and before the console burst, yardd held
   262,217,728 anonymous bytes; glibc reported 76,891,856 bytes in use,
   176,131,008 free and 24 arenas. After the burst, anonymous memory rose
   again while workers continued, despite in-use accounting staying around
   74–77 million bytes. The dispatcher dropped its temporary histories but
   never trimmed, relying on a later heavy console GET to return freed
   pages. The fix trims after every dispatcher tick, including error returns,
   after its history cache and other temporary values have been dropped.

The fixed run directly measured one dispatcher boundary:

| Counter | Before trim | After trim |
| --- | ---: | ---: |
| RssAnon, bytes | 166,326,272 | 46,673,920 |
| glibc in-use, bytes | 24,269,920 | 24,307,696 |
| glibc free, bytes | 136,138,016 | 135,969,168 |
| arenas | 24 | 24 |

About 114 MiB of resident memory was returned without a corresponding
fall in live heap. This identifies allocator retention rather than a live
heap leak at that boundary. Other threads can allocate between readings;
these are not an atomic snapshot.

`mallinfo2` in-use here is `uordblks + hblkhd`, including mmap allocations
and thread caches; free is `fordblks`. `malloc_info` supplies arena count.
Free bytes are **not** resident bytes: trimming can discard their physical
pages without removing their virtual arena extents. In the unfixed run,
free accounting exceeded 12 GB after the large peak, while resident memory
was under 200 MiB. Neither stacks nor other non-malloc mappings are part of
these counters. The 24 local arenas must not be extrapolated to 87 live
threads; the new history figures allow that comparison on the live service.

## Before and after

Same fixture, allocator thresholds, three-read cap and 16-client burst;
no arena cap or lowered memory limits:

| Reading | Before | After |
| --- | ---: | ---: |
| Settled RssAnon | 174 MiB | 143 MiB |
| VmHWM | 1,952 MiB | 268 MiB |
| Daemon threads at settling | 41 | 41 |
| Limit assertion | fails both | passes both |

The failing test and its measurement seam were committed alone before the
fix (`Reproduce yardd memory excess with scaled worker and ticket load`).
The same enlarged test passed after the fix. The fixture and full request
burst took about 895 seconds before and 730 seconds after on this shared
host; that is not a controlled timing benchmark. A second fixed run after
splitting the ticket-list module passed at 79 MiB settled / 249 MiB peak
in 660 seconds. The default, smaller fixture also passed at 27 MiB settled /
245 MiB peak. These repeated local passes do not replace the live-hour check.

An exploratory `YARD_MEMORY_TWO_ARENAS=1` run reached two arenas but timed
out before completing the console burst. It supplies no passing comparison
and is not the fix; no `M_ARENA_MAX` setting was added. The separate console
memory change already reduced the heavy-read cap from four to three
(commit `615a4d9f3`); this change leaves that cap alone.

## Verify after deployment

Run `yard status --history` after at least an hour of normal work. Every
sample at or after one hour of the new run must have memory below 150 MB,
and every peak must stay below 300 MB. Follow further samples through normal
app reads and running jobs; a single low sample is insufficient. The open
memory condition closes only under its existing streak rules; no limit or
condition rule changed.

History JSON now includes nullable `allocator` with `in_use_bytes`,
`free_bytes` and `arenas`; current status gives it at `memory.allocator`.
Old samples and non-glibc platforms have no accounting. When a dispatcher
boundary is over the limit, the daemon log reports resident and allocator
figures immediately before and after trimming. If live samples still exceed
the limits, use those figures to distinguish retained pages from live heap
and investigate the paths this fixture does not drive. An hour under the
live workload remains **UNVERIFIED** until those readings exist.
