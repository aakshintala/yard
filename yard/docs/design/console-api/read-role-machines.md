## Read endpoints

### Role machine fields (t-3059)

These fields are additive; remote placement remains disabled.
Role list heads and role detail have `machines: {default_host, placements, active}`.
A placement is `{subject, host, generation}`; only threads with queued/running activations or pending moves appear in `placements`, looked up from indexed current work, not by scanning saved placement history.
Idle thread overrides remain in the thread detail read.
Host membership reads use running and per-role queued indexes, once per host in status.
Human command output uses words, not machine JSON; session machine words are absent for job readers.
An active row is `{activation, subject, machines}`.
Topic/thread detail has `role_machines[]`: `{role, default_host, saved_override, selected_host, generation, sessions}`, with sessions carrying `{activation, machines}`.
Direct and channel threads use their own root, not the whole conversation or channel.
Thread-list activity, Needs you summaries, search's thread results and Activity post rows also carry `role_machines`; failed-twice alerts name the execution machine in their text, retained by these reads.

The app's placement controls (app.md, Role machines) add no field: their choices are the `hosts[]` of `/api/system` that carry `role_readiness`.

Activation history, running activity rows and session/log reads include `machines: {selected_host, generation, actual_host, actual_generation, account_label, state, blocking_reason, delivery_state, deliveries, last_seen}`.
Null means unknown/not recorded, not local.
A selected host or a pre-launch binding never supplies an actual host: the activation must have started.
Historical actual routes do not change with the role's default.
Account labels are generic, with no login, socket or uid.
State distinguishes queued, running, ended, blocked, waiting for machine, stop pending and unknown; the blocking reason explains waits.
Deliveries are `{id, item, state}`; pending and uncertain in-flight sends are never marked sent merely because a session ended.

System hosts add `role_members: {roles, helpers}`, `role_hold: {failures, held, remedy}`, `role_readiness` and `last_seen`.
Members separate selected and actual hosts, including helpers' own placements.
The remedy names the held host's resume command.
Last seen is a live worker acknowledgement when available; historical reads leave it null.
Readiness text does not treat connectivity as a passed harness check.
Contracts, "Role machine reads", owns the shared CLI/API projection and doctor selectors.

The app draws these fields (t-3060): a role's `machines` on its sheet, a thread's `role_machines` at its foot, a list row's when the role is held up on its machine, a run's `machines` on its session page and its ticket's Sessions rows, and a host's on its System block.
It does not read an individual `deliveries` entry, an activation's `last_seen`, `roles_running[].machines` (the same activations are in `role_members`), or `/api/activity` and `/api/roles/<name>/activations`.
The words are app.md's, Role machines.


The thread reads have their own fixtures (`nav.json`, `threads.json`, `threads/*.json`, `direct/*.json`), which the page reads in fixtures mode for `nav`, `topics?…`, `topics/{id}` and `direct/{role}`.

A read costs what it returns, not what the store holds (P-9450, t-1189, t-1322).
Every console read is bounded by the open items or the one page it answers with; the store's closed history adds no statements and no more than 20% to its SQL work.
Rows a figure counts may add work in proportion, held by a per-row limit: each ticket `GET /api/reports` counts as filed in its range adds at most 8 SQL VM steps.
`yard/src/service/console/topics/cost_tests.rs` seeds ten times the closed threads and one long open thread, and holds nav, needs-you, inbox, thread lists (open, closed and any), Direct and channel mark-all-read to that, and tests the open ticket list against ten times the closed tickets.
`yard/src/service/console/tests/cost.rs` checks the system response against ten times the closed tickets; `a_closed_page_costs_the_same_with_ten_times_the_closed_tickets` in `store/tickets/tests.rs` holds the Done page to it, an empty last page included.
`yard/src/service/console/topics/history_cost_tests.rs` holds a ticket's thread list and the needs-you and inbox round alerts to the same bound, and search to the one below.

A thread's stand-up lookup uses an index on its root, and the retired-role read skips historical lane senders on a partial sender index.
Neither lookup changes which stand-up or retired role is shown (t-2978).

A shared-thread reply finds a subscriber's latest relevant ended activation from the thread's subjects and posts, not from unrelated activations.
An owner-session answer lookup and the search for a later answer seek by subject; polling a kept helper looks up its named job, not ended jobs.
Role sheets list running activations from a running-only index.
The 1x and 10x cost tests cover the reply, repeated delivery, kept-helper poll and unrelated job finish, and the idle role's running-jobs read (t-2977).
These bounds do not change which wait, answer or helper end counts.

The System model measures find matching events by name and time, status costless-job reads exclude checks through a partial index, and a thread's filed-ticket references start with matching activation subjects (t-2616).
The whole-request history-cost test holds all three against unrelated closed tickets or ended checks; it does not bound the relevant model events, costless model jobs or thread references themselves.

A build-slot command looks up its own running job by key rather than reading the ticket's ended jobs.
Its ticket's effective priority reads only that open ticket and the open dependents reachable through dependency edges, including their inherited urgency and red-main or held-release marks.
Queue refresh still rereads each relevant waiting ticket outside the slot lock, including when a slot becomes free, so priority and host-mark changes retain their ordering.
A held-ask cost test fixes the answer and measures both unrelated open tickets and ended jobs at 1x and 10x (t-2744); neither may add SELECTs or more than 20% SQL steps.

One ticket's state is kept in the store, not folded from its history on each read (t-2973; [One current state per ticket](../ticket-state.md)).
The ticket list and page, the thread pages, the phases, round alerts and the dispatcher read it, so one ticket's event count adds nothing to them; the ticket page still returns its timeline from the events.
A ticket whose state cannot be used is shown as before, from the events that can be read.
Across-ticket scans remain separate work.

Whole-operation standard (t-2087, D-2100-1): one operation is a full dispatcher tick or one console request, not an individual store method.
With open/running work and the returned page held fixed, growing each history axis alone to 10x adds no prepared SELECTs and at most 20% SQL VM steps: closed tickets; one open ticket's events; one session run's events; ended jobs.
A history-returning route keeps the same page size or `after`.
Rows a figure counts may add work in proportion, held by a per-row limit, so the closed-ticket case of `GET /api/reports` files its closed tickets before the range and a second case holds the limit on tickets filed inside it (D-2615-3).
Event content rows loaded into Rust are also counted, so loading all history and filtering there cannot hide outside SQL work.
A console `GET` makes no writes except a named lookup record kept on purpose, with its reason.
A dispatcher pass or console request reads one ticket's history at most once; `from`, `after`, filters and limits apply in SQL or by file position, never after loading (P-13832, ratified in post 13844).

The test-only scoped counter, `store::testing::count_operation`, covers every Store connection to the test's database file on any thread, including connections opened before measurement.
Separate database files isolate concurrent operations; take the reading after participating threads end.
Statements mean each SELECT prepared, subqueries included, as in the retained `count_work` helper.
SQL steps are summed exactly across connections, without rounding short statements down to zero.
Writes are a signal, not an exact statement count (D-2100-3): each authorizer Insert, Update or Delete against the store's own tables adds one, including triggers and statements changing no rows.
Every such prepared statement adds at least one; a multi-column UPDATE or an upsert may add more.
Zero means no write was prepared.
Temporary tables and SQLite's own schema tables (`sqlite_master`, `sqlite_schema` and their temp forms) do not count.
Event rows mean each result row exposing content (`payload`, or `text` or `meta`) from `events` or `session_events` to Rust through a plain SELECT, before Rust filtering.
A result row counts once for each of those two tables it carries content from, so a self-join's row counts once.
Read event content with a plain SELECT, never through a UNION: SQLite reports only the first arm's column origins, so UNION content is not counted correctly.
Counts, EXISTS and a single `json_extract` value are SQL work, not event content rows.
`yard query` (`store/search.rs::run_query`) uses a separate connection with its own limiting hooks and is outside this count.
Do not mix legacy `count_work` hooks and the scoped counter on one connection during a measurement; the old helper's units and limits remain unchanged.

Today the individual-read tests above retain their existing bounds.
`yard/src/service/console/tests/cost.rs` also measures every real console GET handler, including the owner reader gate and every store connection it opens, at 1x and 10x of each of the four history axes.
`yard/src/service/console/get.rs` owns the GET inventory and dispatch: the cost fixture exhaustively matches its route enum, so adding a route without a measured case does not compile.
Fixed-size pages and a fixed session `after` keep returned history bounded; extra cases cover the closed ticket pages (with and without a repo), thread-list filters and search.
The matrix reports all failing cases together rather than stopping at the first route.
`store/work/tests.rs` proves the shared, cross-connection and cross-thread instrumentation; write signals also name their tables.
`yard/src/dispatcher/tests/history_cost.rs` runs a whole dispatcher tick, with the pass it starts, on the same four axes.
The bound and the one exception list are in `yard/src/testing/history_cost.rs`: an entry names the failing operation, its history axis, the measure that grows (including any GET write) and an open fix ticket.
An entry must still fail, so a fix removes it; new failures get their own tickets, not silent exemptions.
Activity selects only the event names its requested view can show, using the `(substr(name, 1), at)` index added by `202612272140_activity_events` and restoring event sequence order before combining rows; its SQL filter and row kinds share one list.
No entry is listed now, for the console or the dispatcher: one ticket's events have none since its state is kept (t-2973).
`store/ticket_state/tests.rs` holds one append to the same cost at 400 and 4,000 events.
A write exception names its table, and another table's write still fails.
Search retains D-1324-1 below and its existing matching-history and loaded-page tests.

The dispatcher fixture waits for each due fake main-CI read inside the measured tick, so thread scheduling cannot decide whether its fresh-answer queries count; its session-events case forces a pending read before the measured tick, checks that the wait still measures the same work, and compares it with a deliberately stale answer.
A fresh answer runs `SELECT key, role, opened_at, alert IS NOT NULL, detail FROM conditions ORDER BY opened_at, key` and `SELECT ticket FROM condition_holders WHERE key = ?1 ORDER BY ticket` through `main_answered`; the stale answer omits both prepared SELECTs.
The closed-ticket tick fixture includes completed closes; the saved-ref cleanup's first run after startup still scans closed tickets, while later ticks read only the newly due window and retry failed deletes (D-2434-3).
The spend brake's `repo_spends` still scans its repo's tickets for merged ones and has a separate fix ticket.

The ended-jobs fixture uses check jobs: indexes restrict slot cleanup, live helpers and pending edits to their candidates, seek old outputs by end time, and exclude check jobs from the model-cost read (t-2436).
Old outputs due for deletion and model jobs returned for cost calculations still contribute work.


Search is the one exception (D-1324-1): its SQL work may grow with the number of matches, and nothing else may.
Ten times the closed history adds no statements, whether or not it matches the query, and no more than 20% to the SQL work when it does not match.
Only the page's threads are loaded (20, and the one that says there is a next page).
Matching and ordering run in SQL over ids, titles and latest activity, never by loading a thread's replies to sort them.
No ranking table or index of rankings is kept.
What makes it so:

- `live_roots` (migration `202612210501_topic_badges`) holds a superset of the roots `live_topics` can list: open, standing, reacted to or subscribed, kept by triggers on `topic_roots`, `posts`, `subscriptions`, `reactions` and standing topics.
  A read starts from it and still applies the exact test to each row; dispatcher upkeep prunes roots that no longer pass the test.
- `topic_last` holds each channel and Direct topic's newest post time, with the owner's subscription and Direct role, so nav's badges are one `MAX` per place (`work_last`, `direct_last`, `general_last`), not a row per topic.
  `console_general_last` (migration `202612211300`) maintains the eligible General roots and their newest times, excluding ended yardd notices before nav reads the newest one.
- Between-roles pages seek `between_keys` by subscriber, place and latest post, excluding unanswered yardd notices; ticket-filtered pages start from the root ticket index and Needs-you pages from live roots.
  Triggers maintain and backfill the keys from topic-page facts.
  The store reads candidates in batches and checks configured authors before cutting the 50-thread page; the console and CLI share the cursor and eligibility query.
- Thread lists, Recent and Needs you read running activations once per request and reuse them for every activity row.
  Thread lists and Direct split whole-channel facts from page rows in one read snapshot.
  Unread counters come from `live_topics`; open and Needs-you rows use that same set with the exact list filters.
  Closed/any rows seek `topic_page_keys` by subscriber, place and owner subscription, merging ordered streams for General and for both subscription states; ticket-filtered rows seek the root ticket index.
  The keys, `topic_last.closed_id`, `last_id` and `read_id` are backfilled and kept by post, subscription and read-mark triggers (`202612212011_topic_pages`); channel metadata counts open roots through the partial `(work, root)` index where `closed_id IS NULL`, rather than scanning the channel's closed history.
  Direct rows seek `(direct_role, root)` and batch their ordinary topic payloads; activity reads running activations once and combines live Direct threads with the closed roots those jobs name.
  Mark-all-read visits the live set plus subscribed roots with `last_id > read_id`, deduplicated, so closed-but-behind marks still move and a repeat returns zero.
  Full-scan reference reads remain test-only, with mixed-store equivalence checks for both pages, unread counters, activity and read marks.
- `closed_order` (migration `202612302000_closed_order`) holds each closed ticket's repository and last closing-event time by event sequence, or zero without one; triggers maintain it on close, reopen, repository change and late closing events.
  Its global and repository indexes let either Done page seek directly to its rows, independent of other repositories' closed history.
  `events_close` remains for closed-save reads.
- Alerts are read from the posts since the alert window began, by `posts_kind`.
- `round_alerts` (migration `202612221403_round_alerts`) holds each open ticket's round alert, written where the ticket's events or labels change and refreshed when `yardd` starts, so needs-you and inbox load no event history.
- `recent_keys` (migration `202612261200_recent_keys`) holds, for each thread the owner is subscribed to, its newest post as the thread list orders by it, indexed on that id, so a page by latest activity (`Store::recent_threads`) costs its rows.
  Each Direct message is a thread, so each has its own row.
  It leaves out a `yardd` notice that needs nothing and a thread whose every post is a turn message, and a turn message never moves a row.
  Triggers on `topic_last` and on a post's `addressee` and `turn` keep it; the migration backfills it.
  No count reads it.
- `post_names` (migration `202612221404_post_names`) holds a row for each ticket a post in a thread names, under its thread's root.
  It is written with the post, its edits and a Direct split, by the one Rust parser that decides what names a ticket.
  A ticket's `threads[]` seeks one root after another in it and reads no replies, so neither more posts naming the ticket in a listed thread nor actions and standalone reports naming it add to the read.
- Search matches in `board_text`, and filters, orders and cuts the page in one statement.
  A thread's latest activity is the greatest time of its root and its replies that are neither `event` nor `closed`, and a ticket's that of its events, whatever order they were written in, so a clock set back moves no result down.
  Each is one seek, in the indexes `posts_topic_at` (`topic`, `at`) and `events_ticket_at` (`ticket_id`, `at`) (migration `202612221405_latest_times`), so the history of a match off the page is not read to rank it.
  They are not an index of rankings (D-1324-1): each finds the latest time inside one thread or ticket, holds no order of threads or tickets, and needs no trigger or backfill.

A new read, or a change to one, adds an index or a maintained table when its filter would scan history, and a case to those tests.
