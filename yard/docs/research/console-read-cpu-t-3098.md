# Inbox and Direct CPU measurements (t-3098)

Measured 2026-12-30. This is evidence for a read optimization, not a new
contract or performance gate. The API envelopes, fields and screen content
are unchanged; `contracts.md` therefore needs no change.

## Store and method

The manually run `many_open_threads_read_cost` diagnostic in
`src/service/console/topics/cost_tests.rs` builds a deterministic in-memory
store: 4,945 topics and 22,071 posts, including resolution events. There are
1,500 open topics and 3,445 settled, read topics. Roots have 3,800-byte bodies;
replies have 3,600-byte bodies. Two roles alternate; open topics have pickups
and reactions, and 20 topics have running activations. Inbox returns 1,500
unread rows. The selected role's Direct read counts 750 unread topics and
returns a 30-row page.

Before and after use exactly this seeded data and the same diagnostic. Before
is base commit `c9ce6e545`, with only the diagnostic added; after is this
change. The store is regenerated identically, not copied from production.
Measurements use a debug build on the Mac and the calling thread's CPU clock,
not elapsed time. Store setup and compilation are excluded. Each read is
sampled three times after standalone stage measurements. SQLite preparation
and VM-step accounting hooks are enabled for the whole-read samples on both
versions. The fixture matches the reported production post/topic counts, but
its open-topic distribution and long bodies are assumptions, not observations
of production. Absolute timings are not a prediction for a release build.

From `yard/`, in a build slot:

```sh
cargo test --lib service::console::topics::cost_tests:: -- --include-ignored --nocapture
```

The large diagnostic is ignored by default to avoid charging every CI run for
its approximately two-minute setup; its timing is not asserted. Small regular
cost and content tests remain the regression gates.

## Whole-read thread CPU

| Read | Before samples (ms) | After samples (ms) | Median reduction |
| --- | --- | --- | --- |
| Inbox | 987.49, 986.19, 1018.41 | 252.20, 241.91, 245.37 | 75.2% |
| Direct | 124.26, 126.56, 125.72 | 62.97, 60.66, 58.04 | 51.8% |

Both reads meet the target of at most half the former CPU. An earlier complete
after run gave medians of 242.37 ms and 60.97 ms on the same fixture.

SQLite SELECT preparations (including subqueries): Inbox 20,037 before versus
20,038 after; Direct 16,044 before versus 8,485 after. Inbox's improvement is
not from eliminating SQL. VM steps, in thousands, were about 150 before and
after for Inbox, and 155–156 before versus 126–127 after for Direct.

## Where CPU goes

Standalone stage samples below overlap: the full-row stage includes the base
summary stage. They are not additive whole-request profiles.

- Loading all live topics: 60.98 ms before, 61.58 ms after. Calling
  `Thread::read` for their facts: 40.89 ms before, 41.26 ms after. The suspected
  per-live-topic work is real, but does not explain most of Inbox's cost.
- Base summaries for all 1,500 live topics: 432.49 ms before, 53.99 ms after.
  Full thread-summary rows: 674.73 ms before, 115.31 ms after. Needs-you
  assembly: 10.48 ms before, 6.57 ms after.
- The costly summary operation is `fit_headline`: it used to replace CR/LF
  across the entire first line, allocating and scanning thousands of bytes,
  before cutting the result to 140 bytes. Summaries fit several lines per
  topic. CR/LF replacement preserves byte length, so the read now normalizes
  only the character-boundary-safe prefix it can display. The base-summary
  CPU falls by about 88% without changing any fitted text.
- Direct previously paid the same roughly 102 ms to load all roles' live
  topics and facts, although only one role contributes to its page, unread
  count and activity. It now filters by the existing `topic_last.direct_role`
  metadata before loading payloads or calling `Thread::read`. The selected
  role's 750 live threads and facts take 52.53 ms after the change, most of
  its remaining approximately 61 ms. Running jobs in settled threads are
  still loaded separately. Page split-role and stand-up facts are joined
  into the existing batched page query instead of read individually.

## Unchanged-content and bounded-work checks

- `direct_matches_full_scan_with_closed_working_and_direct_threads` compares
  complete JSON with the full-board reference, over two pages, both populated
  roles and a configured role with no Direct thread. Its fixture includes
  closed unread threads, channels and a running job in a settled thread.
- `inbox_keeps_long_post_text_and_fitted_lines` checks Inbox's visible title,
  headline, last line, body preview, reply count, place and unread state for
  long text with a multi-byte character at the cut boundary.
- Existing headline tests now also use literal expected results for CR/LF,
  whitespace at the cut, multi-byte boundaries and an exact-limit headline.
- `direct_cost_ignores_closed_history` passes with its original bounds.
  The whole cost-test file passes, as do all 77 console-topic tests and all
  124 post-store tests. No pre-existing test was deleted, skipped or weakened.
