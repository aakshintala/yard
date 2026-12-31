# Console API

The Yard app (app.md) reads this API, and its tests run against `yard/console/fixtures/`. Spec 4.7 and 4.8 say what the console is; this page says what it reads and writes, and where yardd finds each field.

The console is a chat app over the board: channels and Direct conversations in a left column, a channel's threads, and one open thread. `console-sketch.html` beside this file is the reference for layout, type and colour; it is a static page with made-up content, and shows each state when the address ends in that state's name after a `#`. Where a picture and this text disagree, the text decides.

What it is for:

- The owner works with every role in one place, by subject and not by role. A thread can hold posts from several roles.
- What needs the owner comes first. There is no second inbox object: Needs you is a view of the board.
- The owner sees by default only threads the owner is subscribed to, and can open any other.
- A post can be read in one line by someone who does not know yard's vocabulary.
- It works on a phone.

This page is the first client of the API, and the API is written so a second client needs nothing from the first. The native app (app.md) is the second.

## The page's end

The page in `yard/console/` is deleted (t-1128): its script, stylesheet, markup and tests are gone. Its service worker, manifest, icon, typeface, vendored Markdown parser and the `/marks.json` route went next (t-1129), with the Web Push form of `POST /api/push/subscriptions`. The sections on screens stay as the layout the app follows.

The page is deleted, with its tests and its notifications (`sw.js`, the manifest), once both hold:

- the app enrols a passkey from a one-time code and adds one from Settings ("Add a device");
- every screen this document describes is reachable in the app, and its posts and threads are acted on there as on the page (reply, quote, forward, rename, move, subscribe or unsubscribe).

The page's notifications are not a condition: the owner receives none from it today.

Three break-glass pages stay, served by `yardd` from plain HTML with no framework. Each is for when the app cannot be used, the action cannot wait, and a phone has no other way to do it:

| Page | What it does |
|---|---|
| `/enrol` | Trades a one-time code for a passkey on this device. Designed and not built: it takes the code from a scanned QR code and then signs this browser in (Passkey, Enrol by QR code) |
| `/pause` | Passkey sign-in (the page itself, without a session), then launching's state in one line ("Running", or "Paused by <who> since <time>: <reason>"), then the outage line under it when `GET /api/status` gives an `outage` (read on load and once a minute; hidden when it is null or the read fails; the line's source is identities.md, "Sleep and restarts"), Pause with an optional reason (`POST /api/actions/pause`) and Resume (`POST /api/actions/resume`, with its confirm step) |
| `/files/{id}` | The file viewer (Files on a post), which the app opens in the browser for the files it does not draw itself |

`/` serves one small static page with no script (D-1128-1): one line says the page moved to the Yard app, then links to `/enrol` and `/pause` and a line naming the viewer's address, `/files/<id>`. The viewer has no index page, so the address is printed and not linked (D-1128-3). It needs no session, as the pages it names sign in for themselves. A 404 at `/` would read as a broken `yardd` to an owner who opens the old address in a crisis. Each break-glass page carries its own style inline; none loads a shared stylesheet, a font, an icon or a script from another page, so nothing the old page served is kept for them.

`/approve`, where the owner lets an app in from their browser, is no break-glass page: it will be the same page file as `/enrol` at a second address (Passkey, Approve an app; not built).

The API, the fixtures and `contract.sh` stay: the app's tests read the fixtures.

## Rules

- `yardd` serves the console's static files and this API on the tailnet, under one origin: `/` for the files, `/api/` for the endpoints.
- `yardd` answers only a request whose `Host` names the console: the listen address, `localhost` on its port, or the host of `[console] origin`. Anything else gets 421, so a page on another name that rebinds its DNS to the console's address reads nothing; to the browser such a request is same-origin, so CORS and the content-type rule below do not stop it. One path is the exception: `GET` and `HEAD` of `/.well-known/apple-app-site-association` are also answered when `Host` is the `[console] rp_id` host, bare or on port 443. A device fetches that file from the `rp_id` host on port 443, since an associated domain cannot name a port, so when `origin` names another port the owner forwards that one path from 443 and it arrives with that `Host` (`app.md`, Sign-in). The file is public and read-only, so the rebinding guard protects nothing on it; every other path, and any other method on this one, keeps the check. A write also needs `Origin` to be one of those origins, or it gets 403. A client has 5 seconds to send its whole request and 5 more to read the answer, so slow clients cannot hold connections for long. At most 128 are open at once, and one over that is closed unanswered. A request counts against its kind's cap only once it is read whole: 64 commands (`/v1/command`), 16 large reads and 16 of everything else (Connections, below).
- Every read under `/api/` needs a reader, the owner's session or a bearer token, whose scope decides what it reads: 401 `sign_in` without one, 403 `forbidden` for a token that does not reach the read (Passkey, Every read wants a reader). The tailnet alone is no reader.
- Every response is one JSON object. Every field in the tables below is always present; an empty value is `null` or `[]`, never a missing key. `yard/console/contract.sh` (run by `console/check.sh`, and alone by PR CI and the lane check when this page, `app.md` or the fixtures change) holds the fixtures to this.
- A table row whose Meaning or Source says "not built (t-<n>)" names a field ahead of its code: `contract.sh` skips it, so neither the fixture nor the response has it yet, and ticket t-<n> removes the mark and adds the field to the fixture.
- Times are Unix milliseconds, as in the store (`Timestamp`). The page shows them as "Times" under "Screens" says.
- The app's separate invented showcase reads in `app/showcase/` are checked against the screen types and linked reads in tests (t-2553). They are not console responses and do not change this API; the current web build still answers from the console fixtures.
- A ticket id is the string `t-<tickets.id>`. A topic id is the post id of its root (an integer). A decision id is `D-<ticket number>-<n>` from the `decisions` table.
- `repo` in a response is the name part of `tickets.repo` (`owner/name` → `name`).
- "Today" means since 00:00 on `yardd`'s clock.
- Lists come newest first, except where a table says otherwise.
- Refresh: the app polls every 10 seconds, and every 5 seconds while a thread is open on screen (in the native app, only the thread on top of the screens: a thread another screen covers reads nothing, and reads at once when it is on top again, t-1095; so does a thread a place kept, when the place is gone back to, t-1741; a channel likewise reads nothing while hidden and reads at once when drawn again; a channel in the rail beside a thread remains drawn and keeps refreshing; a channel or Direct page gone back to in the native app draws what it kept and reads at once, app.md, A place keeps its thread), so a role's post shows without a reload. Visible reports, role sheets and Direct shelves follow this schedule too; a failed initial report read is tried again on it, with no overlapping read. Covered screens do not refresh. A failed refresh keeps the last report, sheet or shelf already drawn. It fetches the endpoints behind what is on screen and what the left column's counts need. It stops while the page is hidden or a confirm sheet is open, and fetches at once when the page shows again or the owner changes place. It redraws only when a response changed, and never over text the owner is typing: in a thread it redraws the posts and leaves the box alone. Polling a handful of small reads is cheap, where server-sent events or a websocket need a second code path in `yardd`.
- Memory (t-1495, D-1495-1): `yardd` holds under 150 MB of its own after an hour, with a peak under 300 MB; compressing a backup, which takes about 200 MB, runs in a child process and is not counted (contracts.md, the store). `GET /api/tickets`, `/api/system`, `/api/inbox`, `/api/topics` and `/api/recent` each take about 30 MB while their answer is built, so three at most are built at once and the rest wait their turn. These reads have a cap of their own, counted from when their reader is known until their answer is written, so a burst of them leaves every other read and write its room; at most 16 are open at once, waiting ones included, and one more is answered 503 `busy` with `Retry-After: 1` at once. A turn ends before the answer is written, and ending it gives the pages of freed memory back to the kernel (`malloc_trim`, with glibc). Ticket lists (open or closed) and System's merge counts render one ticket's history at a time, retaining only the small list rows and sort keys, not every ticket's decoded history. Each dispatcher tick also trims after it drops its cached histories and other temporary work (t-2752), so worker-only load does not depend on the app making a large read to return freed pages. An over-limit tick boundary logs resident and allocator accounting before and after trimming; other threads may allocate between those readings. With glibc, `yardd` also fixes the allocator's mmap and trim thresholds at 128 KiB as it starts, since left to move it kept hundreds of MB it had freed. `yard doctor` prints `yardd`'s memory now and its peak since start, `warn` over a limit, and exits 0 for it: on Linux now is `RssAnon` and the peak `VmHWM`, which counts file pages too (about 33 MB on the live service); on a Mac both are the footprint.
- Allocator diagnosis (t-2752): on Linux with glibc, `yard status --history` also prints each sample's allocator in-use bytes (including mmap allocations and thread caches), free bytes and arena count; its JSON adds `allocator: {in_use_bytes, free_bytes, arenas}`. Other platforms and samples taken before this instrumentation have `allocator: null`; a failed arena-count read has `arenas: null`. `yard status --json` gives the current accounting at `memory.allocator`. This is glibc accounting, not resident memory: free pages may already have been returned by `malloc_trim`, in-use bytes may be swapped out, and stacks and other non-malloc mappings are not included. These reads do not trim or change allocator policy. The scaled local reproduction now meets the limits ([measurement](../research/yardd-memory-t-2752.md)); an hour of the live workload is **not yet verified**. After deploy, read `yard status --history` through an hour of normal work: the readings at and after one hour must stay below 150 MB, and every peak below 300 MB. Compare allocator in-use and free bytes and arenas alongside any excess; the counters alone do not identify its live owner or establish how many free bytes are resident.
- Connections (t-1848): the app and the commands sent over the network share the listener, and a lane waiting for a build slot holds its connection for up to 30 seconds, so each kind has its own cap and cannot use up the other's room. Every open connection counts against 128, checked as it is accepted; one over is closed unanswered, since no request has been read. Once a request is read whole, `/v1/command` counts against 64, a large read against its 16 (Memory, above), and everything else (the app's other reads and its writes, sign-in, files, pages) against 16, each until its answer is written. 28 lanes each waiting for a slot and the 8 `wait`s allowed at once leave 28 places for short commands. A command over its cap is answered 503 with `Retry-After: 1` and an empty body: nothing has run, and the client asks again on a 503 that carries no yard answer, where a yard error would end a lane's build. Any other request over its cap is answered 503 `busy` with `Retry-After: 1`. Each refusal is logged naming the cap that was full (contracts.md, Dropped connections).
- Request CPU (t-2779): `yard status --history` shows completed console-request threads since this service run started, their counts, total user and system processor time and longest request by processor time. Open connections are excluded until they finish; the Unix socket and dispatcher are not counted. Kinds use a fixed route pattern or write action, never a path parameter, query, argument or token; commands use their command words only after the token is accepted, and otherwise `command refused`. Unknown and refused connections are `other`. Time is null where the thread clock is unavailable. The in-memory totals reset on restart; the history JSON adds `requests: {since, kinds: [{kind, count, cpu_ms, max_cpu_ms}]}` and keeps `samples` unchanged.
- Slow reads: `yardd` logs a read of `/api/` that takes longer than a second, with how long each part took (the request, the session check, the read's store open, its queries and, for System, the state lock, the hosts and the totals, then serialising the reply, then the write to the socket), so the part that is slow is measured on the live store rather than guessed (t-1178, `console/timing.rs`).
- Text entry: every place the owner writes is a plain `<textarea>`, with no autocorrect overrides or custom input of any kind, so the system's dictation and dictation tools that paste text work in it. A half-written post is kept in `localStorage` under `yard.draft.<topic id>` (a new thread's under `yard.draft.note.<role>`) on every `input` event, restored when the thread opens again, and cleared when yardd accepts the write. So switching to another thread and back keeps it.
- Source words used below: "tickets", "events", "claims", "jobs", "runs", "slots", "reviews", "decisions" are the store tables of those names. "posts" is the board's table (`id`, `at`, `sender`, `addressee`, `kind`, `ticket`, `reply_to`, `body`, `detail`). "memory" is state `yardd` holds only in memory (see contracts.md, Service). "not stored yet" means nothing holds it today.

## Layout and keys

One page, one code path for data and rendering; the width picks the layout in CSS. No framework and no build step. Under 900px is the phone layout and from 900px the Mac's; "Screens" says what each shows. Hit targets stay at least 44px.

- Width: the Yard screens (Tickets, a ticket, System) put their content in one column centred in the pane, at most 1000px for a list and 720px for reading; the title bar stays the pane's full width. A full-width list puts a row's state far from its title on a wide screen.
- Routing: every change of place or open item goes through the URL hash, at both widths, so a reload or a pasted link restores the view and Back steps through what was opened. A hash naming no known place shows Recent.
- Keys, read by one `keydown` handler on the document: `j` or Down and `k` or Up move focus through the list's rows (on the phone, only while no detail covers the list); `Enter` opens the focused row; `Esc` closes a sheet, or clears the open item; `g` then `n` opens Recent on Needs you and `g` then `s` opens System; `g` then `t` opens a box that takes a ticket number and opens its page; `r` focuses the open thread's box; `?` lists the keys. While a text field has focus only `Esc` and Enter, which sends, do anything, so typing and dictation reach the field unchanged.

## Words on the page

The page says what a thing is, in plain words. Railway words name the product and the machines (yard, roundhouse), and each role's chosen name names it (roles.md section 1, Naming); none names a state or an action. Every word the page shows, and the store's word under it:

| The page says | The store and this doc also say |
|---|---|
| Channel | `works` row, piece of work, place |
| Thread | topic |
| Post | post |
| Direct | Direct conversation, Direct thread |
| Needs you | what waits on the owner (The board, Needs you) |
| Reaction | reaction |
| Ticket | ticket |
| Parked | park |
| System | lanes, slots, waits, main's state, quota |

The page's places are Chat (Recent, channels, Direct), Tickets and System. They are yard's, as an app; they are not what every app on Fiber has. Routes, slugs, endpoints, fields and commands keep `work` and `topic`: the on-screen word is the page's.

## Read endpoints

### Role machine fields (t-3059)

These fields are additive; remote placement remains disabled. Role list heads
and role detail have `machines: {default_host, placements, active}`. A placement
is `{subject, host, generation}`; only threads with queued/running activations
or pending moves appear in `placements`, looked up from indexed current work,
not by scanning saved placement history. Idle thread overrides remain in the
thread detail read. Host membership reads use running and per-role queued
indexes, once per host in status. Human command output uses words, not machine
JSON; session machine words are absent for job readers. An active row is `{activation, subject,
machines}`. Topic/thread detail has `role_machines[]`: `{role, default_host,
saved_override, selected_host, generation, sessions}`, with sessions carrying
`{activation, machines}`. Direct and channel threads use their own root, not the
whole conversation or channel. Thread-list activity, Needs you summaries,
search's thread results and Activity post rows also carry `role_machines`; failed-twice alerts name the
execution machine in their text, retained by these reads.

The app's placement controls (app.md, Role machines) add no field: their
choices are the `hosts[]` of `/api/system` that carry `role_readiness`.

Activation history, running activity rows and session/log reads include
`machines: {selected_host, generation, actual_host, actual_generation,
account_label, state, blocking_reason, delivery_state, deliveries, last_seen}`.
Null means unknown/not recorded, not local. A selected host or a pre-launch
binding never supplies an actual host: the activation must have started.
Historical actual routes do not change with the role's default. Account labels
are generic, with no login, socket or uid. State distinguishes queued, running,
ended, blocked, waiting for machine, stop pending and unknown; the blocking
reason explains waits. Deliveries are `{id, item, state}`; pending and uncertain
in-flight sends are never marked sent merely because a session ended.

System hosts add `role_members: {roles, helpers}`, `role_hold: {failures, held,
remedy}`, `role_readiness` and `last_seen`. Members separate selected and actual
hosts, including helpers' own placements. The remedy names the held host's
resume command. Last seen is a live worker acknowledgement when available;
historical reads leave it null. Readiness text does not treat connectivity as
a passed harness check. Contracts, "Role machine reads", owns the shared
CLI/API projection and doctor selectors.

The app draws these fields (t-3060): a role's `machines` on its sheet, a thread's
`role_machines` at its foot, a list row's when the role is held up on its machine,
a run's `machines` on its session page and its ticket's Sessions rows, and a
host's on its System block. It does not read an individual `deliveries` entry, an
activation's `last_seen`, `roles_running[].machines` (the same activations are in
`role_members`), or `/api/activity` and `/api/roles/<name>/activations`. The words
are app.md's, Role machines.


The thread reads have their own fixtures (`nav.json`, `threads.json`, `threads/*.json`, `direct/*.json`), which the page reads in fixtures mode for `nav`, `topics?…`, `topics/{id}` and `direct/{role}`.

A read costs what it returns, not what the store holds (P-9450, t-1189, t-1322). Every console read is bounded by the open items or the one page it answers with; the store's closed history adds no statements and no more than 20% to its SQL work. Rows a figure counts may add work in proportion, held by a per-row limit: each ticket `GET /api/reports` counts as filed in its range adds at most 8 SQL VM steps. `yard/src/service/console/topics/cost_tests.rs` seeds ten times the closed threads and one long open thread, and holds nav, needs-you, inbox, thread lists (open, closed and any), Direct and channel mark-all-read to that, and tests the open ticket list against ten times the closed tickets. `yard/src/service/console/tests/cost.rs` checks the system response against ten times the closed tickets; `a_closed_page_costs_the_same_with_ten_times_the_closed_tickets` in `store/tickets/tests.rs` holds the Done page to it, an empty last page included. `yard/src/service/console/topics/history_cost_tests.rs` holds a ticket's thread list and the needs-you and inbox round alerts to the same bound, and search to the one below.

A thread's stand-up lookup uses an index on its root, and the retired-role read skips historical lane senders on a partial sender index. Neither lookup changes which stand-up or retired role is shown (t-2978).

A shared-thread reply finds a subscriber's latest relevant ended activation from the thread's subjects and posts, not from unrelated activations. An owner-session answer lookup and the search for a later answer seek by subject; polling a kept helper looks up its named job, not ended jobs. Role sheets list running activations from a running-only index. The 1x and 10x cost tests cover the reply, repeated delivery, kept-helper poll and unrelated job finish, and the idle role's running-jobs read (t-2977). These bounds do not change which wait, answer or helper end counts.

The System model measures find matching events by name and time, status costless-job reads exclude checks through a partial index, and a thread's filed-ticket references start with matching activation subjects (t-2616). The whole-request history-cost test holds all three against unrelated closed tickets or ended checks; it does not bound the relevant model events, costless model jobs or thread references themselves.

A build-slot command looks up its own running job by key rather than reading the ticket's ended jobs. Its ticket's effective priority reads only that open ticket and the open dependents reachable through dependency edges, including their inherited urgency and red-main or held-release marks. Queue refresh still rereads each relevant waiting ticket outside the slot lock, including when a slot becomes free, so priority and host-mark changes retain their ordering. A held-ask cost test fixes the answer and measures both unrelated open tickets and ended jobs at 1x and 10x (t-2744); neither may add SELECTs or more than 20% SQL steps.

One ticket's state is kept in the store, not folded from its history on each read (t-2973; [One current state per ticket](ticket-state.md)). The ticket list and page, the thread pages, the phases, round alerts and the dispatcher read it, so one ticket's event count adds nothing to them; the ticket page still returns its timeline from the events. A ticket whose state cannot be used is shown as before, from the events that can be read. Across-ticket scans remain separate work.

Whole-operation standard (t-2087, D-2100-1): one operation is a full dispatcher tick or one console request, not an individual store method. With open/running work and the returned page held fixed, growing each history axis alone to 10x adds no prepared SELECTs and at most 20% SQL VM steps: closed tickets; one open ticket's events; one session run's events; ended jobs. A history-returning route keeps the same page size or `after`. Rows a figure counts may add work in proportion, held by a per-row limit, so the closed-ticket case of `GET /api/reports` files its closed tickets before the range and a second case holds the limit on tickets filed inside it (D-2615-3). Event content rows loaded into Rust are also counted, so loading all history and filtering there cannot hide outside SQL work. A console `GET` makes no writes except a named lookup record kept on purpose, with its reason. A dispatcher pass or console request reads one ticket's history at most once; `from`, `after`, filters and limits apply in SQL or by file position, never after loading (P-13832, ratified in post 13844).

The test-only scoped counter, `store::testing::count_operation`, covers every Store connection to the test's database file on any thread, including connections opened before measurement. Separate database files isolate concurrent operations; take the reading after participating threads end. Statements mean each SELECT prepared, subqueries included, as in the retained `count_work` helper. SQL steps are summed exactly across connections, without rounding short statements down to zero. Writes are a signal, not an exact statement count (D-2100-3): each authorizer Insert, Update or Delete against the store's own tables adds one, including triggers and statements changing no rows. Every such prepared statement adds at least one; a multi-column UPDATE or an upsert may add more. Zero means no write was prepared. Temporary tables and SQLite's own schema tables (`sqlite_master`, `sqlite_schema` and their temp forms) do not count. Event rows mean each result row exposing content (`payload`, or `text` or `meta`) from `events` or `session_events` to Rust through a plain SELECT, before Rust filtering. A result row counts once for each of those two tables it carries content from, so a self-join's row counts once. Read event content with a plain SELECT, never through a UNION: SQLite reports only the first arm's column origins, so UNION content is not counted correctly. Counts, EXISTS and a single `json_extract` value are SQL work, not event content rows. `yard query` (`store/search.rs::run_query`) uses a separate connection with its own limiting hooks and is outside this count. Do not mix legacy `count_work` hooks and the scoped counter on one connection during a measurement; the old helper's units and limits remain unchanged.

Today the individual-read tests above retain their existing bounds. `yard/src/service/console/tests/cost.rs` also measures every real console GET handler, including the owner reader gate and every store connection it opens, at 1x and 10x of each of the four history axes. `yard/src/service/console/get.rs` owns the GET inventory and dispatch: the cost fixture exhaustively matches its route enum, so adding a route without a measured case does not compile. Fixed-size pages and a fixed session `after` keep returned history bounded; extra cases cover the closed ticket pages (with and without a repo), thread-list filters and search. The matrix reports all failing cases together rather than stopping at the first route. `store/work/tests.rs` proves the shared, cross-connection and cross-thread instrumentation; write signals also name their tables. `yard/src/dispatcher/tests/history_cost.rs` runs a whole dispatcher tick, with the pass it starts, on the same four axes. The bound and the one exception list are in `yard/src/testing/history_cost.rs`: an entry names the failing operation, its history axis, the measure that grows (including any GET write) and an open fix ticket. An entry must still fail, so a fix removes it; new failures get their own tickets, not silent exemptions. Activity selects only the event names its requested view can show, using the `(substr(name, 1), at)` index added by `202612272140_activity_events` and restoring event sequence order before combining rows; its SQL filter and row kinds share one list. No entry is listed now, for the console or the dispatcher: one ticket's events have none since its state is kept (t-2973). `store/ticket_state/tests.rs` holds one append to the same cost at 400 and 4,000 events. A write exception names its table, and another table's write still fails. Search retains D-1324-1 below and its existing matching-history and loaded-page tests.

The dispatcher fixture waits for each due fake main-CI read inside the measured tick, so thread scheduling cannot decide whether its fresh-answer queries count; its session-events case forces a pending read before the measured tick, checks that the wait still measures the same work, and compares it with a deliberately stale answer. A fresh answer runs `SELECT key, role, opened_at, alert IS NOT NULL, detail FROM conditions ORDER BY opened_at, key` and `SELECT ticket FROM condition_holders WHERE key = ?1 ORDER BY ticket` through `main_answered`; the stale answer omits both prepared SELECTs. The closed-ticket tick fixture includes completed closes; the saved-ref cleanup's first run after startup still scans closed tickets, while later ticks read only the newly due window and retry failed deletes (D-2434-3). The spend brake's `repo_spends` still scans its repo's tickets for merged ones and has a separate fix ticket.

The ended-jobs fixture uses check jobs: indexes restrict slot cleanup, live helpers and pending edits to their candidates, seek old outputs by end time, and exclude check jobs from the model-cost read (t-2436). Old outputs due for deletion and model jobs returned for cost calculations still contribute work.


Search is the one exception (D-1324-1): its SQL work may grow with the number of matches, and nothing else may. Ten times the closed history adds no statements, whether or not it matches the query, and no more than 20% to the SQL work when it does not match. Only the page's threads are loaded (20, and the one that says there is a next page). Matching and ordering run in SQL over ids, titles and latest activity, never by loading a thread's replies to sort them. No ranking table or index of rankings is kept. What makes it so:

- `live_roots` (migration `202612210501_topic_badges`) holds a superset of the roots `live_topics` can list: open, standing, reacted to or subscribed, kept by triggers on `topic_roots`, `posts`, `subscriptions`, `reactions` and standing topics. A read starts from it and still applies the exact test to each row; dispatcher upkeep prunes roots that no longer pass the test.
- `topic_last` holds each channel and Direct topic's newest post time, with the owner's subscription and Direct role, so nav's badges are one `MAX` per place (`work_last`, `direct_last`, `general_last`), not a row per topic. `console_general_last` (migration `202612211300`) maintains the eligible General roots and their newest times, excluding ended yardd notices before nav reads the newest one.
- Between-roles pages seek `between_keys` by subscriber, place and latest post, excluding unanswered yardd notices; ticket-filtered pages start from the root ticket index and Needs-you pages from live roots. Triggers maintain and backfill the keys from topic-page facts. The store reads candidates in batches and checks configured authors before cutting the 50-thread page; the console and CLI share the cursor and eligibility query.
- Thread lists, Recent and Needs you read running activations once per request and reuse them for every activity row. Thread lists and Direct split whole-channel facts from page rows in one read snapshot. Unread counters come from `live_topics`; open and Needs-you rows use that same set with the exact list filters. Closed/any rows seek `topic_page_keys` by subscriber, place and owner subscription, merging ordered streams for General and for both subscription states; ticket-filtered rows seek the root ticket index. The keys, `topic_last.closed_id`, `last_id` and `read_id` are backfilled and kept by post, subscription and read-mark triggers (`202612212011_topic_pages`); channel metadata counts open roots through the partial `(work, root)` index where `closed_id IS NULL`, rather than scanning the channel's closed history. Direct rows seek `(direct_role, root)` and batch their ordinary topic payloads; activity reads running activations once and combines live Direct threads with the closed roots those jobs name. Mark-all-read visits the live set plus subscribed roots with `last_id > read_id`, deduplicated, so closed-but-behind marks still move and a repeat returns zero. Full-scan reference reads remain test-only, with mixed-store equivalence checks for both pages, unread counters, activity and read marks.
- `closed_order` (migration `202612302000_closed_order`) holds each closed ticket's repository and last closing-event time by event sequence, or zero without one; triggers maintain it on close, reopen, repository change and late closing events. Its global and repository indexes let either Done page seek directly to its rows, independent of other repositories' closed history. `events_close` remains for closed-save reads.
- Alerts are read from the posts since the alert window began, by `posts_kind`.
- `round_alerts` (migration `202612221403_round_alerts`) holds each open ticket's round alert, written where the ticket's events or labels change and refreshed when `yardd` starts, so needs-you and inbox load no event history.
- `recent_keys` (migration `202612261200_recent_keys`) holds, for each thread the owner is subscribed to, its newest post as the thread list orders by it, indexed on that id, so a page by latest activity (`Store::recent_threads`) costs its rows. Each Direct message is a thread, so each has its own row. It leaves out a `yardd` notice that needs nothing and a thread whose every post is a turn message, and a turn message never moves a row. Triggers on `topic_last` and on a post's `addressee` and `turn` keep it; the migration backfills it. No count reads it.
- `post_names` (migration `202612221404_post_names`) holds a row for each ticket a post in a thread names, under its thread's root. It is written with the post, its edits and a Direct split, by the one Rust parser that decides what names a ticket. A ticket's `threads[]` seeks one root after another in it and reads no replies, so neither more posts naming the ticket in a listed thread nor actions and standalone reports naming it add to the read.
- Search matches in `board_text`, and filters, orders and cuts the page in one statement. A thread's latest activity is the greatest time of its root and its replies that are neither `event` nor `closed`, and a ticket's that of its events, whatever order they were written in, so a clock set back moves no result down. Each is one seek, in the indexes `posts_topic_at` (`topic`, `at`) and `events_ticket_at` (`ticket_id`, `at`) (migration `202612221405_latest_times`), so the history of a match off the page is not read to rank it. They are not an index of rankings (D-1324-1): each finds the latest time inside one thread or ticket, holds no order of threads or tickets, and needs no trigger or backfill.

A new read, or a change to one, adds an index or a maintained table when its filter would scan history, and a case to those tests.

### GET /api/needs-you

What waits on the owner, the answers to confirm, then alerts. Fixture: `fixtures/needs-you.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `topics[].id` | integer | The topic's id: its root post's id | posts.id |
| `topics[].kind` | `question` or `alert` | The root's kind; an alert to the owner is a root | posts.kind |
| `topics[].at` | ms | When the root was written | posts.at |
| `topics[].last_at` | ms | When the newest post in the topic was written | posts.at |
| `topics[].from` | string | The root's sender | posts.sender |
| `topics[].to` | string | The root's addressee | posts.addressee |
| `topics[].ticket` | string or null | The ticket it is about | posts.ticket of the root |
| `topics[].ticket_title` | string or null | That ticket's current title; null with no ticket, or one the console cannot read (app.md, The ticket a thread is about) | tickets.title |
| `topics[].label` | string | Short label: the repo when there is a ticket, else a few words | question body `topic`; for a post, the ticket's repo or `note` |
| `topics[].keep_list` | bool | It asks approval for a keep-list matter | question body; `false` for a post |
| `topics[].title` | string | The stored title when one is set; else, for a role's standing topic, the role's name (its root is `yardd`'s note and is never a title, t-1257); else the question in one sentence, or the root's first line | topics' title; standing_topics; question body `title`; the root's body |
| `topics[].replies` | integer | Posts after the root | posts with topic = id |
| `topics[].last` | string | First line of the newest post | posts.body |
| `topics[].last_from` | string | The newest post's sender, excluding events and turn messages; absent on a park | posts.sender |
| `topics[].unread` | bool | As `topics[].unread` in `GET /api/topics`; absent on a park | posts, subscriptions, reads, unread marks, reactions |
| `topics[].asked_by` | string | Who asked: the role that wrote the question, or `yardd` for its own alert | posts.sender |
| `topics[].work` | string or null | The slug of the channel the topic's root is placed in; `null` for General. As `topics[].work` in the thread list | works, posts.work |
| `topics[].role_machines` | array | Active roles' selected placements and session machine/delivery/blocking state, as in thread detail; empty with no role activity | role placement reads |
| `topics[].activity` | array | As in the thread list | activations, post_pickups |
| `topics[].place` | string | Where the thread is, as the thread read's `place`, so a row with no channel tells Direct from General (D-1485-1). Absent on a park | works, standing_topics, direct_splits, subscriptions |
| `topics[].direct_role`, `topics[].direct_thread` | string or null, object or null | As `needs[].direct_role` and `needs[].direct_thread` in `GET /api/inbox`, so Home's and Recent's Needs you rows of a standing topic read as its Direct conversation (app.md, Recent rows; t-1169). Null on a park | standing_topics, posts.reply_to |
| `recorded_answers[].decision` | string | The record's name, as the confirm and retract endpoints take it. The list holds every answer recorded in the owner's name that is `pending`, the longest waiting first; `[]` with none. Each is one confirm card in Needs you and no thread in `topics` | decisions, decision_events |
| `recorded_answers[].text` | string | As in `GET /api/system`'s `recorded_answers[]`, and so are the fields below | decisions.text |
| `recorded_answers[].role` | string | The role that recorded it | decisions.recorded_by |
| `recorded_answers[].said_at` | ms | When the owner said it | decisions.said_at |
| `recorded_answers[].recorded_at` | ms | When the role recorded it | decisions.at |
| `recorded_answers[].topic` | integer or null | The topic it answers | decisions.topic |
| `recorded_answers[].retracted` | bool | Always `false` here | decisions.retracted_at |
| `recorded_answers[].holds` | bool | Always `false` here | decisions, decision_events |
| `recorded_answers[].asked` | string or null | What the owner was asked | decisions.asked |
| `recorded_answers[].covers` | string or null | What the answer covers | decisions.covers |
| `recorded_answers[].life` | string | `once`, `until` or `standing` | decisions.life |
| `recorded_answers[].until` | ms or null | The time an `until` record holds to | decisions.until_at |
| `recorded_answers[].ends_when` | string or null | The event that ends a `standing` record | decisions.ends_when |
| `recorded_answers[].keep_list` | string or null | The keep-list item it approves once confirmed | decisions.keep_list |
| `recorded_answers[].state` | string | Always `pending` here | decisions, decision_events |
| `recorded_answers[].for` | array of strings | The roles that must act on it | decisions.for_roles |
| `alerts[].at` | ms | When it was raised | posts.at |
| `alerts[].kind` | `alert` | An alert post | posts.kind |
| `alerts[].state` | `open`, `info`, `clear` | Whether it still needs attention | not stored yet: an alert post has no state. Until it is, every alert post of the last 24 hours is `open` |
| `alerts[].text` | string | One line | posts.body |
| `alerts[].ticket` | string or null | Ticket the alert names; the row opens it | posts.ticket |

`topics` holds every question to the owner with no answer and every alert to the owner whose cause is open (The board, Needs you). A park the owner takes is in Needs you too; it opens no thread, so its entry is `{kind: "park", ticket, title, reason, since}` and opens the ticket's page. The other rows are topic summaries, the shape `GET /api/topics` lists, oldest first by `last_at`, so the one that has waited longest on the owner is on top. A question stays until the owner answers it, dismisses it or closes it with a note, its asking role withdraws it, or its ticket closes without a merge (Kinds, `question`), an alert until its cause ends or the owner dismisses it (Needs you, Dismiss), and a park until it is released. Alerts are alert posts addressed to `owner` or `all` from the last 24 hours that are not a topic's root, plus yardd's own: a ticket whose next round is round 4 or later (the round `position` says is starting, so a ticket stopped before its round shows too). An alert to the owner is a topic root: it is listed in `topics` and not again in `alerts`, so `nav.needs_you` counts it once.

The question body. A question's body is a JSON object with the fields `topic`, `keep_list`, `title`, `context`, `options` and `recommendation` (see `GET /api/topics/{id}`, `question`), checked by `yard post --kind question`. Every other post is plain text. Parsing headings out of free text breaks on the first role that writes them differently.

### GET /api/inbox

The unread and Needs you lists, which Recent's Unread and Needs you filters draw. Fixture: `fixtures/inbox.json`.

`{needs: [...], unread: [...]}`. Each entry is a thread as the thread list gives it (`GET /api/topics`), with `place`. `needs` is Needs you, in the order `GET /api/needs-you` fills its `topics`; an entry there that is no thread, such as a park the owner takes, is given as that fill gives it. `unread` is every other thread that is unread by `topics[].unread`'s rule, the latest post first, so a thread in Needs you is only in `needs`, and a thread leaves `unread` when the owner's read mark reaches its newest post and it holds no unread mark (The board, Unread). The reply also holds `mark`, an integer: the number of the newest unread mark made before the read, 0 before the first, which the read's Mark all read sends back. Alerts that are not a thread's root stay in `GET /api/needs-you`'s `alerts` alone. `POST /api/seen?in=inbox` marks all of `unread` read (Writes).

| Field | Type | Meaning | Source |
|---|---|---|---|
| `needs[].id`, `unread[].id` | integer | The thread's id, its root post's id; every other field of a thread list row is there too | posts.id |
| `needs[].place`, `unread[].place` | string | Where the thread is placed, as the thread read's `place`: `#<slug>` for a channel, `Direct` for a role's standing topic, `Direct · <role>` for a thread inside one, the role's name for an unchannelled split or another Direct thread, else `General` | works, standing_topics, direct_splits, subscriptions |
| `needs[].asked_by` | string | As in needs-you | posts.sender |
| `needs[].ticket_title`, `unread[].ticket_title` | string or null | As in needs-you | tickets.title |
| `unread[].last.by` | string | The newest post's sender; for a standing topic, its newest unread post's, or with no unread post a marked thread's newest post's (The board, Unread) | posts.sender |
| `unread[].last.line` | string | The newest post's first line; for a standing topic, as `unread[].last.by` | posts.body |
| `unread[].last_id` | integer | The post `last` is: for a standing topic its newest unread post, which Recent opens the conversation scrolled to when it is a top-level message | posts.id |
| `needs[].direct_role`, `unread[].direct_role` | string or null | The role, when the thread is that role's standing topic with the owner (its Direct conversation, whatever `place` says); null otherwise. Its root is `yardd`'s note and is never shown as a title (app.md, Recent rows; t-1169) | standing_topics |
| `needs[].direct_thread`, `unread[].direct_thread` | object or null | In a standing topic, `{id, title}` of the thread inside the conversation its newest unread post is in (with none unread, the marked thread with the latest post, The board, Unread; with no mark either, its newest post): the top-level message's id and headline. Null when that post is a top-level message, or the thread is no standing topic | posts.reply_to |

### GET /api/recent

The owner's followed threads by latest activity. Fixture: `fixtures/recent.json`.

`{topics, next_before}` includes open and closed threads, read and unread, including Needs you and hidden channels. It leaves out finished yardd notices by General's rule, threads containing only turn messages and old standing roots. Each Direct message is an ordinary thread and has its own row. Rows have exactly the fields and values of Inbox's `unread[]` for the same thread, including `unread` and `marked`; `direct_thread` is null. Rows are ordered by newest visible post id, descending, including the owner's posts. Up to 30 rows are returned; `before` selects rows with a smaller newest post id, and `next_before` is the last row's newest post id when another page exists, null otherwise. A nonnumeric `before` is refused. The read needs a reader and counts as a heavy read. The maintained `recent_keys` table seeks eligible threads by newest post without scanning closed history.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `topics[].id` | integer | As `unread[].id` in `GET /api/inbox` | posts.id |
| `topics[].title` | string | As `unread[].title` in `GET /api/inbox` | posts |
| `topics[].last_at` | integer | As `unread[].last_at` in `GET /api/inbox` | posts.at |
| `topics[].place` | string | As `unread[].place` in `GET /api/inbox` | works, subscriptions |
| `topics[].last.by`, `topics[].last.line` | string | As `unread[].last.by` and `unread[].last.line` in `GET /api/inbox` | posts |
| `topics[].last_id` | integer | As `unread[].last_id` in `GET /api/inbox` | posts.id |
| `topics[].direct_role` | string or null | As `unread[].direct_role` in `GET /api/inbox` | subscriptions |
| `topics[].direct_thread` | object or null | As `unread[].direct_thread` in `GET /api/inbox` | posts |
| `topics[].unread`, `topics[].marked` | bool | As `unread[].unread` and `unread[].marked` in `GET /api/inbox` | reads, unread_marks |
| `next_before` | integer or null | Cursor for the next page, or null on the last page | recent_keys |

### GET /api/nav

The left column. Fixture: `fixtures/nav.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `needs_you` | integer | The entries in Needs you, each `pending` recorded answer (`pending_answers` of them) counted once | topics, parks, decisions |
| `pending_answers` | integer | Answers a role recorded in the owner's name that are `pending`: each waits for the owner to confirm it (identities.md section 4a), as its confirm card in Needs you or in Settings | decisions, decision_events |
| `merged_today` | integer | Tickets merged today | events |
| `open_tickets` | integer | Tickets not closed, in every repo, blocked and held ones included: the count Home draws beside Tickets, so it need not read `GET /api/tickets` (t-1095) | tickets.state |
| `works[].slug`, `works[].name` | string | The channels | works |
| `works[].scope` | string | The one line saying what belongs in it | works.scope |
| `works[].keeper`, `works[].kind` | null, string | Compatibility fields: always `null` and `"work"` | constants |
| `works[].open`, `works[].needs_you` | integer | Threads in it; those in Needs you | topics |
| `works[].unread` | integer | Its open threads with unread posts, and its threads marked unread, open or closed (The board, Unread); 0 for a hidden channel | topics, reads |
| `works[].last_at` | ms or null | The newest post in any of its threads; `null` with none | posts |
| `works[].hidden` | bool | The channel is hidden | works.hidden |
| `general.open`, `general.needs_you` | integer | The same for the threads General lists (The board, Channels): no channel, not Direct, and not a `yardd` notice that needs nothing | topics |
| `general.unread`, `general.last_at` | integer, ms or null | As for a channel, over the threads General lists; `unread` also takes a marked thread the owner does not follow | topics, reads |
| `direct[].role`, `direct[].needs_you` | | One row per role | config, topics |
| `direct[].reading` | bool | An activation or live session of the role is running on one of its Direct threads. Always `false` until the tickets that build `reading[]` land | as `reading[]` below |
| `direct[].unread` | integer | The owner's open Direct threads with the role that hold unread posts. Each thread marked unread inside the conversation counts as one, and any unread post outside those counts the conversation once more; a marked thread counts closed too (The board, Unread) | topics, reads |
| `direct[].last_at` | ms or null | The newest post in any Direct thread with the role; `null` when the owner has no Direct thread with it. Those rows are listed last | topics |
| `direct[].models`, `direct[].efforts` | string[] | The models and efforts a pick can offer for the role's threads (Model picks) | config |
| `direct[].mark` | object | The role's mark, `glyph` and `colour` | role_marks, else derived |
| `direct[].state` | `working`, `idle`, `stuck` or null | What the role's jobs say of it: "A role's state" below | activations, config |
| `roles` | object | Each configured role's name to `{"mark": {"glyph", "colour"}, "name", "picture", "small"}`, for the marks drawn beside a sender; `name` is the role's display name, or `null` (Display names); `picture` is the content hash of the role's picture, or `null`; `small` is that of its close-up (Pictures), or `null` | role_marks, else derived; role_names; pictures; small_pictures |
| `retired` | object | Shaped as `roles`, holding only retired roles: a name other than `owner` that is not configured and has written a post or still has a row in pictures, role_names or role_marks. `owner`, `admin`, `yardd`, `lane`, a ticket's own sender (`t-<n>`) and a lane (`lane-t-<n>`) are no roles, whatever they post. A retired role is in neither `roles` nor `direct`; configured again, it is back in `roles` only | posts.sender; role_marks, else derived; role_names; pictures |
| `owner.picture` | string or null | The content hash of the owner's picture; `null` without one | pictures |
| `system.state` | `running`, `paused`, `trouble`, `stalled` | The dot beside System: `paused` while paused, else `stalled` while `GET /api/system`'s `stalled` is not null, else `trouble` while `yardd` has an alert whose cause is open or any open `conditions[]` entry, else `running` | memory, `yardd`'s open alerts, conditions |

#### A role's state

`direct[].state` and the `state` of `GET /api/roles/{name}` count every job of the role, whatever started it, not only those on its Direct threads. The first rule that holds gives it:

| When | State |
|---|---|
| yard does not run the role as jobs: it has no `[roles.<name>]` table, or `activations = false` | null |
| A job of the role is running, even if another failed since | `working` |
| The role's newest ended job, by when it ended, ended `failed` or `timeout` | `stuck` |
| A job has been queued for it for more than 10 minutes | `stuck` |
| Otherwise | `idle` |

Each is a keyed lookup in `activations` for the role (the newest ended one by `activations_role_ended`, the oldest queued one by `activations_role_queued`), so the read's cost does not grow with the jobs that have ended or are queued.

`GET /api/roles/{name}` also says why a `stuck` role is stuck, as `cause`: `failed` or `timeout` when its newest ended job ended that way, else `waited` for the job queued too long. When both hold, the last job's outcome wins over the wait.

### GET /api/topics

The thread list. Fixture: `fixtures/threads.json` (every thread; in fixtures mode the app applies the query itself).

Query: `role=<name>` (threads between the owner and that role), `ticket=t-<n>` (threads about that ticket), `work=<slug>`, `general=1` (the threads General lists, by The board, Channels; its `unread` counts the same threads), `needs=1`, `all=1` (every thread, the owner subscribed or not), `between=roles`, `order=started`, `before=<id>`. Filters combine; `all=1` never drops the `work` filter. An unknown role or ticket gives an empty list, not 404.

By default a list holds only the threads the owner is subscribed to. Under `work=<slug>` a channel lists every thread placed in it, the owner subscribed or not. Lists sort by last post: newest last post first, 20 to a page; `before=<id>` returns those whose last post has a smaller id, and `next_before` is the page's last `last_id`.

`order=started` lists rows by when the thread started, 30 to a page: the newest 30 roots below `before` (a root id), oldest first within the page. A thread's place is its root id, which is the order the roots were made and the cursor `before` takes; a clock that steps back gives a later root an earlier `at` and does not move it, so no page skips or repeats a thread. `at` is shown and never sorted on. Any other `order` is refused with 400.

`between=roles` gives the threads the owner is not subscribed to that hold at least one post written by a role, other than an `event`. It serves the CLI: [`yard topic list --between roles`](../contracts.md) pages the same store query, in the same order. The order is by the id of each thread's latest post that is not an `event`, highest first; post ids only grow, so no two threads tie. The other filters (`work`, `general`, `needs`, `role`, `ticket`) combine with it and apply before the page is cut, so a page holds 50 of the threads that pass them; `state` and `all` do not apply to it. A page is 50 threads. `before=<post id>` gives the threads whose latest post has a lower id, and `next_before` is the latest post's id of the page's last thread, or null at the end. A thread that gets a post between two pages moves to the top: it is not given twice, and if it had not been reached yet it is seen when the list is next read from the top.

Under `role=<name>` with `state=any` and no `work`, `ticket`, `general`, `needs`, `all` or `between`, the reply also holds `total`, an integer: every thread the owner shares with that role, open, answered and resolved alike, on every page (D-1424-1). A role's sheet counts its threads with it; the list itself stays 20 to a page. No other query gives `total`, so `fixtures/threads.json`, which no one query returns, has none. The count is kept in `role_thread_totals` by triggers on the topic page keys, so reading it does not grow with the threads.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `topics[].id`, `topics[].kind`, `topics[].at`, `topics[].last_at`, `topics[].from`, `topics[].to`, `topics[].label`, `topics[].keep_list`, `topics[].title`, `topics[].replies`, `topics[].last` | | As in needs-you | As in needs-you |
| `topics[].ticket`, `topics[].ticket_title` | string or null | As in needs-you | As in needs-you |
| `topics[].work` | string or null | The slug of its channel | the root's `work` |
| `topics[].place` | string | Where the thread sits, as the thread read's `place` (t-1517): `Direct` for a standing topic, `Direct · <role>` for a thread inside one, `#<slug>` for a channel, a role's name for a split, else `General` | works, standing_topics, direct_splits |
| `topics[].direct_role` | string or null | As `direct_role` in needs-you: the role, when the thread is that role's standing topic or an unchannelled split of one; `null` otherwise (t-1517) | standing_topics, direct_splits |
| `topics[].headline` | string | The newest post's headline: its first line | posts.body |
| `topics[].subscribers` | string[] | Its subscribers, in the order they subscribed | subscriptions |
| `topics[].standup` | object or null | For a stand-up's thread, what its entry and thread show (Stand-ups); `null` off a stand-up | standups, posts |
| `topics[].root_tags` | string[] | The names the root tagged | the root's `tags` |
| `topics[].for`, `topics[].fyi` | string[] | The displayed root's recipients, as `posts[].for` and `posts[].fyi` | posts |
| `topics[].triage_note` | boolean | Whether the root was sent with no role named, so it went to the triage role. A thread is Direct when it has no channel and its subscribers are the owner and one role, unless it is a triage note whose root tags a role: a General thread that tags the triage role, its addressee, adds no subscriber and stays in General. A thread sent `to` a role is Direct whatever it tags | triage_notes |
| `topics[].sightings_7d` | integer or null | For a thread with a key, its root and posts from configured roles in the last 7 days (a reply carries no key; the owner's posts, a root included, and `yardd`'s events are not counted); `null` elsewhere | posts |
| `topics[].last_id` | integer | The newest post's id | posts.id |
| `topics[].last_from` | string | The newest post's sender | posts.sender |
| `topics[].root_text` | string | The root's text, cut at 600 bytes on a character boundary; `""` for a role's standing topic, whose root is `yardd`'s note (t-1257) | posts.body |
| `topics[].root_more` | bool | `root_text` was cut | posts.body |
| `topics[].root_edited` | bool | The root was edited (Posts); `false` where `root_text` is `""`. The app draws its "edited" mark under the root's text (app.md, Editing a post) | posts.revision |
| `topics[].root_picked_up[]`, `topics[].root_picked_up_by_all` | array, bool | The values and rules of `posts[].picked_up` and `posts[].picked_up_by_all` for the root: `[]` and `false` when the root is not the owner's (The board, Whether the role has it). Read for the page's roots together, not one query a row (t-1906) | post_pickups |
| `topics[].root_files[]` | array | The root's files, in the shape of `posts[].files[]` and the same order; `[]` for a root with none. A thread's entry draws them under `root_text` as the open thread draws them on the root: an image within the entry's width, a row for any other kind (t-775). App only: in a channel's list, not on a Direct page, the app draws the images as small thumbnails instead (An image; t-1753) | files |
| `topics[].repliers` | string[] | Up to three configured roles that replied, latest first, each once | posts.sender |
| `topics[].unread` | bool | The owner is subscribed, and it holds a post that is neither the owner's nor an `event` post newer than the owner's last look; with no `reads` row, any such post makes it unread, and a thread holding only the owner's post is not unread by its posts. A thread the owner marked unread is unread, followed or not (The board, Unread). A standing topic's root, `yardd`'s note that is never shown, never makes it unread | reads, posts |
| `topics[].marked` | bool | The thread holds the owner's unread mark; for a standing topic, a thread inside it does (The board, Unread) | reads |
| `topics[].activity` | array | One entry per role that is working, queued or has the thread (The board, Whether anything is being done), ordered by that state and then the earliest `since`, a tie going to the role the owner's newest post names first | activations, post_pickups |
| `topics[].activity[].role`, `topics[].activity[].since` | string, ms | The role, and when its state began: its job's start for `working`, its queue time for `queued`, its pick-up for `has_it` | as above |
| `topics[].role_machines` | array | Per active role: default, saved override, selected host/generation and sessions with machine/delivery/blocking state, as in thread detail | role placement reads |
| `topics[].activity[].state` | `working`, `queued` or `has_it` | `working` while a job of the role started by this thread runs, else `queued` while one waits to start, else `has_it` | as above |
| `next_before` | integer or null | The cursor for the next page, as above; `null` on the last page. A list that pages ends with "Show older" while it is set, and a press appends the page below it; polling refreshes only the first page, and the older pages held are read again from its cursor, so no thread is dropped or shown twice | as above |
| `unread.count`, `unread.oldest` | integer, integer or null | Only under `work=<slug>` or `general=1`: a channel's read. `count` is every thread in the channel, open or closed and on any page, that is unread by `topics[].unread`'s rule; `oldest` is the root id of the oldest of them, null when none. It is computed over the whole channel, not the page returned, so it does not move as older pages load; a post arriving or a thread being read changes the next read's. An unknown slug gives 0 and null. The New replies pill reads it (t-937) | reads, posts |

The row reads "Seen <n> times in 7 days" from `sightings_7d`, and "Seen once in 7 days" for 1.

### GET /api/topics/{id}

One thread: its root and every post after it. Fixture: `fixtures/threads/*.json`. `{id}` may be any post in the thread, as with `yard read --topic`; the reply names the root. A message's thread in a standing topic (Direct) reads the same way: `{id}` names the message or any post in its thread, and the reply's root is the message, its posts the message and its thread's posts. Since t-1974 every message is its own topic, so this needs no rule of its own (Direct; D-998-1 is replaced by P-13101). A post in no thread: 404. Any thread is readable, the owner subscribed or not. Beside the thread row's fields, `marked` says the thread holds the owner's unread mark, and `mark` is that mark's number, 0 with none: an opening sends it back in `/seen`; for a standing topic it is the newest of the marks inside it.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `kind`, `at`, `last_at`, `from`, `to`, `label`, `keep_list`, `title`, `replies`, `last`, `subscribers`, `last_id`, `last_from` | | As in the thread list | As there |
| `ticket`, `ticket_title`, `work`, `headline`, `sightings_7d` | each or null | As in the thread list | As there |
| `role_machines` | array | Each configured role's selection and active sessions on this root, not the whole Direct conversation or channel | role placement reads |
| `role_machines[].role`, `role_machines[].default_host`, `role_machines[].selected_host` | string | Role, default and chosen machine, separately from any actual session host | role_defaults, role_placements |
| `role_machines[].saved_override` | string or null | Saved thread override or none | role_placements |
| `role_machines[].generation` | integer or null | Saved placement generation, unknown before one exists | role_placements |
| `role_machines[].sessions` | array | Active `{activation, machines}` rows; machine object as specified above | activations |
| `ticket_repo` | string or null | The repo, `<owner>/<name>`, of the thread's ticket; null for a thread about none. The app sends a bare `PR #<n>` there (app.md, Links in a post) | the ticket |
| `question` | object or null | The structured body of a question's root; `null` for any other root | the root's body |
| `question.context` | string[] | Facts the owner needs | question body |
| `question.options[].key` | string | `A`, `B`, … | question body |
| `question.options[].label` | string | The option in a few words | question body |
| `question.options[].recommended` | bool | The asking role recommends it | question body |
| `question.options[].body` | string[] | The option, one string a paragraph, when present | question body |
| `question.options[].for` | string[] | Arguments for | question body |
| `question.options[].against` | string[] | Arguments against | question body |
| `question.recommendation` | string | The recommendation and why | question body |
| `posts[].id`, `posts[].at`, `posts[].sender` | integer, ms, string | Post id, when, who wrote it | posts |
| `posts[].revision`, `posts[].edited` | integer, bool | Revision starts at 1; `edited` is true after an edit. Text and other existing fields keep their shapes | posts.revision |
| `posts[].kind` | `question`, `answer`, `decision`, `alert`, `post`, `event` | Kind | posts.kind |
| `posts[].text` | string | The post. For a question's root, its title; for a standing topic's root, `""` (its note is hidden) | posts.body |
| `posts[].repo` | string or null | The `<owner>/<name>` a repo decision names; `null` on every other post. The app reads a bare `PR #<n>` in a thread with no ticket against it (app.md, Links in a post) | posts.repo |
| `posts[].headline` | string | The post's first line, fitted to 140 bytes (Headlines); for a standing topic's root, the topic's title | posts.body |
| `posts[].detail` | string or null | What `yardd` keeps under "Show the detail" on a card (What `yardd` posts); `null` when none. The console draws it closed, in the fixed-width face, never as Markdown. Only this read carries it: `topics[].last`, the headline, a quote and search do not | posts.detail |
| `posts[].card_rule` | boolean | `true` for a post `yardd` wrote by the card rule, whether or not it has a detail; `false` for every other post and for posts from before cards. The console draws a card's text open and its detail, if any, under "Show the detail"; any other post is drawn as before: its first line is the headline and the rest is the detail. A card with no detail is stored with an empty one, which is how this read knows it is a card | posts.detail is not null |
| `posts[].card`, `posts[].card_text`, `posts[].card_answer` | object, string, object; each or null | A role's card on a question, its text form, and on the answer the owner's press of a button (`console-cards.md`, Reads) | posts.card, posts.card_text, posts.card_answer |
| `posts[].tags` | string[] | Names tagged by this post | posts.tags |
| `posts[].for` | string[] | Its tags and, for a thread root, question or decision, its nonempty addressee first; each name once. A root to all includes `all`; a reply's default addressee does not count | posts.addressee, posts.tags |
| `posts[].fyi` | string[] | Roles informed without starting them; empty when none | posts.fyi |
| `posts[].reply_to` | integer or null | The post this one answers. What it quotes is `posts[].quote` (`console-cards.md`, A quoted post) | posts.reply_to |
| `posts[].folded` | bool | In a stand-up's thread, the post goes under the row "What the roles wrote" (Stand-ups); `false` on every other post | standups, posts |
| `posts[].quote` | object or null | The earlier post of the thread this one quotes, chosen by its writer: a role's `yard post --quote`, the owner's Reply control. `null` when it quotes none (`console-cards.md`, A quoted post) | posts.quote |
| `posts[].quote.id`, `posts[].quote.sender`, `posts[].quote.line` | integer, string, string | The quoted post's id and sender, and its headline or first line cut at 140 bytes | the quoted post |
| `posts[].thread` | integer or null | In a standing topic, the message whose thread this post is in; `null` for a message of the conversation itself, and on every post of any other thread. Always `null` since t-1974 (Direct; D-998-1 is replaced by P-13101) | posts.reply_to, read |
| `posts[].ticket`, `posts[].ticket_title` | string or null | The ticket the post itself names, and its current title; null with no ticket, and the title null for one the console cannot read. A message of a Direct conversation names its ticket with them (app.md, The ticket a thread is about) | posts.ticket, tickets.title |
| `posts[].question` | object or null | For a question, its structured body, as `question` | the post's body |
| `posts[].answered` | integer or null | For a question, its answer's post id | posts |
| `posts[].to` | string or null | For a question, the name it is put to. A question's owner card shows only when this is `owner`. `null` for every other kind | posts.addressee |
| `posts[].picked_up[].role`, `posts[].picked_up[].at` | string, ms | On the owner's post, each role that picked it up and when, oldest first; `[]` on every other post (The board, Whether the role has it) | post_pickups |
| `posts[].picked_up_by_all` | bool | Every role whose pick-up counts has picked the owner's post up; `false` on every other post | post_pickups |
| `posts[].reactions` | array | As "Reactions" under "Screens" says | reactions |
| `posts[].files[]` | array | The post's files, in the order they were added, removed ones included; `[]` for a post with none (Files on a post) | files |
| `posts[].files[].id`, `posts[].files[].name`, `posts[].files[].kind`, `posts[].files[].size` | integer, string, string, integer | The file's id for `GET /api/files/{id}`, its cleaned name, its kind word (`png`, `jpeg`, `webp`, `gif`, `pdf`, `html`, `svg`, `markdown`, `csv`, `json`, `text`) and its size in bytes | files |
| `posts[].files[].width`, `posts[].files[].height` | integer or null | An image's size in pixels; `null` for every other kind | files |
| `posts[].files[].removed` | bool | Removed: listed, not served | files.removed |
| `posts[].files[].missing` | bool | Its bytes are not in `files/`: it reads `missing` and is served 404 | `files/` |
| `activity`, `activity[].role`, `activity[].since`, `activity[].state` | | As in the thread list | activations, post_pickups |
| `continues` | object or null | `id` and `title` of the thread its root points at | the root's reply_to |
| `continued_in[]` | object | `id` and `title` of each thread whose root points at this one | posts.reply_to |
| `ci_failed` | object or null | While the thread's ticket's last record is a `ci_failed` park: `pr` and `pr_url` (each null when no pull request is known), so the console adds its line on merging past a failing check under a question to the owner ("One rule for every card to the owner", the row "A role asks to merge past a failing check"); else null | events |
| `park_offer` | string or null | On a park thread, what the owner's park bar offers (t-618): `plain` (let it continue, hand to a role); `push`, a `workflow_edit` park whose held push is not recorded (send back without the workflow change, hand to a role), unless the held head is already on the remote, which reads as `plain` (the push is done); `unknown`, the same park whose `push.held` was recorded before the remote head was kept, where a ruling is refused (hand to a role only); `close`, a `workflow_edit` park a close opened (hand to a role only, with the note to push to `refs/yard/closed/<ticket>`, D-618-1). Null off a park thread | events |
| `reply_goes_to.lead` | string[] | The roles a reply with no tag and no quote, sent now, goes to (Who gets a post, rules 3 and 4; in a stand-up's thread the chair). The server decides again on write | posts, subscriptions |
| `reply_goes_to.waiting` | string[] | The roles that start as well because their declared wait is on the owner | activations |
| `refs[]` | array | Each ticket named in the thread or filed from it (its `topic` is this thread), once: `id`, `title`, `state`, `made_here` (bool, the ticket's `topic` is this thread), `waits_on_owner` (bool), and `ref`, the text to show (`t-<n>`, or `#<issue>` for a ticket with a GitHub issue). A post names a ticket by `t-<n>`, or by the address of its GitHub issue in a repo yard holds tickets for. A name the store does not hold is left out. Until a ticket records its `topic`, a ticket is filed from the thread when the activation that filed it (`tickets.activation`) has a post or topic of the thread, or the park of a park thread, as its subject (t-900) | tickets, posts |
| `direct_in` | integer or null | For a message's thread in a standing topic, that standing topic's id, so the thread offers Move (Direct); `null` for every other thread | posts |
| `direct_role` | string or null | For a standing topic, a message's thread in one, or an unchannelled topic split from one, that conversation's role: the `to` the app sends on a reply, and the role the thread's place names; `null` for every other thread | posts, direct_splits |
| `direct_split` | boolean | True for an unchannelled topic split out of a standing conversation. Unlike the conversation itself it has an ordinary root | direct_splits, posts |
| `place` | string | Where the thread is, the one string every surface shows (t-1257): `#<slug>` for a channel; `Direct` for a role's standing topic, which is titled by its role; `Direct · <role>` for a message's thread inside one, which keeps its own title; the role's name for another Direct thread (no work, the owner and one role, not a triage note tagging a role); else `General`. A standing topic or an unchannelled split is Direct because `standing_topics` or `direct_splits` records it, whoever else subscribes; only a thread with no such record is Direct by the membership guess, such as one that came to have the two as its only members after it was written | works, standing_topics, direct_splits, subscriptions |
| `reading[].role` | string | A role with an activation running on this thread, or a live session attached. `reading[]` is empty until the tickets that record a running activation's subject and attach a live session land | activations, sessions |
| `reading[].since` | ms | Since when | as above |

The read also gives `model_pick`, `effort_pick`, `model_now` and each post's `model` (Model picks).

`posts` is the root and then every post in the thread, oldest first. The question body's `topic`, `keep_list` and `title` are the summary's `label`, `keep_list` and `title`.

### GET /api/direct/{role}

The owner's Direct threads with one role: a row for every thread with no channel whose subscribers are the owner and that role, by when it started. Fixture: `fixtures/direct/*.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `role` | string | The role | the path |
| `standing` | integer or null | The role's standing topic with the owner (roles.md section 10), which the composer always replies in; always `null` since t-1974, and kept for the installed app (Direct) | posts |
| `topics[].id`, `topics[].title`, `topics[].at`, `topics[].last_at`, `topics[].last_id`, `topics[].last_from`, `topics[].subscribers`, `topics[].root_text`, `topics[].root_more`, `topics[].root_edited`, `topics[].root_files`, `topics[].root_picked_up`, `topics[].root_picked_up_by_all`, `topics[].repliers`, `topics[].unread` | | A thread row, as in `GET /api/topics` | topics |
| `topics[].ticket`, `topics[].ticket_title` | string or null | As in the thread list. A thread's entry names its ticket with them (app.md, The ticket a thread is about) | posts.ticket, tickets.title |
| `topics[].model_pick`, `topics[].effort_pick`, `topics[].model_now` | string or null | As in the thread read (Model picks) | thread_picks, activations |
| `activity` | array | The entries of the `activity` of the role's Direct threads, one per role: `working` first, then the newest `since`, so the row shows the latest; `[]` when none | as a thread's |
| `activity[].role`, `activity[].since` | string, ms | As a thread's | as a thread's |
| `activity[].state` | `working`, `queued` or `has_it` | As a thread's | as a thread's |
| `next_before` | integer or null | Pass as `before` for the next page; `null` on the last. Rows come as `order=started` gives them, 30 to a page | posts.id |
| `unread.count`, `unread.oldest` | integer, integer or null | As a channel's read gives them, over every thread this read lists on any page | reads, posts |
| `threads[]` | array | Each message of the standing topic with a thread, oldest first; always `[]` since t-1974, and kept for the installed app (Direct; D-998-1 is replaced by P-13101) | posts.reply_to |
| `threads[].root`, `threads[].replies`, `threads[].last_at`, `threads[].last_from`, `threads[].repliers` | integer, integer, ms, string, string[] | The message, its thread's post count, its newest post's time and sender, and the roles that wrote in it | posts |
| `threads[].unread` | integer | The thread's posts newer than the owner's seen mark for that thread, the owner's own not counted. An unread mark adds nothing to it | reads |
| `threads[].marked` | bool | The owner marked this thread unread (The board, Unread) | reads |
| `marked` | integer[] | The messages whose thread the owner marked unread, those with no reply too, which `threads[]` does not list | reads |

### Model picks

The owner's model and effort preference for one owner thread (roles.md section 10, "Owner threads"). It chooses the model and effort of the thread's later runs, by the rules there under "The owner's pick".

- A model pick is `auto`, `haiku`, `sonnet` or `opus`; an effort pick is `auto`, `low`, `medium` or `high`. Both are `auto` until set, are kept per thread root, apart from each other, in `thread_picks`, and so survive a restart. In Direct the thread is the message's, so each message's pick is its own. A thread that continues another has its own pick, `auto` until set.
- `POST /api/topics` and `POST /api/topics/{id}/reply` take `model` and `effort`, both optional; one left out keeps what is stored. `POST /api/topics/{id}/model` changes them without a post and takes one or both; `{id}` is any post in the thread. Its auth is a reply's.
- 400, with nothing written, for an unknown value, for `/model` with neither field, and for a pick on a thread the owner did not start or on a standing topic itself.
- `posts[].model`, in the thread read, is `Haiku`, `Sonnet` or `Opus` for a role's post, from the model recorded for the activation that wrote it; a model of none of these names is given by its id. Null when none is stored.
- `model_pick`, `effort_pick` and `model_now` are in the thread read and in Direct's `topics[]` rows. All three are null unless the thread is an owner thread of a role with `owner_threads`: the role the root is addressed to, else its first subscriber with the setting. `model_now` is shown as `posts[].model` is: what a next run that needs no more would take by the rules that start it (roles.md section 10, "Owner threads"): the model the owner picked, or `model` for a pick the role has no entry for; under `auto`, the role's `model` once the thread has moved, has run on it or when its session is from before the setting, else the entry its session took, else the entry `start` names.
- Nav's `direct[].models` is the role's `owner_threads` entries and `opus`, empty when the setting is off. `direct[].efforts` is `low`, `medium`, `high`, and empty when the setting is off or none of its entries has an `effort`. These are independent of the current thread's picks.

### GET /api/tickets

Every open ticket, blocked and held ones included (D-713-1); closed tickets come only on request (t-1189, D-1189-1). With no query the read gives every ticket whose state is not closed, `{"tickets": [...]}`; `?state=open` is the same. The open list stays well under 100 KB where every ticket was over 700 KB.

`?state=closed` gives closed tickets, newest close first (the time of the last `after_merge.done` or `close.requested` by event sequence; ties newest id first, tickets without either event last by id), in a fixed page of 50 read from `closed_order`, so a page costs its 50 rows, not the closed tickets there are, as `{"tickets": [...], "next_before": "t-<n>" or null}`. `next_before` is the page's last ticket while the page is full, else `null`; pass it as `?state=closed&before=t-<n>` for the next page. There is no limit parameter. `repo=<owner/name>` keeps the read to one repository's tickets (t-1706): it combines with `before`, a page is still 50 of that repository's tickets, `next_before` walks them all, and a repository with no closed ticket gives an empty page. A `before` that names an open or unknown ticket answers 404; any other key, a repeated key, an unparsable id, an empty `repo`, or `before` or `repo` without `state=closed` answers 400. The app's Done tab reads the first page when the owner opens it and the next as the list's end scrolls into view.

Why: the full list was 721 KB and up to 3.7 s, nearly all of it closed tickets whose history was read to draw them; the open list's cost grows with the open tickets only. Fixture: `fixtures/tickets.json`, which holds done rows beside the open ones, as the open list and a closed page drawn together.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `tickets[].id` | string | `t-<n>` | tickets.id |
| `tickets[].repo` | string | Repo name | tickets.repo |
| `tickets[].repo_full` | string | The repository as `owner/name`, which the app filters, keeps its choice and asks closed pages by (t-1706) | tickets.repo |
| `tickets[].title` | string | Title | tickets.title |
| `tickets[].group` | `flight`, `parked`, `ready`, `done` or null | The frozen page's segment; `null` for an open ticket that is blocked or held and unclaimed, which no segment shows | `done`: tickets.state `closed`, whenever it closed. `parked`: live claim and last record `parked` or `spend.stopped`. `flight`: live claim otherwise. `ready`: `ready_list` |
| `tickets[].state` | `ready`, `running`, `parked`, `blocked`, `held`, `done` | The state "The Tickets place" draws and filters by | `done`: any closed ticket. `running`, `parked`, `ready`: as `group` `flight`, `parked`, `ready`. With no group: `blocked` while an open ticket blocks it, else `held` while a hold has not ended, else `ready` |
| `tickets[].milestone` | string or null | Its milestone | tickets.milestone |
| `tickets[].milestone_rank` | integer or null | The milestone's place in its repo's order, for the milestone sorts; `null` with no milestone | milestones.rank |
| `tickets[].kind` | `task`, `bug` | Its kind; a sweep reads `task` | tickets.kind |
| `tickets[].pr` | integer or null | The open pull request's number; `null` once closed or before one is opened | `open_pr.done`.pr |
| `tickets[].hold_until` | integer (ms) or null | When its date hold ends; `null` with none | holds.until |
| `tickets[].blocked_by` | string array | Its open blockers, `t-<n>`; `[]` with none | deps (`blocked_by`) |
| `tickets[].external` | object array | The other repos' issues and pull requests it is held on (move.md, section 3): `{url, name, state, checked_at}`, `name` as `<owner>/<repo>#<n>`, `state` one of `open`, `closed`, `merged` (a merged pull request), `checked_at` the time in ms of the last read that worked, an unchanged one included. None is ever `null`; a failed read changes neither `state` nor `checked_at`. `[]` with none, and for a closed ticket | external_holds |
| `tickets[].created_at` | integer (ms) | When it was filed, for a row's age | tickets.created_at |
| `tickets[].host` | string or null | The host of its newest run while `state` is `running`; `null` otherwise | runs.host |
| `tickets[].park` | object or null | While `state` is `parked`: `{taker, reason, cause, since}`, the role or owner that takes it, the reason in words, the park alert's Cause and when it parked; `null` otherwise or with no open park | parks |
| `tickets[].updated_at` | integer (ms) | The time of its latest event, for the "recently updated" sort; its filing time with none | events.at |
| `tickets[].position` | string | Where it is, in a few words; the running members while a group runs (Running members) | `position()` over events, plus the last event's payload; for `done`, `merge.done`.pr |
| `tickets[].tone` | `normal`, `warn`, `bad`, `good` | Colour of the position | `bad`: parked for a reason other than an edge wait; `warn`: parked on an edge (`questions`, `surveyor`); `good`: done |
| `tickets[].labels` | string array | The ticket's labels; `improve` marks one a self-improvement run filed (roles.md section 4) | tickets.labels |
| `tickets[].priority` | `urgent`, `normal`, `low` | The ticket's own level (order.md section 2) | tickets.priority |
| `tickets[].priority_effective` | `urgent`, `normal`, `low` | The level in effect: the highest of its own, its `fixes_main` mark's while its repo's main or release run is red, and that of every open ticket it blocks (order.md sections 3 and 4); its own for a closed ticket | `Store::effective_priorities` |
| `tickets[].priority_by` | string or null | Who set its own level; `null` for a level nobody set | tickets.priority_by |
| `tickets[].priority_why` | string or null | Why, in one line; `null` when none was given | tickets.priority_why |
| `tickets[].priority_from` | string or null | The ticket, `t-<n>`, whose level is in effect when it is neither the ticket's own nor its mark's; `null` otherwise | `Store::effective_priorities` |
| `tickets[].fixes_main` | boolean | Marked as the fix for its repo's red main (order.md section 4); the mark makes it urgent only while main or the release run is red | tickets.fixes_main_at not NULL |
| `tickets[].fixes_main_by` | string or null | Who marked it; `null` when unmarked | tickets.fixes_main_by |
| `tickets[].fixes_main_why` | string or null | Why, in one line; `null` when unmarked | tickets.fixes_main_why |
| `tickets[].summary` | string or null | One plain line, at most 140 bytes, on what the change does for the owner (descriptions.md section 2); `null` for a ticket filed with none: one filed before t-1180, imported, or filed by yard itself. A `null` draws no summary line, never the title again or a placeholder | tickets.summary |
| `tickets[].visible` | boolean | Whether the owner will notice the change; `false` when nobody said, and for every ticket with no summary | tickets.visible |

An open ticket that is blocked or held and unclaimed is in none of the groups: it is listed with `group` `null`.

For a fix in flight, the position says "fixing 1 review finding" or "fixing 2 review findings" when findings are open; otherwise it says "fixing failed CI" when a CI failure is recorded on the head, or "fixing" with neither. It never reports zero findings. The ticket page, system page and status note use the same words; the host is added as before, and past steps do not change.

The app's open count on the Tickets row is the tickets the open list gives, those with `group` `null` included. The app keeps the last count while the read fails.

Priority is shown in two places, both only while `priority_effective` is `urgent`: the "urgent" chip on a Tickets row ("The Tickets place" under "Tickets") and the Priority row in the ticket page's Details ("The ticket page"). The chip's tooltip and accessible name say why, first that applies: the ticket's own `urgent`, "set by <by>: <why>"; its mark, "marked as the fix for main by <role>: <why>"; or the ticket in `priority_from`. No "low" or "fixes main" chip is drawn. The owner can set priority through the session write below (order.md, on priority).

### GET /api/tickets/{id}

One ticket. Fixture: `fixtures/tickets/*.json`. Unknown id: 404. Every ticket the store has gets a detail, listed or not: one closed before today has `group` `done`, and an open ticket that is blocked and unclaimed has `group` `null` and `position` `blocked by t-<n>` (`held` for one only held).

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `repo`, `title`, `group`, `position`, `tone`, `labels`, `priority`, `priority_effective`, `priority_by`, `priority_why`, `priority_from`, `fixes_main`, `fixes_main_by`, `fixes_main_why`, `summary`, `visible` | | As in the list | As in the list |
| `host` | string or null | Host running it | runs.host of the newest run |
| `pr` | integer or null | PR number | `open_pr.done`.pr |
| `pr_url` | string or null | PR link | built from tickets.repo and `pr` |
| `issue` | integer or null | GitHub issue number | tickets.github_issue |
| `issue_url` | string or null | Issue link | built from tickets.repo and `issue` |
| `problem` | string or null | The text under the body's `## Problem` heading (descriptions.md); `null` when the heading is absent | tickets.body |
| `after` | string or null | The text under the body's `## After this` heading; `null` when the heading is absent | tickets.body |
| `intro` | string or null | The body's text before `## Done when` (all of it without that heading); `null` when blank. The page shows it only when `problem` and `after` are both `null` and `has_done_when` is false ("Overview" under "The ticket page") | tickets.body |
| `sections[]` | `{title, text}` | The body's other `## ` sections in its order: every one but Problem, After this and Done when. A line inside a code fence is text, never a heading; `[]` with none | tickets.body |
| `filed_by` | string or null | Who filed it: a role, the owner, a lane, or `yardd`; `null` when nobody was recorded (`unknown` in the store) | tickets.filed_by |
| `body` | string | The whole ticket text as stored | tickets.body |
| `hold` | object or null | The first active start hold, or null: `{kind: "date", until: <timestamp>}`, `{kind: "sighting"}` or `{kind: "issue", issue: <number>}` | holds |
| `holds[]` | object[] | All active start holds in date, sighting, then issue order; empty with none | holds |
| `repo_milestones`, `repo_labels` | string[] | The repo's milestone names in rank order and its labels in use in name order | milestones, tickets.labels |
| `revision` | integer | The ticket's revision: 1 when filed, raised by each text edit, which names it in `at` | tickets.revision |
| `review` | object or null | The review, once one is recorded; `null` before | see below |
| `review.tier` | `small`, `standard`, `deep` | The review's tier | tickets.tier, `tier.raised` |
| `review.tier_words` | string | The tier as the page shows it: `quick`, `standard`, `thorough` | fixed map |
| `review.reviewers` | string[] | Each review job's model, by the `display` of its own entry (models.md: the job's step, at the tier it ran under), else the model id; the family where no model is recorded | jobs.model, jobs.family, `[models]` |
| `review.round` | integer | The newest round: 1 for the first review, one more for each fix round | events |
| `review.findings_open` | integer | Findings still open, across rounds | findings |
| `review.findings_closed` | integer | Findings not open, across rounds | findings |
| `rounds` | integer | Fix rounds so far: one per `fix.done` (review-rounds.md, section 1e) | `position()`'s round count |
| `findings[].id` | integer | Finding id, oldest first | findings.id |
| `findings[].cause` | `implementation`, `regression`, `branch`, `spec_gap`, `test_gap`, `environment`, `older`, `disputed` | Current cause; `implementation` for a finding recorded before causes | findings.cause |
| `findings[].state` | `open`, `closed` | | findings.state |
| `findings[].text` | string | First line of the finding | findings.body |
| `findings[].raised` | integer | Round it was raised in: 0 for a finding of a review before any fix, `n` for one the verify of round `n` added | the first `review.done` or `verify.done` that names it |
| `findings[].closed` | integer or null | Round whose verify closed it (a verify is sent every finding open when it starts, so a retried verify can close one an earlier verify added), or the round in which a settle closed it; `null` while open | `verify.done`, `findings.settled` |
| `round_causes[].round` | integer | The fix round, from 1 | `fix.done`, in order |
| `round_causes[].causes[]` | `{cause, share}` | Each cause of the findings the round's fix was sent, with the fraction of the round it takes: 1/`n` per finding of `n`, by the cause the store holds now. The shares of a round sum to 1; a round sent no findings (a CI fix) has none | `fix.done`.findings, findings.cause |
| `note` | string or null | Why a ready ticket waits, such as a hold | not stored yet (a hold is a role's post today); `null` until it is |
| `done_when` | string[] | The ticket's done-when list | the `## Done when` list in tickets.body |
| `has_done_when` | boolean | Whether the body has a `## Done when` heading, with a list under it or not | tickets.body |
| `phases[].name` | string | `Filed`, then one per entry of a stage: `Build`, `Review round <n>`, `Fix`, `Merged`, or `Closed` for a close with no merge. A stage entered twice is two phases | events, in record order: `claim.done` enters Build, a code or behaviour `review.done` or a `verify.done` enters the round after the fixes so far, each `fix.done` a Fix, `merge.done` Merged; a ticket in flight enters the phase of the step it is at |
| `phases[].state` | `done`, `now`, `parked`, `merged` | `now` for an open ticket's last phase, `parked` for a parked one's | events and `position()` |
| `phases[].from`, `phases[].to` | ms; `to` ms or null | Its span: from its first step to the next phase's start, or to its last step; `to` is null while it is `now` or `parked` | events.at, tickets.created_at for Filed |
| `phases[].outcome` | string or null | In a few words: what it is doing or waits on while `now` ("Held until 2027-01-01", or "Held until 2026-12-25 4:00 pm PST" for a hold that does not end at midnight in the owner's time zone), the park while `parked`, "PR #<n>" for Merged, else its last step that stands out, or its last step | events, holds and `position()` |
| `phases[].steps[]` | activity entries | Each `{at, source, kind, text, post, stands_out, run, finding, reason}`, oldest first: `source` `yardd` or the role, `kind` the event's name, or `filed`, `finding`, or `running` for the step a ticket in flight is at. A review, behaviour, verify or second review job that ran on a family that wrote the change (`job.model_picked` `author_family`, models.md section 3) adds "on a family that wrote the change" to the `text` of the step where it ended; a plan verify on the planner's family adds "on a family that wrote the plan". With none, the line reads as before. `yard ticket show` prints one line per such job, naming the job and model, and its `--json` lists them as `author_family_jobs` | events.name and payload, written by yardd |
| `phases[].steps[].stands_out` | null, `failure`, `park`, `finding`, `action` | Null for a routine step. `failure`: a failed local check, command, CI run (`wait_ci.failed`), merge check or merge. `park`: a park or a spend-brake stop. `finding`: one per finding a review or verify raised. `action`: a role's act with a `by`, such as an unpark, a settle, a place, a stop or a close | events, findings |
| `phases[].steps[].run` | integer or null | Null but on a `failure`: the session run of the job that failed, whose log it links; null for a check job or CI | jobs.key, session_runs.job |
| `phases[].steps[].finding` | `{severity, file, text, resolution}` or null | Null but on a `finding`: `severity` `blocks` (every recorded finding blocks the merge), `file` the path its first line starts with or null, `text` its first line, `resolution` `Open`, `Closed` or `Deferred to t-<n>` | findings |
| `phases[].steps[].reason` | string or null | Null but on an `action`: the ruling, why, reason, decision, note or cause it gave | the event's payload |
| `closed_at` | ms or null | When it closed: its last `after_merge.done` or `close.requested`; null while open, and once a quiet close is reopened | events.at |
| `park` | object or null | The last park, while parked | the last `parked` event |
| `park.step` | string | Step it parked on | `parked`.step |
| `park.reason` | string | Why | `parked`.reason, in words |
| `park.seen` | string | What the conductor saw | `parked`.seen |
| `park.who` | string or null | Who has it: the park's taker, a role or the owner, by name. A moved park names the one it moved to; `null` when no park topic is open | the open `park` topic's addressee |
| `park.unparks` | string or null | `unparks when <trigger>`, on a park a `yard job stop --until` holds (parks.md section 2); `null` on any other | the stop's pending trigger |
| `park.sweep_wait` | `{since, at}` or null | Waiting for the taker's shared sweep: Unix ms when this wait began and its due boundary. A frozen part not yet launched keeps its boundary; an overdue boundary is not rolled forward. Null after launch, lift, close or two clean unhandled runs, for immediate stops, or with the shared sweep off | `stop_waits`, unlaunched `role_batch_members`, and the current stop |
| `blocked_by[]` | array | The tickets this one waits on, `{ticket, title, state}`: `state` is that ticket's `group` as `tickets[]` gives it (`null` for one that is itself blocked and unclaimed). Open ones first, then by id; `[]` with none | deps (`blocked_by`) |
| `blocks[]` | array | The tickets that wait on this one, in the same form and order | deps (`ticket_id`) |
| `question` | integer or null | The open question topic about this ticket, if any | posts (as in needs-you) |
| `decisions[].id` | string | `D-<n>-<k>` | decisions.ticket_id, decisions.n |
| `decisions[].text` | string | The decision in one sentence | decisions.text |
| `decisions[].kind` | `owner`, `team`, `role` | Kind | decisions.kind |
| `decisions[].decided_by` | string or null | Role that decided | decisions.decided_by; `null` for a decision recorded before the column |
| `decisions[].ratified_by` | string or null | Role that ratified | decisions.ratified_by |
| `decisions[].at` | ms | When it was recorded | decisions.at |
| `decisions[].replaced_by` | string or null | `D-<n>-<k>` of the decision that replaced it | not stored yet: always `null` |
| `decisions[].asked` | string or null | The question it answered, as asked: the words stored with an owner's answer, else, for an answer that released a `questions` or `question` park, that park's `seen`. `null` for any other decision, and the page then offers no question | decisions.asked, else the last `parked` before the decision |
| `spend` | object | What the ticket's jobs used: the sum of the values they recorded | jobs of the ticket's runs, every one but a check, ended or running; a running job has given nothing yet |
| `spend.jobs` | integer | How many jobs the sums are over | as above |
| `spend.cost_usd` | number | Cost in USD, estimated or not | jobs.cost_usd |
| `spend.cost_jobs` | integer | How many of `spend.jobs` gave a cost; fewer means the cost is partial ("3 of 5 jobs") | jobs.cost_usd not NULL |
| `spend.no_cost_jobs` | integer | How many of `spend.jobs` ran and ended with no cost given. A job that still runs, or never started, is not counted; a recorded cost of 0 is a cost | jobs.state, jobs.cost_usd NULL |
| `spend.estimated_usd` | number | How much of `spend.cost_usd` is the runner's estimate; a cost with no flag counts as estimated | jobs.cost_estimated |
| `spend.tokens[].kind` | `input`, `output`, `cache_read`, `cache_write` | Kind of token, in that order | |
| `spend.tokens[].total` | integer | Tokens of that kind | jobs.input_tokens, output_tokens, cache_read_tokens, cache_write_tokens |
| `spend.tokens[].jobs` | integer | How many of `spend.jobs` gave that kind; fewer means the total is partial | that column not NULL |
| `jobs_without_session` | integer | How many of the ticket's jobs ran and ended with no session run, checks included: they have no row in `GET /api/tickets/{id}/sessions`. A job that never started, or still runs, is not counted; 0 with none | jobs, session_runs.job |
| `checks_without_session` | integer | How many of those jobs are checks. The rest are model jobs from before yard kept sessions | jobs, session_runs.job |
| `waiting` | object or null | Why the ticket waits now: its open row of `ticket_waits` (worker.md, section 6b); null with none | ticket_waits |
| `waiting.reason` | string | The reason | ticket_waits.reason |
| `waiting.host` | string or null | The host in question | ticket_waits.host |
| `waiting.cause` | string or null | What within the reason held it, such as `t-12 priority` or `memory` | ticket_waits.cause |
| `waiting.detail` | string or null | The refusal's own words | ticket_waits.detail |
| `waiting.since` | ms | When the row opened | ticket_waits.started_at |
| `comments` | object | The ticket's comment thread (Comments on a ticket): `{topic, to, count}`. `topic` is its root, `null` before the first comment; `to` the role the next comment goes to, `null` when the repo has none; `count` the thread's posts, events aside. The posts are read with `GET /api/topics/{id}`, and the thread is in `threads[]` once. Overview draws them with the shared thread message list and composer | ticket_comments, posts, config |
| `merge_hold` | object or null | The ticket's merge hold (move.md, section 3), `{by, why, since}` with `since` in ms; `null` with none | merge_holds |
| `external` | object array | As `tickets[].external` of the list. While it is not empty the held text reads `waiting on <owner>/<repo>#<n>`, parked or not | external_holds |

### GET /api/roles

Built by t-3059: [role-machines.md](role-machines.md), section 9's
placement reads separate selected and actual machines, including unreachable,
waiting-for-machine and stop-pending states. The owner/admin placement writes
are built by t-3058 (Write endpoints). Fields are additive for existing clients;
remote placement remains disabled. The shared machine object is specified above
under "Role machine fields".

Fixture: `fixtures/roles.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `roles[].name` | string | Role name | the keys of the config's `[roles]` tables, and the roles `[repos.<name>] role` names (`Config::role_names`) |
| `roles[].doing` | string or null | The one line the role sets; `null` until it sets one | role_status.doing, set by `yard status --role <name> --doing <s> [--waiting <s>]...` |
| `roles[].machines` | object | Default, saved placements and active machine routes; never execution inferred from a default | role placement reads |
| `roles[].machines.default_host` | string | Chosen default machine | role_defaults |
| `roles[].machines.placements`, `roles[].machines.active` | array | Saved overrides and active activation machine objects, as specified above | role_placements, activations |
| `roles[].since` | ms or null | When it set that line; setting the same line again keeps the time | role_status.since |

### GET /api/roles/{name}

A role's status sheet. Fixture: `fixtures/roles/*.json`. Unknown role: 404.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `name`, `doing`, `since` | | As in the list | As in the list |
| `machines` | object | As in the role list: default, saved placements and active routes | role placement reads |
| `machines.default_host` | string | Chosen default, not an actual process | role_defaults |
| `machines.placements`, `machines.active` | array | Saved overrides and queued/running activation machine objects | role_placements, activations |
| `waiting` | string[] | What it waits on, as the role wrote it; `[]` until it sets any | role_status.waiting |
| `state` | `working`, `idle`, `stuck` or null | As `direct[].state` in `GET /api/nav` ("A role's state"); `null` for a role yard does not run as jobs | activations, config |
| `cause` | `failed`, `timeout`, `waited` or null | Why it is stuck ("A role's state"); `null` unless `state` is `stuck`. The app reads a cause it does not know as plain "Stuck" | activations |
| `idle_since` | ms or null | When its newest job ended, for an `idle` role that has had one; else `null` | activations.ended_at |
| `running[]` | array | Its running jobs, the earliest started first; `[]` with none | activations |
| `running[].subject` | string | What the job is about, in words, at most 140 bytes (below) | |
| `running[].started_at` | ms | When it started | activations.started_at |
| `running[].ticket` | string or null | The ticket `subject` names, for the app to link | activations.ticket |
| `running[].post` | integer or null | The post or thread `subject` names, when it names no ticket; a sweep of one alert gives it beside the ticket | posts.id |
| `queued` | integer | Its jobs that are queued, counted apart from the running ones | activations |
| `posts[].id` | integer | Post id | posts.id |
| `posts[].at` | ms | When posted | posts.at |
| `posts[].sender` | string | The role | posts.sender |
| `posts[].kind` | `decision`, `alert` | Kind | posts.kind |
| `posts[].ticket` | string or null | Ticket it is about | posts.ticket |
| `posts[].lines` | string[] | The body, one entry per line | posts.body split on newlines |
| `posts[].decision` | object or null | For a decision post | |
| `posts[].decision.id` | string or null | Decision id | the first `D-<ticket>-<n>` in the post's body that the decisions table holds; `null` when it names none (a decision with no ticket has no id in the store) |
| `posts[].decision.ratified_by` | string or null | Ratifying role | decisions.ratified_by of that decision |
| `posts[].decision.ratified_at` | ms or null | Stored ratification time in milliseconds; null when unratified | decisions.ratified_at of that decision |
| `lessons[].id` | string | `L-<id>` | lessons.id; live lessons only, by id |
| `lessons[].kind` | `command`, `quirk`, `fact` | Kind | lessons.kind |
| `lessons[].scope` | string[] | Its scopes as written, sorted: `always`, `repo:<owner/name>`, `tool:<name>`, `kind:<subject kind>`, `park:<reason>`, `ticket:t-<n>` | lesson_scopes.scope |
| `lessons[].text` | string | The lesson | lessons.text |
| `lessons[].evidence` | string | What it was learned from: `P-<id>`, `E-<seq>` or `M-<id>` | lessons.evidence |
| `lessons[].created_at` | ms | When added | lessons.created_at |
| `lessons[].last_applied_at` | ms or null | When last loaded into a brief | lessons.last_applied_at |
| `lessons[].replaces` | string or null | `L-<id>` of the lesson it replaced | lessons.replaces |
| `lessons_changed_7d` | integer | Lessons added, rescoped or retired in the last 7 days; a rescope counts once | lessons.created_at, lessons.retired_at |
| `commitments[].id` | string | `C-<id>`; open and fired commitments only, oldest first | commitments.id |
| `commitments[].trigger` | string | The trigger as written | commitments.trigger |
| `commitments[].text` | string | What to do | commitments.text |
| `commitments[].state` | `open`, `fired` | State | commitments.state |
| `commitments[].fired_at` | ms or null | When it last fired | commitments.fired_at |
| `commitments[].repeat` | boolean | Added with `--repeat`: it fires on every match and stays `open` (`docs/design/roles.md`, section 2a) | commitments.repeat |
| `commitments[].fires` | integer | How many times it has fired | commitments.fires |
| `commitments[].tokens` | integer | The sum of `tokens_in`, `cache_read`, `cache_write` and `tokens_out` over the activations its fires started | activations |
| `repo_decisions[].id` | string | `P-<id>`; the role's live `repo` decisions (`docs/design/roles.md`, section 2b), oldest first | posts.id |
| `repo_decisions[].repo` | string | `owner/name` | posts.repo |
| `repo_decisions[].doc` | string | The document the rule belongs in | posts.doc |
| `repo_decisions[].doc_ticket` | string | `t-<n>`: the ticket whose PR writes it | posts.doc_ticket |
| `repo_decisions[].state` | `pending`, `lapsed` | `lapsed` once the document ticket closed unmerged | derived |
| `repo_decisions[].text` | string | The decision | posts.body |
| `repo_decisions[].at` | ms | When posted | posts.at |

The owner changes lessons and commitments only by a note to the role (`docs/design/roles.md`, section 2).

A running job's `subject` (D-1424-1) is what the job has, from these. A thread, post or promise that is on a ticket still reads as itself and links as its own row says; the ticket stands in only when its words are blank:

| The job is about | `subject` | `ticket`, `post` |
|---|---|---|
| a ticket: its stop, its event, or the new ticket | its id and title, "t-924 Pull down to refresh" | the ticket, null |
| a thread | the thread's title | null, its root post |
| a post | the post's headline line | null, the post |
| a promise come due, a repeating one's fire included | the promise's first line | null, null |
| a sweep of alerts | "Checking " and what its alerts cover, each once, comma separated: "stopped tickets", "failed jobs", "open findings", "hosts", "GitHub and CI", "token caps". When no alert's cover is known, the first one's headline | when the sweep holds one alert, its ticket and the alert post; else null, null |
| an improvement run, a status note or the run before one | "Its improvement work", "Its status note", "Its work before a status note" | null, null |
| none of these, or blank words | "Its work" | as the row that applied |

Posts are today's posts sent by the role, of kinds `decision` and `alert`. The sheet's threads with the owner, and their `total`, come from `GET /api/topics?state=any&role=<name>`.

### GET /api/roles/{name}/activations

A role's usage per day in the owner's time zone (`[console] time_zone`) and its activations in those days (`docs/design/roles.md`, section 6). Fixture: `fixtures/roles/*/activations.json`. Query `days`, 1 to 90, default 7; anything else is 400. Unknown role: 404. Cost and unprompted notes are in `yard activation cost` only.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `days[].day` | string | `YYYY-MM-DD` in the owner's time zone; every day of the range, newest first | |
| `days[].activations` | integer | Activations that ended that day | activations.ended_at |
| `days[].tokens_in`, `days[].cache_read`, `days[].cache_write`, `days[].tokens_out` | integer or null | Sums over those activations; `null` when none recorded it | activations |
| `days[].wall_ms` | integer or null | Sum of their wall times | activations.wall_ms |
| `days[].misses_by_role`, `days[].misses_by_others` | integer | Misses marked that day against the role's posts, by the role itself and by anyone else | misses.by, posts.sender |
| `days[].session` | object or null | The long session's recorded day | session_days |
| `days[].session.tokens_in`, `days[].session.cache_read`, `days[].session.cache_write`, `days[].session.tokens_out`, `days[].session.wall_ms`, `days[].session.turns` | integer | As recorded | session_days |
| `rows[].id` | string | `A-<id>`; each activation queued or ended in the range, newest first, so every activation a day's totals count is listed | activations.id |
| `rows[].subject` | string | Its subject as `yard activation list` prints it: `<kind>` or `<kind>:<id>`; `alerts:<batch id>` is a role's fixed 10-minute alert sweep, and `due:S-<part id>` a part of its shared sweep (roles.md section 3). Posts and their fields do not change | activations.subject_kind, subject_id |
| `rows[].ticket` | string or null | `t-<n>` | activations.ticket |
| `rows[].end_reason` | string or null | `settled`, `waiting`, `unsettled`, `timeout`, `failed`, `stopped`, `compacted`, `interrupted` (roles.md, How an activation ends); `null` until it ends | activations.end_reason |
| `rows[].resumed` | bool | Whether it resumed an earlier harness session | activations.resumed |
| `rows[].started_at` | ms or null | When it started | activations.started_at |
| `rows[].tokens_in`, `rows[].cache_read`, `rows[].cache_write`, `rows[].tokens_out`, `rows[].wall_ms` | integer or null | From its job record; `null` when the record lacks it | activations |
| `rows[].machines` | object | Selected and immutable actual route, delivery and blocking state, as specified above | role placement reads |
| `rows[].machines.selected_host`, `rows[].machines.actual_host` | string or null | Actual requires a recorded start; a missing legacy snapshot stays null | activation_placements, role_routes |
| `rows[].stable_hash` | string or null | First 8 hex of its stable part's hash | activations.stable_hash |

The System tab reads `days=7` of this endpoint for each role (not `owner`) and shows one table, "Misses marked, last 7 days": a row per role with the sums of `misses_by_role` and `misses_by_others`. A role whose read failed is left out of the table.

### GET /api/activity

Today's record: yardd's events and roles' decisions and alerts, newest first, without pushes and CI results; `?all=1` returns those too, for debugging. Fixture: `fixtures/activity.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `items[].at` | ms | When | events.at or posts.at |
| `items[].source` | string | `yardd` for its own record, else the posting role | posts.sender |
| `items[].kind` | `merge`, `park`, `main`, `ticket`, `button`, `decision`, `alert`; `ci` only with `?all=1` | Row label and filter | see below |
| `items[].ticket` | string or null | The row opens this ticket | events.ticket_id or posts.ticket |
| `items[].text` | string or null | One line, for a yardd row | written by yardd from the event |
| `items[].role_machines` | array | For a post, its thread's per-role selected placements and active session/delivery/blocking states; empty for a yardd event with no post | role placement reads |
| `items[].post` | object or null | For a role's post: the post, as in `roles/{name}`.posts | posts |

yardd rows come from: owner `ticket.edited`, `ticket.owner_change`, `ticket.priority`, `ticket.merge_hold` and `close.requested` (ticket, naming the owner); `merge.done` (merge); `after_merge.save_unused`, a save on the branch no job laid over, noted when the branch is deleted (merge, t-697); `parked`, `unparked`, `spend.stopped` (park); main turning red or green (main; from the `main_states` record, so it survives a restart); `main.hold_passed`, a marked fix merged through a red main or release run, with who marked it and why (main); `push.done`, `wait_ci.done`, `wait_ci.rerun`, `ci_fix.sent` (ci, with `?all=1` only); and the owner's own writes: posts, answers and button presses (button).

A role's row is one of its `decision` or `alert` posts, and yardd's own alert posts to `owner` show the same way, with source `yardd`; other posts by roles are on the board, not in the activity. A decision post's `decision` is the first `D-<ticket>-<n>` its body names that the store has, with every field `null` when it names none.

### GET /api/status

The payload also includes `github`: entries for `agents` and `reviewer`, each `{app, allowance, routes}`. `allowance` is `{remaining, limit, reset}` with reset in Unix seconds, or null with no current figure. Only the newest complete installation-token `core` response supplies it, and it expires at reset. `routes` contains `{app, method, route, count, caller}` for the last hour, aggregated in SQL, largest count first (ties by app, method, route, caller). `caller` names the part of yard that requested it when known, otherwise null. Retries count; `gh-token` handout rows do not. The sibling `github_callers` and `github_tickets` arrays aggregate across apps and routes for the last hour, with `{name, charged, unchanged, unanswered}`: `charged` counts non-304 responses as a conservative proxy, `unchanged` counts 304s, and `unanswered` counts requests with no response. A null name means unknown caller or no ticket; ticket names are decimal strings. The arrays sort by charged count then 304 count descending, then name. `yard status` text shows the same figures and route counts and explicitly says when no current allowance exists.

The status payload also has `work_in_progress`: `{total, limit, repos}`, where `limit` is null when unset and `repos` maps repo names to counts, including zero for configured repos. Text status shows the same total, limit and per-repo counts. The definition and live setting are in settings.md; this reporting slice does not hold starts.

The whole `yard status` payload (contracts.md, Service): `host`, `paused`, `red`, `running`, `parked` (the ids this host holds that are stopped), `parks` (every parked ticket as `{ticket, reason, taker, since, unparks, sweep_wait}`; `sweep_wait` is `{since, at}` in Unix ms or null, as `park.sweep_wait` on the ticket page), `lanes` (`{in_use, cap}`, the lane cap's count), `builds` and `outage` (`{from, to, text}`, times in ms, or null: the last gap of more than an hour without yardd, shown for 24 hours after it ends; the rule is identities.md, "Sleep and restarts", and `text` is the line `/pause` and `yard status` show). Any reader but a job's token (Passkey, Every read wants a reader). Fixture: `fixtures/status.json`.


Text `yard status` also shows each configured off-host backup push destination's last successful push start time in the owner's time zone, or `never`, and marks a latest failed push while retaining the last successful time. With none configured it says no destination is configured. This adds no field to the status payload; the push and its schedule are in contracts.md, Off-host push.

### Running members

A ticket whose `group` members run at the same time (pipeline.md section 1, "Groups") stays one entry in every list, and no field is added (t-1739, D-1736-1). `position` and `running[].step` name each member whose job is started and not ended, in `members` order, node names with spaces: `check, code review`. A member still waiting for its slot is not named, and one that ended drops out; before any member's job starts they say `waiting to start`, `yard status` lists the id alone and `yard ticket show` has no `running:` line. `running[].host` is the lane's host and `running[].since` the start of the newest job still running, as for one job. `running` in the `yard status` payload stays a list of ids; the command's text adds the names (`running: t-1 (check, code review), t-2`), and `yard ticket show` has a line `running: check, code review` while the ticket is claimed and not parked.

### GET /api/system

Fixture: `fixtures/system*.json`: `system.json` a busy day, with a host whose tickets wait for a lane, `system-quiet.json` nothing wrong, `system-paused.json` paused, `system-trouble.json` every trouble System names, a host not connected and a silent role among them, and `system-quota.json` a subscription that runs out before its reset (Fuel).

| Field | Type | Meaning | Source |
|---|---|---|---|
| `hosts[].role_hold` | object | Per-machine `{failures, held, remedy}`, remedy null unless held and naming that host's resume command | activation_hosts |
| `hosts[].role_members` | object | `{roles, helpers}` alongside lanes; each member distinguishes selected and actual route and current state | role placement reads |
| `hosts[].role_readiness` | string | Explicitly local with tool checks still required, or remote placement disabled; not proof of a passed harness check | configuration |
| `hosts[].last_seen` | ms or null | Latest runtime worker acknowledgement, null when unavailable | worker connection |
| `hosts[].name` | string | Lane host: its key, which `conditions[]` names | slots.host |
| `hosts[].display_name` | string | What the app calls the host: `[hosts.<name>] display_name`, else the key. Every other field that only shows a host (`host`, `on`, `why.host`, `repo_hosts[].host`, `held[].host` of `GET /api/rounds`, the host in a `waits[].condition` there, and text `yardd` words) already carries it (contracts.md, Config) | configuration |
| `hosts[].lanes` | integer | Lane cap | slots.lane_cap |
| `hosts[].lanes_busy` | integer | Lanes in use | the lane cap's own count (contracts.md Service): running tickets and held ones neither parked nor unparked and waiting for a run |
| `hosts[].lanes_held_parked` | integer | Held tickets that take no lane | live claims on that host stopped by `parked` or `spend.stopped`, or unparked with no run started since |
| `hosts[].lanes_released` | integer | Tickets waiting on GitHub's checks without a lane; one waiting at its merge without a lane is not counted here | the claims `lanes_busy` leaves out for it (worker.md section 6a) |
| `hosts[].lanes_at_merge` | integer | Tickets waiting to merge without a lane: on a merge hold or an overlapping ticket, or for a free lane since that wait ended | the other claims `lanes_busy` leaves out for such a wait (worker.md section 6a, "A ticket held at its merge") |
| `hosts[].builds` | integer | Build slot cap | slots.build_cap |
| `hosts[].builds_busy` | integer | Build slots in use | memory: the build cap's count |
| `hosts[].gauges` | object or null | The host's latest reading of its guarded disks (`disks[]`: `path`, `free_gb`, `min_free_gb`, `lanes`, `unreadable`), its memory (`memory`: `total_mb`, `avail_mb`), `mem_pressure`, `cpu_pressure`, and its floors (`min_avail_mem_pct`, `max_mem_pressure`, `max_cpu_pressure`); `null` before its first reading | memory: the worker's heartbeat, or yardd's own reading for a host that runs in process (repos.md section 5) |
| `hosts[].past` | string[] | The guards the host is past by that reading, `disk`, `memory` and `cpu`: it takes no new ticket and starts no build | memory: the reading against its floors |
| `hosts[].cpu_pressure` | object or null | The host's CPU pressure over the last 7 days, sampled at most once a minute: `{median, p90, samples}`; `null` with no sample, as on macOS (repos.md section 5) | cpu_readings |
| `hosts[].connected` | bool | The host can take calls: a host inside `yardd` always, a worker's while it is connected | memory: the worker's connection |
| `hosts[].since` | ms or null | Read with `connected`: when it connected, or when it went away. A host inside `yardd` is connected since this run started (`up_since`); a worker that has not connected in this run of `yardd` has none | memory |
| `hosts[].jobs` | integer or null | The host's job slots: its job cap in effect (worker.md section 6a); `null` for no cap | memory: the job slots' cap |
| `hosts[].jobs_busy` | integer | Job slots in use | memory: the job slots' count |
| `hosts[].waiting.lanes`, `hosts[].waiting.builds`, `hosts[].waiting.jobs` | integer, integer, integer | Tickets whose open row of `ticket_waits` names this host with reason `lane_cap`, `build_slot` or `job_cap`. A row with no host counts on no host | ticket_waits |
| `hosts[].worker` | object or null | `{version, build, refused, threads}`: the worker's version, the `build` its `register` named (worker.md section 2), why `yardd` refused that register (null if it did not), and the `test_threads` its latest `capacity` gave (`threads` null until one does). For a host not connected, the last it sent; `null` if it never sent one in this run, and after a restart of `yardd` only `version` and `threads` are kept. A host inside `yardd` gives `yardd`'s version and build and its own `test_threads` | memory: the worker's `register` and `capacity`; configuration |
| `hosts[].worker_token` | object or null | The host's worker token, when it needs saying: `state` is `not_issued`, `expires_soon` or `expired`, and `days`, the whole days left, comes with `expires_soon` only. `null` when a token is issued with more than 7 days left, and for a host that runs in process. The System page's host row shows one line: "Worker token not issued", "Worker token expires in <n> days" or "Worker token expired", the last in the warning colour | tokens: the `worker:<host>` rows (identities.md (A worker's token on its link)) |
| `hosts[].serves_none` | string or null | What the host's open `host:<name>:serves_none` condition names (parks.md section 1, D-820-1), as "Serves none of <repo> (no clone)" or "(only_marked)", repos joined with ", ": the host is connected with a free lane and has served none of the repos with ready tickets for 10 minutes. `null` while that condition is not open. The System page's host row shows it, "<Host>, takes nothing", in the warning colour | conditions: `host:<name>:serves_none` |
| `repo_hosts[].repo`, `repo_hosts[].host` | string, string | One entry per repo (`<owner>/<name>`) and host with a build that held a slot in the last 7 days: a conductor check or a `yard slot run` command (repos.md section 6), or with a `cache_suspect` or `worktree_build_gb` of its own. Ordered by repo, then host; none gives `[]` | builds |
| `repo_hosts[].checks_per_ticket` | object or null | `{mean, p90}`: the checks each ticket merged in the 7 days ran on this host; `null` when none merged | builds; events `merge.done` |
| `repo_hosts[].check_minutes` | object or null | `{median, p90, base_median, base_p90}`, minutes: a check's own run, and its base run; a pair nothing measured is `null`, and the object is `null` when neither was | builds |
| `repo_hosts[].slot_busy_pct` | number or null | The slot time this repo's builds held over the host's slot time available in the 7 days, percent. Available is the builds cap in effect times how long it was in effect, summed over the 7 days (repos.md section 6); held time counts only up to the cap of its stretch, so it never passes 100; `null` for a host with no cap known | builds |
| `repo_hosts[].slot_wait_minutes` | object or null | `{median, p90}`, minutes: how long a check waited for its slot; `null` with no check | builds |
| `repo_hosts[].build_peak_mem_gb` | object or null | `{median, max}`, GB: the peak of a build's process group's summed resident memory, sampled every second. A failed check's rerun and base run are builds of their own. A build that ended before its first sample is left out; `null` when none was sampled | builds |
| `repo_hosts[].slot_dir_gb` | object[] | `{dir, gb}`: each of the repo's slot directories on the host, as last read; `[]` when not read | memory: the slot directory sizes (repos.md section 3) |
| `repo_hosts[].job_builds.count`, `repo_hosts[].job_builds.slot_minutes` | integer, number | Builds jobs ran through `yard slot run` that their guard claimed, and the slot minutes they held in the 7 days | builds |
| `repo_hosts[].cache_suspect` | integer | Commits a local check on this host passed whose CI then failed a test with no flake record, in the 7 days (repos.md section 6) | events `cache.suspect`, `flake.seen` |
| `repo_hosts[].worktree_build_gb` | object or null | `{median, max}`, GB: the build output a lane worktree held when a job ended, for a repo whose builds belong in a slot (repos.md section 6); `null` when none was measured | jobs |
| `repo_hosts[].test_peak_mem_gb`, `repo_hosts[].test_disk_gb` | object or null | `{median, max}`, GB: the peak memory of a split check's test job, and the size of its test slot's checkout when its result was read, in the 7 days (ci-throughput.md section 7, measure 7); `null` when no split check ran | builds |
| `launching.on` | bool | Launching is on | memory (pause state) |
| `launching.paused_by` | string or null | Who paused: `owner`, a role, `admin` or `red-main`. The console's button is `owner`; `yard pause` is the actor the socket resolves: until tokens are enforced, the `--by` it was given, and `admin` with none | memory |
| `launching.reason` | string or null | The reason the pause was given (`{"reason"}` on the button, `yard pause --reason`): one line, at most 200 bytes. Cleared by a resume. Outlives a restart, as the pause does (settings.md) | memory, restored from the store at start |
| `launching.since` | ms or null | When launching was paused; `null` while it is on. A second pause while paused keeps it. Outlives a restart, as the pause does | memory, restored from the store at start |
| `paused_repos[]` | object[] | `{repo, by, since, reason}`, one per repo whose launching is paused on its own (settings.md (A pause for one repo)), by repo name; `[]` when none. Read only: no button sets or lifts it, and `launching` and `system.state` stay the global pause's | store `repo_pauses` |
| `stalled` | object or null | `{since, step}` when no tick of the dispatcher has finished within the limit: 5 minutes, or twice `[service] tick_secs` when that is longer (D-2603-2). With a tick running, it is set once that tick has run 5 minutes. `null` otherwise, and while paused | memory: the dispatcher's progress |
| `stalled.since` | ms | When the last tick ended, or `yardd`'s start before the first | memory |
| `stalled.step` | string or null | The running tick's step in plain words, as `long_tick.step`; `null` when no tick is running | memory |
| `merging.now` | integer | Tickets at the merge step | the events: in-flight tickets whose position, with no PR read, runs or waits at `merge` |
| `merging.waiting` | integer | Tickets whose reviews all approve and that wait on CI before the merge step | the events: in-flight tickets at the CI wait whose position would be `merge` were CI green on their head |
| `stuck` | integer | Running jobs that started longer ago than `console.stuck_minutes` in force (60 with no value) | jobs: no `state` yet, `started_at` more than `console.stuck_minutes` before now |
| `phases[]` | array | The started, unmerged tickets of every repo that are not stopped, by phase ([Phases](#phases)): always the six, in the order `lane`, `writing`, `review`, `checks`, `github`, `merge` | open tickets' events and open `ticket_waits` rows |
| `phases[].phase` | string | The phase | |
| `phases[].tickets` | integer | Tickets in it now | |
| `phases[].waiting` | integer | Those of them with an open `ticket_waits` row | |
| `phases[].median_ms`, `phases[].longest_ms` | integer or null | How long the waiting ones have waited, from their open row's start to now: the middle one (the upper of two) and the longest; null with none waiting | |
| `stopped` | integer | Started, unmerged tickets that are parked or stopped by the spend brake | the events: the last record |
| `waiting[].ticket` | string | A ticket that waits on someone: parked, or open with a blocker that is not closed; or a ready ticket with no lane. A ticket parked and blocked appears once, as parked | parks, deps, the ready list |
| `waiting[].title` | string | Its title | tickets.title |
| `waiting[].kind` | `owner`, `role`, `blocker`, `ready` | `owner` when the park's taker is `owner`, `role` when it is a role, `blocker` for a ticket that is not parked and has an open blocker, `ready` for a ready ticket (open, no open blocker, no live claim, no hold) not parked. Ordered `owner` first, then `role`, then `blocker`, then `ready`, oldest first in each; the page counts the kinds itself | parks, deps |
| `waiting[].on` | string or null | The taker's name, or the open blockers' ids joined with ", "; for `ready`, the host its open wait names, null with none | the park's taker, deps, ticket_waits.host |
| `waiting[].since` | ms | When the park was written, or when the ticket was filed for a blocker; for `ready`, when its open wait opened, else when it was filed | the park's run of stops, tickets.created_at, ticket_waits.started_at |
| `waiting[].why` | object or null | Why it has not started: its open row of `ticket_waits`, `{reason, host, cause, detail, since}` as the ticket read's `waiting` gives it; null with none, as for a ready ticket before its first tick ("Not looked at yet"). A `paused` row whose pauses are all lifted reads `tick` (contracts.md) | ticket_waits |
| `waiting[].park` | object or null | For `owner` and `role` rows, `{reason, cause}`: `reason` is the park's reason in words, as the ticket read's `park.reason` gives it; `cause` is the park alert's Cause ("A stop's notice": the `summary` of the stopping job's form, else the per-reason cause, else the reason's headline), so the Parked row and the alert's headline name the same cause. `null` for `blocker` and `ready` rows | the park's last stop event |
| `mains[].repo` | string | Configured repo | configuration |
| `mains[].state` | `green`, `red`, `running` | Main's CI | memory (red-main state) |
| `mains[].note` | string or null | "main is red, so merges are held" while main is red, or "main is red; merges are not held" where the repo sets `red_main_holds_merges = false`; "the release run is red, so merges are held" while the repo's release run is red (order.md (A red release run holds merges)); "main is red and the release run is red, so merges are held" while both are; `null` while neither is | memory (red-main and release state) |
| `conditions[].name` | string | An open wait condition (parks.md section 1): `github`, `github:<repo>`, `host:<name>`, `host:<name>:disk`, `host:<name>:memory`, `main:<repo>`, `ci:<repo>` or `ci-queued:<repo>` | conditions |
| `conditions[].role` | string | The role its alert goes to | conditions.role |
| `conditions[].since` | ms | When it opened | conditions.opened_at |
| `conditions[].tickets` | string[] | The tickets waiting on it | condition_holders |
| `conditions[].alerted` | bool | Its alert is written | conditions.alert |
| `conditions[].detail` | string or null | What the alert names: a red main's failed checks, the runs a CI wait is stuck on | conditions.detail |
| `quota[].name` | string | The limit's raw name, the provider's id and the quota's key. It is shown only by a client reading a server without `service` and `limit` | `quota_readings` (Fuel) |
| `quota[].service` | string | The service the limit belongs to, for a reader: the feed's provider `name`, else made from the id (models.md section 2) | `quota_readings.service` (Fuel) |
| `quota[].limit` | string | The limit, for a reader: the feed's quota `label`, else made from the key | `quota_readings.label` (Fuel) |
| `quota[].left` | integer | Percent left; session limits with more than 10% left are omitted | `quota_readings` (Fuel) |
| `quota[].reset` | string | When it resets, in words | `quota_readings` (Fuel) |
| `quota[].resets_at` | ms or null | When it resets; null when the source gives no reset | `quota_readings.resets_at` |
| `quota[].rate_per_day` | number or null | The burn rate, in percentage points a day ("Fuel", The burn rate); null with too few readings | `quota_history` (Fuel) |
| `quota[].at_reset` | number or null | Projected percent left at reset, rounded to a whole number, below zero when it runs out; null with too few readings or no reset | `quota_history` (Fuel) |
| `quota[].runs_out_at` | ms or null | When it runs out, `now` plus `left` divided by the rate in days; null when it lasts, with too few readings or no reset | `quota_history` (Fuel) |
| `backup.last_at` | ms or null | Newest `VACUUM INTO` copy | the backup directory's newest file |
| `backup.target` | string | Where copies go, in words (no path) | configuration |
| `backup.nightly_at` | ms or null | Last nightly push that worked at every destination: the oldest of each destination's last push that worked, null while one has none; null when `backup_push` is empty | `backup_pushed` events |
| `backup.nightly_ok` | bool or null | Whether the latest push worked at every destination; null when `backup_push` is empty | `backup_pushed` events |
| `passkeys[].id` | integer | The passkey's row id, as `POST /api/passkeys/{id}` takes it; no key material | owner_credentials.id |
| `passkeys[].label` | string | The passkey's label | owner_credentials.label; live passkeys only, newest first |
| `passkeys[].kind` | `built_in`, `separate`, `unknown` | Built into the device it was made on, or a separate key or another device | the transports stored in owner_credentials.passkey at enrolment: `built_in` when they include `internal`, `separate` for any others (a phone used through the hybrid flow included), `unknown` when it holds none |
| `passkeys[].created_at` | ms | When it was registered | owner_credentials.created_at |
| `passkeys[].last_used_at` | ms or null | When it last signed | owner_credentials.last_used_at |
| `recorded_answers[].decision` | string | The answer's decision, by its name, as the retract endpoint takes it (`D-<ticket>-<n>` or `D-P<topic>-<n>`). The list holds every answer a role recorded in the owner's name that is `pending` or holds, whatever its age, and the others recorded in the last 30 days by `recorded_at`, retracted ones included; newest recorded first, with no cap (identities.md section 4a) | decisions |
| `recorded_answers[].text` | string | The owner's words, quoted | decisions.text |
| `recorded_answers[].role` | string | The role that recorded it | decisions.recorded_by |
| `recorded_answers[].said_at` | ms | When the owner said it | decisions.said_at |
| `recorded_answers[].recorded_at` | ms | When the role recorded it | decisions.at |
| `recorded_answers[].topic` | integer or null | The topic it answers, as its root post | decisions.topic |
| `recorded_answers[].retracted` | bool | The owner retracted it | decisions.retracted_at |
| `recorded_answers[].holds` | bool | `state` is `holds`: it is live (not `pending`, `used`, `expired`, `ended` or retracted) and no later owner answer is on its subject, console or in session, by when the owner said it. The same rule `yard read --decisions` marks by (identities.md section 4a) | decisions, decision_events, posts |
| `recorded_answers[].asked` | string or null | What the owner was asked, in the words used (`--asked`, or filled from the question); null on a record written before records had lives | decisions.asked |
| `recorded_answers[].covers` | string or null | The action, its target and any bound the answer covers; null on a record written before records had lives | decisions.covers |
| `recorded_answers[].life` | string | `once`, `until` or `standing` | decisions.life |
| `recorded_answers[].until` | ms or null | The time an `until` record holds to; null for any other life | decisions.until_at |
| `recorded_answers[].ends_when` | string or null | The event that ends a `standing` record, in the owner's words | decisions.ends_when |
| `recorded_answers[].keep_list` | string or null | The keep-list item it approves: once confirmed, or at once and for its recorder only when no other role is to act on it (identities.md section 4a) | decisions.keep_list |
| `recorded_answers[].state` | string | `pending`, `holds`, `used`, `expired`, `ended`, `replaced` or `retracted`, read now. A `pending` one counts in `GET /api/nav`'s `needs_you` and shows "Confirm" and "Not what I said"; one that holds shows "Not what I said" and "End"; any other shows no button | decisions, decision_events |
| `recorded_answers[].for` | array of strings | The roles that must act on it (`--for`), each alerted | decisions.for_roles |
| `trouble[].kind` | `unstarted`, `untriaged`, `push`, `backup_push`, `backup_push_stale` | `unstarted`: a role's posts started nothing. `untriaged`: a thread the owner started with no `to` is still unplaced and no role is tagged in it an hour after it opened. `push`: a device's notifications are failing. `backup_push`: the last nightly push to a destination failed. `backup_push_stale`: no nightly push has worked at any destination for 25 hours | configuration, posts, triage_notes, push devices, backup pushes |
| `trouble[].role` | string or null | `unstarted`: a role with `activations` on and no `max_tokens_per_day` that has posts to it which started nothing; a role with none is left out. `untriaged`: the triage role. Every other kind: `null` | configuration, posts |
| `trouble[].count` | integer | `unstarted`: posts to it from anyone but the owner that started no activation and still count: a post stops counting once the role writes any later post in that post's topic. `untriaged`: 1. `push`: the devices failing. `backup_push`: the destinations whose last push failed. `backup_push_stale`: 1 | posts, push devices, backup pushes |
| `trouble[].since` | ms | `unstarted`: when the first of them was written. `untriaged`: when the thread opened. `push`: when the longest-failing device began to fail. `backup_push`: the earliest, over the failing destinations, of the first failure since the last push that worked. `backup_push_stale`: the last push that worked, or the first push when none has | posts.at, push devices, backup pushes |
| `trouble[].topic` | integer or null | `untriaged`: the thread, as its root post. Every other kind: `null` | posts |
| `running[].ticket` | string | A ticket with a job running or a lane held and not parked: each ticket taking a lane, on every host, and each waiting on GitHub's checks without one; not one waiting at its merge without a lane | the lane cap's own count, as `hosts[].lanes_busy`, with `hosts[].lanes_released` |
| `running[].title` | string | Its title | tickets.title |
| `running[].group` | string | Its group (System, "A group"): the words of its title before its number when the title reads `<words> <n>: <rest>`, else its repo's name | tickets.title, tickets.repo |
| `running[].step` | string | Where it is, in a few words, as `tickets[].position` says it for a ticket in flight; every running member of a group (Running members) | `position()` |
| `running[].host` | string | The host it runs on | slots.host |
| `running[].since` | ms | When its newest job still running started; else its newest run; else its last record | jobs.started_at, runs.started_at, events.at |
| `running[].stuck` | bool | A job of the ticket that has not ended started longer ago than `console.stuck_minutes` in force: the ticket `stuck` counts. The page names it in Needs attention and opens it | jobs: no `state` yet, `started_at` more than `console.stuck_minutes` before now |
| `roles_running[].role` | string | A role with an activation running: one entry per running activation, oldest first | activations |
| `roles_running[].topic` | integer or null | The thread it works in, as its root post: its subject's topic or the topic of its subject post; `null` for an activation no thread started | activations.subject |
| `roles_running[].title` | string or null | That thread's title; `null` with no thread | posts |
| `roles_running[].machines` | object | Immutable actual route and selected snapshot, delivery and blocking state, as specified above | role placement reads |
| `roles_running[].machines.selected_host`, `roles_running[].machines.actual_host` | string or null | Actual requires recorded start and a route; legacy rows with no route stay null | activation_placements, role_routes |
| `roles_running[].since` | ms | When it started | activations.started_at |
| `version` | string | The version of `yardd` | the build |
| `up_since` | ms or null | When this run of `yardd` started; null before any run is recorded | yardd_runs.started_at |
| `deployed` | object or null | `{at}`: when the running version was deployed, the `started_at` of the earliest run with that version; null as `up_since` | yardd_runs.version, yardd_runs.started_at |
| `draining` | object or null | `{jobs}` while a deploy of yard is at its drain step (worker.md section 9a): no new job or build starts, and `jobs` is how many started jobs it waits for. Each job counts once, on every host and review worker; a check, which runs on through the deploy, a queued job and a role's helper job do not count. Null at every other step and with no deploy | store `deploys`, jobs |
| `db_bytes` | integer | The database's size in bytes | the store's pages |
| `silent[].role` | string | A silent role (System, "A silent role"): a post it was sent has waited longer than `[console] silent_minutes` with no later post from it in any thread and no later use of its token (a command over the socket) (t-832). An owner's reply does not count against a role it did not go to (t-3019). Oldest first | posts, subscriptions |
| `silent[].since` | ms | When the oldest such post was written | posts.at |
| `start_command` | string or null | `[console] start_command`, the command that starts `yardd`; null with none set, and the page then names no command | configuration |

With no subscription visible in the quota read, `quota` is `[]` and the app shows "Not known". Session limits with more than 10% left are omitted; at 10% or less they are served. Other limits are always served. Readings, history and model picks still use session limits. `quota[]` is ordered by `service`, ignoring case (names that differ only in case stay apart, so each one's limits are together), and within a service by the limit's length: session, daily, weekly, monthly, then any other by `limit`. The length is read from the key's part after the last ":", in any case. The order does not move with use. System lists each open condition with its age, its role and how many tickets wait on it, and says "None" when there is none.

System states each `unstarted` entry at the top as "<Role> has no daily budget: <count> posts to it since <time> started nothing." It leaves the list when its count reaches zero or the role gets a `max_tokens_per_day`. System states each `untriaged` entry at the top as "<Role> has not placed a thread you started at <time> or brought anyone in.", linking to the thread. It leaves the list once the thread is placed (its `work` is set or a placement `event` exists, so `--general` counts) or a role is tagged in it (a reply from the triage role alone does not clear it, and a duplicate, which is not placed, stays); it opens no thread and does not repeat. `system.state` does not change for either.

System shows each passkey with its kind in words: "Built into this kind of device", "Separate key or another device" or "Not recorded". Whenever one is live it offers "Add another passkey", which opens `/enrol`. An enrolment code comes from `yard owner enroll` on the host or, once built, from a signed-in device (Passkey, A code for another device): there it is issued only after a fresh passkey assertion for that request, even with `signed_writes` off, and never to a session alone, so a stolen session cookie cannot become a passkey.

### GET /api/rounds

Fix rounds and their causes over the tickets whose `merge.done` is in the last `days` days (review-rounds.md, section 1e). Fixture: `fixtures/rounds.json`. `?days=<n>`, a whole number from 1 to 90, default 7; any other `days` answers 400. System reads it only for its "Rounds and waits" fold ([Rounds and waits](#rounds-and-waits)), and the paragraphs below on what System shows of it are what that fold holds.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `tickets` | integer | Tickets counted | `merge.done` in the window |
| `per_ticket[].rounds` | `0`, `1`, `2`, `3`, `4+` | Fix-round bucket, as a string | |
| `per_ticket[].tickets` | integer | Tickets with that many fix rounds | `fix.done` per ticket |
| `fix_ci_rounds` | integer | Rounds at the `fix_ci` node of the tickets counted: each `fix.done` of node `fix_ci`, each `fix_ci.flake` and each `fix_ci.blocked` is one (ci-throughput.md, section 7, measure 3). Over `tickets` it is the rounds per merged ticket | `fix.done`.node, `fix_ci.flake`, `fix_ci.blocked` |
| `by_cause[].cause` | string | A finding cause | findings.cause, NULL read as `implementation` |
| `by_cause[].rounds` | number | Fix rounds given to the cause, one decimal place: a round sent `n` findings gives 1/`n` to each one's cause. Most rounds first | `fix.done`.findings |
| `by_cause[].share` | integer | The cause's share of every fix round in the window, in whole percent. A round sent no findings (a CI fix) counts in the whole and in no cause, so the shares may sum to less than 100 | as above |
| `description_notes[]` | `{filer, notes}` | Missing-part notes sent in the window, per filer, most first (descriptions.md, section 3); by note time, not by merge | posts |
| `park_moves[]` | `{reason, from, to, moves}` | `yard park move` per reason and pair of roles in the window, most first (parks.md, section 5) | `park.moved` |
| `parks[].reason` | string | A park reason. Most parks first (parks.md, section 5). A `spend.stopped` is no park here | `parked`.reason |
| `parks[].count` | integer | Parks with the reason that began in the window, on a merged ticket or not; by park time, as `description_notes`. A second `parked` record while the ticket is parked is the same park | as above |
| `parks[].median_secs` | integer | Median length, whole seconds, nearest rank: from the `parked` record to its `unparked`, `close.requested` or `after_merge.done`; an open park runs to now | `unparked`, `close.requested`, `after_merge.done` |
| `parks[].p90_secs` | integer | 90th percentile length, as above | as above |
| `parks[].repeat_share` | integer | Repeats over `count`, whole percent as `by_cause[].share`: a repeat is a park whose ticket had an earlier, ended park with the same reason, at any time | events |
| `parks[].total_secs` | integer | The lengths summed, whole seconds, as `median_secs` measures each: the ticket-hours parked with the reason (`ci_failed`'s is measure 3 of ci-throughput.md, section 7) | as above |
| `waits[].condition` | string | A wait condition (parks.md, section 1). Longest open first | condition_spans.condition |
| `waits[].opened` | integer | Times it opened in the window; a span counts whole in the window it opened in, one that opened before the window is not counted (parks.md, section 5) | condition_spans.opened_at |
| `waits[].open_secs` | integer | Whole seconds the spans that opened in the window were open, each to its close or, if open, to now, even past the window's end; nothing is clipped | condition_spans |
| `waits[].peak_tickets` | integer | The most tickets it held at once, over the spans that opened in the window, each its own peak; never a peak from before the window | condition_spans.peak_tickets |
| `waits_from` | ms | Where the wait record starts for this window: the latest of the window's start, the time `condition_spans` was added and the time the daily delete last cut at. No wait time before it is counted | migrations.applied_at, condition_spans_cut |
| `held[].reason` | string | Why tickets waited, a reason of `ticket_waits` (worker.md, section 6b). Largest `total_secs` first | ticket_waits.reason |
| `held[].host` | string or null | The host in question; null when the reason names none | ticket_waits.host |
| `held[].tickets` | integer | Distinct tickets that waited for it in the window | ticket_waits.ticket |
| `held[].total_secs` | integer | Whole seconds waited, each stretch clipped to the window and an open one counted to now | ticket_waits.started_at, ended_at |
| `held[].median_secs` | integer | Median clipped stretch, nearest rank | as above |
| `held[].p90_secs` | integer | 90th percentile clipped stretch, nearest rank | as above |
| `held[].peak_tickets` | integer | The most tickets waiting for it at once in the window | as above |
| `held[].lane_secs` | integer | The part of `total_secs` spent by tickets whose claim held a lane | ticket_waits.holds_lane |
| `unseen_secs` | integer | Whole seconds from `held_from` to now that no run of `yardd` recorded (from its first tick to the last time it was seen) | yardd_runs |
| `blocked[].ticket` | string | A ticket that blocked others in the window (parks.md, section 5a). Longest `sole_secs` first | ticket_blocks.blocked_by |
| `blocked[].title` | string | Its title | tickets.title |
| `blocked[].state` | string | Its state now | tickets.state |
| `blocked[].tickets` | integer | Distinct tickets it blocked in the window | ticket_blocks.ticket |
| `blocked[].total_secs` | integer | Whole seconds of its rows, each cut to the window and to `blocked_from`, an open one counted to now | ticket_blocks.started_at, ended_at |
| `blocked[].sole_secs` | integer | The part of `total_secs` in which it was the blocked ticket's only open blocker: an upper bound on what a new cut would win back | as above |
| `blocked_from` | ms | Where the record of `blocked[]` starts for this window: the latest of the window's start and one mark, set by the migration and moved forward only by the daily delete | ticket_blocks_from |
| `held_from` | ms | Where the record of `held[]` starts for this window: the latest of the window's start, the first run's start and the time the daily delete last cut at | yardd_runs, ticket_waits_cut |
| `unassisted.count` | integer | Tickets merged in the window with no park and no hand between claim and merge (parks.md, section 5 lists the records that count as a hand, a role's decision post among them) | events and decision posts between the first `claim.done` and `merge.done` |
| `unassisted.total` | integer | Tickets merged in the window, as `tickets` | `merge.done` in the window |

System shows `by_cause` over the last 7 days as one table, "Fix rounds by cause, last 7 days": cause, rounds, share; with no fix round in the window (every `per_ticket` bucket but `0` empty) it says "No fix rounds in the last 7 days."; with rounds but an empty `by_cause` (each was a CI fix sent no finding) it says how many tickets needed fix rounds and that none has a cause.

System puts "Merged with no help, last 7 days: <count> of <total>" beside that table (parks.md, section 5), then "Parks, last 7 days" (reason, parks, median, 90th percentile, repeated) and "Wait conditions, last 7 days" (condition, opened, time open, most tickets), each "None." when empty. Durations print as minutes or hours. When `waits_from` is later than the window's start, the waits table says "since <date>".

Before it, System shows "Where waiting went, last 7 days" from `held[]`: reason (with "on <host>" when it names one), tickets, total, median, 90th percentile, most at once and holding a lane, largest total first, then a last line "Not recorded" with `unseen_secs`. With `held[]` empty it says "No ticket waited in this window." and the time not recorded. When `held_from` is later than the window's start, the heading says "since <date>". A note under it links to the parks report, since parked, held and blocked tickets are not in the table.

Under it, System shows "Blocked on a ticket, last 7 days" from `blocked[]`: blocking ticket (its id, linking to it, and title), state, tickets, total and "Only blocker (upper bound)", "None." when empty. It shows ten rows; when `blocked[]` has more, a "Show all <n>" button under the table opens the rest in place from the rows already read, and "Show fewer" puts it back. The open state is the page's alone and is not kept. When `blocked_from` is later than the window's start, the heading says "since <date>".

## Write endpoints

Every write is `POST` with `Content-Type: application/json`. `yardd` refuses any other content type with 415, so a page on another origin cannot send one without a CORS preflight, which `yardd` never grants. The reply is `{"ok": true, "text": "<what happened>"}` or `{"ok": false, "error": "<why>"}` with a 4xx status. The app shows `text` or `error` in a toast and refetches. In fixtures mode the app sends nothing and shows "fixtures: nothing was sent".

The native app keeps an update-refused write pending (t-2412). An error code `deploying`, or a 409 with the deploy refusal's text saying the deploy is not finished and nothing was done, means that request made no change. The app keeps the exact body and files, shows "Yard is updating. Your write is kept and will be sent automatically.", and tries again after 1, 2, 4, then at most 5 seconds between attempts until accepted. It never treats an arbitrary 409 as an update: a stale answer, confirm or revision conflict gets its usual handling. An accepted write is not sent again. A lost response is not permission to retry: the existing read-back rule (A send that got no answer) still applies. An older `yardd` that accepts posts without this refusal needs no special path. The server-wide refusal is built (t-2413): until a deploy is kept, every console write gets that 409 before admission or any recording, uploads and sign-in included. Reads still answer without seen or delivered marks. The break-glass pages show the refusal and leave the owner to press again; the deleted post-and-answer page is not recreated.

The deleted post-and-answer page is not recreated. The three break-glass pages do not resend a refused press: they show the refusal and the owner presses again (D-2412-1).

Every topic write is a post from `owner`, made under the board's rules (contracts.md, Board), so the console and `yard post` can never disagree about who may write. `POST /api/app-reports` is no topic write of the owner's: its post is from `yardd` (The app's reports).

Outside GitHub drafts (`identities.md`, Outside GitHub drafts) are the exception to typed yes/no replies: only the explicit **Post it** option, with no added words, authorizes posting the immutable stored draft. The normal keep-list answer protection applies. Replies, closed questions and role-recorded answers send nothing. Yard reports the posted link, manual fallback or uncertain-outcome warning in the same thread; the result starts the asking role. A pending approval and send-intent/completion fences appear as service-only thread events. A draft with an uncertain outcome is never retried automatically.

| Endpoint | Body | Effect |
|---|---|---|
| `POST /api/topics/{id}/reply` | `{"text": "..."}` | Writes a `post` from `owner` in the thread of post `{id}`. The app sends it without a confirm sheet; an answer asks first. With `signed_writes` off, a reply of only yes or no also answers the open keep-list question it replies to, in the same transaction (identities.md section 4); `text` then says so. Takes optional `model` and `effort` (Model picks). Replies `{"ok": true, "text": ..., "post": <id>}` |
| `POST /api/tickets/{id}/edit` | `{"at": <revision>, "title"?: "...", "body"?: "...", "running"?: true}` | Session write: edit the open ticket as `owner`, with the CLI's title limit. Replies with `revision` and `text`; a no-op records nothing. A stale revision answers 409 `stale` with current `revision`, `title`, and `body`; a running job answers 409 `confirm` unless `running` is true, warning that the job keeps its old text. A closed ticket answers 409 `closed`. A change records one `ticket.edited` event shown in Activity. |
| `POST /api/tickets/{id}/priority` | `{"level": "urgent" or "normal" or "low", "why"?: "..."}` | Session write as `owner`; urgent needs a reason, and an owner-set level is changed only by the owner. |
| `POST /api/tickets/{id}/milestone` | `{"milestone": "<name>" or null}` | Session write; an unknown milestone is 400, never created. |
| `POST /api/tickets/{id}/labels` | `{"add": [...], "remove": [...]}` | Session write; the batch applies atomically. |
| `POST /api/tickets/{id}/hold` | `{"until": "YYYY-MM-DD"}`, `{"merge_only": true, "why": "..."}` or `{"clear": true, "confirm"?: true}` | Action write. Clearing active start or external holds first answers 409 `confirm` with their reasons, or that none was recorded; confirmed plain clear removes those holds but leaves the merge hold intact, and notifies the repo's role once if it is configured. `merge_only` with `clear` confirms and clears only the merge hold and notifies its setter if it is a configured role. A missing recipient or a refused notice does not prevent the clear. |
| `POST /api/tickets/{id}/close` | `{"reason": "wont-do" or "duplicate" or "split" or "abandoned", "text"?: "...", "into"?: "t-<n>", "confirm"?: true}` | Action write. Duplicate needs `into`. A running job or open PR first answers 409 `confirm`; confirmation requests the normal close, preserving work before removal and never merging. |
| `POST /api/tickets/{id}/comments` | `{"text": "...", "seen": <post id> or absent, "model": "auto|haiku|sonnet|opus" or absent, "effort": "auto|low|medium|high" or absent, "files": [<file id>, ...] or absent, "tags": [<role>, ...] or absent}` | A session write (Comments on a ticket): a `post` from `owner`, carrying the ticket, to the role of the ticket's repo, in the ticket's one comment thread. Replies `{"ok": true, "text": ..., "topic": <root>, "post": <id>}` |
| `POST /api/topics/{id}/model` | `{"model": "...", "effort": "..."}`, either or both | Changes the thread's pick with no post (Model picks). A session write |
| `POST /api/questions/{id}/answer` | `{"option": "A"}` | Answers a question with one of its options: writes an `answer` from `owner` to the asker whose text is the option's key and label. The role records the decision (`yard answer`), which unparks the ticket. An answer in words is a post in the thread, and only a typed yes or no is recorded as an answer (the reply row above) |
| `POST /api/questions/{id}/close` | `{"text": "...", "files": [<id>, ...]}` | A session write, never a signed one: it cannot approve anything. Closes a question to the owner with only a note, any that a dismiss takes: with options, with a form card, with `keep_list` or without, on a ticket or not; a recorded answer's confirm card is not one and keeps its own buttons. `text` is required and not blank, `files` optional, both under a reply's limits. One transaction writes, in this order, `yardd`'s card-resolved event "Closed by the owner with a note" and the owner's `post`, a reply to the question addressed to its asker; if either fails neither is written. What it does to the thread and whom it starts: Kinds, `question`. Replies `{"ok": true, "text": "Closed with a note", "post": <post id>}`; 400 for a blank note, 404 for no such post or one that is not a question to the owner, 409 for a question already answered, dismissed, withdrawn or closed, and then nothing is written, so the same write sent twice writes one post |
| `POST /api/roles/{name}/notes` | `{"text": "..."}` | Writes a `post` from `owner` to `{name}`, which opens a thread; an alias of `POST /api/topics` with `to`. Replies `{"ok": true, "text": ..., "topic": <id>}` |
| `POST /api/topics` | `{"text": "...", "work": "<slug>" or null, "to": "<role>", a list of roles, or null, "tags": [], "continues": <topic id> or null}` | Starts a thread (The board, The owner as a participant). `to` with `work` is refused with 400, and an unknown role is 400 with nothing written. Takes optional `model` and `effort` (Model picks). `continues` names a thread the owner can read: it is stored as the new root's `reply_to`, the plain pointer a root may carry, and an `event` in the old thread says where it continues |
| `POST /api/topics/{id}/reply` | `{"text": "...", "reply_to": <post id> or null, "tags": [], "seen": <post id>, "to": <role> or null}` | `reply_to` names the post the reply quotes, a post in the same thread, else 400. `to` is sent only inside a Direct conversation, as the thread's `direct_role`; `yardd` stores any post in a standing topic as addressed to its role whatever `to` says, so an old client's reply with no `to` is narrowed too (t-1147), and a `to` on a reply in any other thread is refused. `seen` is the newest post of the thread the owner had read, as `yard post --seen` (contracts.md, Board). While the thread holds a later post that is not an `event` and not the owner's own, 409 `{"error": "stale", "newer": [...], "seen": <newest id>}`, `newer` the posts after `seen` in the JSON shape of `yard read --topic`, and nothing is written. A `seen` that names no post or one in another thread is 400. The console does not send `seen` yet |
| `POST /api/app-reports` | `{"id": "...", "text": "..."}` | The app's report of how it ended: a thread from `yardd`, not from the owner (The app's reports). A session write. Replies `{"ok": true, "text": "Report taken", "topic": <id>}`; 400 for an empty `id` or one over 64 bytes, an empty `text` or any other field; 409 while `[console] app_reports` is not set |
| `POST /api/topics/{id}/place` | `{"work": "<slug>"}` or `{"general": true}` | `yard topic place` by `owner` |
| `POST /api/topics/{id}/title` | `{"title": "..."}` | `yard topic rename` by `owner`. 400 `title` when empty, over 120 bytes or more than one line |
| `POST /api/posts/{id}/edit` | `{"at": <revision>, "text": "..."}` | Replaces only the owner's eligible post text. Session write; Post edits defines protection, conflicts and history |
| `POST /api/topics/{id}/subscribe`, `POST /api/topics/{id}/unsubscribe` | `{}` | `yard topic subscribe` and `yard topic unsubscribe` by `owner` (The board, Subscriptions). Unsubscribing a thread the owner is not subscribed to changes nothing |
| `POST /api/topics/{id}/seen` | `{"post": <post id>}`, with or without `"mark": <number>` | Records the owner's last look at the thread in `reads`. The post only moves forward: a lower id is accepted and leaves it. `mark` is the `mark` of the thread read the sender shows when the thread is opened, and the write clears an unread mark numbered up to it, so a mark made after that read stays. A look that is no opening, such as a post read on screen, sends 0 and clears no mark. With no `mark`, as an older app sends, the write clears the mark, even when the post does not move. 400 for a post not in the thread, 404 for no such thread. A session write |
| `POST /api/topics/{id}/unread` | none | Marks the thread unread for the owner (The board, Unread). `{id}` is any post in the thread; a message's id, or a post's in its thread, inside a Direct conversation marks that message's thread. A thread with no `reads` row gets one, the owner is not subscribed, and a repeat changes nothing. No notification, role start or event. No body is needed; an empty JSON object is taken. 404 for no such thread, 409 (`standing`) for a standing topic. A session write |
| `POST /api/seen?in=<work slug, "general" or "role:<name>">` | none | Marks every thread the owner is subscribed to, and every thread marked unread, in that channel or role's page read: each one's `reads` row moves to its newest post, under the same only-forward rule, and its unread mark is cleared. Returns `{"marked": <n>}`, `n` the threads whose `reads` row moved (it was behind the newest post, or the thread was unread, a marked one included), so a repeat call returns 0 (D-937-1). Several marked threads inside a Direct conversation each count, and the rest of the conversation counts one when anything else in it was unread. No body is needed; an empty JSON object is taken. 400 with no `in`, 404 for no such channel or role. A session write |
| `POST /api/seen?in=inbox` | `{"through": <post id>}`, with or without `"mark": <number>` | Recent's "Mark all read" (t-1521). `through` is the newest post id the sender's `GET /api/inbox` read held. Marks every thread in the owner's Unread list (`GET /api/inbox`, `unread`) as it stands when the write runs, not only those the sender had loaded, Direct conversations and the threads inside them included, in one transaction: each one's `reads` row moves to its newest post at or before `through`, under the same only-forward rule. A thread in `needs` is not touched, and no question or alert is dismissed or changed. `through` limits posts only: a later post stays unread. `mark` is the Inbox read's `mark`: each listed thread's unread mark numbered up to it is cleared and the thread counted in `n`, followed or not, and a mark made after that read stays; with no `mark`, as an older app sends, every mark on a listed thread is cleared. Every reaction on a marked thread is cleared up to the write, whenever it came, as a channel's Mark all read and opening a thread do; so a thread unread only for a reaction clears, and one with a later post keeps the post unread and loses its reaction mark (D-1521-1). Returns `{"marked": <n>}`, `n` the threads whose `reads` row moved or whose reaction or unread mark cleared, so a repeat call returns 0; threads inside a Direct conversation count as in the row above. 400 with no `through`, or one past the newest post. In a store that holds a channel with the slug `inbox`, opened before that slug was refused, the write with no body or an empty object is that channel's Mark all read, as the row above has it; with `through` it is the Inbox's. A session write |
| `POST /api/works` | `{"name": "...", "scope": "..."}` | Opens a channel by `owner`. Both fields are nonblank single lines of at most 140 bytes; the name supplies the slug. A legacy `keeper` is ignored. Session write; 400 for invalid fields, 409 for a taken name or slug |
| `POST /api/works/{slug}` | any of `{"name": "...", "scope": "..."}` | Edits a channel by `owner` ("Channels", Editing and names). Omitted fields stay; a legacy `keeper` is ignored, including when it is the only field. Session write; 404 for an unknown channel, 400 `general` for General, 409 for a taken name. Replies `{"ok": true, "text": ..., "slug": ..., "staying": 0}` |
| `POST /api/works/{slug}/hidden` | `{"hidden": true}` or `false` | `yard work hide` or `show` by `owner`. A session write: 404 for an unknown work, 400 `general` for General |
| `POST /api/decisions/{id}/retract` | `{}` | A session write. `{id}` is the name of an owner answer a role recorded in session (`D-<ticket>-<n>`, or `D-P<topic>-<n>`): it stops counting, `decision.retracted` is appended, a ticket it unparked that has not merged is parked again on `questions`, and the recording role gets an `alert` (identities.md, section 4a). Replies `{"ok": true, "text": ..., "reparked": <ticket> or null}`; 404 for no such decision, 409 for one that is not such a record or is already retracted |
| `POST /api/decisions/{id}/confirm` | `{}` | A signed write, of the tier of an answer to a keep-list question (identities.md section 4). `{id}` names a `pending` owner answer a role recorded in session: `decision.confirmed` is appended, it approves its keep-list item from then, and each `--for` role gets its `alert` (identities.md section 4a). An answer to a ticket's question also releases the park it answered, when the ticket is still on it. Replies `{"ok": true, "text": ..., "state": ...}`; 404 for no such decision, 409 for one that is not such a record or is not `pending` |
| `POST /api/decisions/{id}/end` | `{}`, or `{"why": "..."}` | A session write. `{id}` names an owner answer a role recorded in session that holds: `decision.ended` is appended with the owner as actor and `why` (by default "the owner ended it", true from the console or the app), and it stops holding; nothing is parked (identities.md section 4a). Replies `{"ok": true, "text": ..., "state": "ended"}`; 404 for no such decision, 409 for one that is not such a record or does not hold (a `replaced` record included, which `yard decision end` takes) |
| `POST /api/needs-you/dismiss` | `{"topics": [<topic id>, ...]}` | A session write. Dismisses each alert or question named (Needs you, Dismiss): for an alert one `event` from `owner` in its thread, for a question `yardd`'s card-resolved event "Dismissed by the owner" and no answer. 400 when `topics` is empty, or names a topic that is not an alert or question root addressed to `owner`, and then nothing is written. A topic already dismissed, answered or resolved is accepted and changes nothing. Replies `{"ok": true, "text": "Dismissed <n> alerts", "dismissed": <n>}`, `<n>` counting those that left Needs you (a question counts as an alert in the text). Writes no button post: the events record it |
| `POST /api/actions/pause` | `{}` or `{"reason": "..."}` | Pauses launching (memory), holding the reason when given: one line, at most 200 bytes, else 400 |
| `POST /api/actions/resume` | `{}` or `{"confirm": true}` | Resumes launching. Answers 409 `confirm` while the pause holds a reason or a base branch is red, unless the body confirms; checked against the state at the press, not what the page last loaded |
| `POST /api/actions/restart-role` | `{"role": "..."}` | Stops every running activation of the role, including its kept helpers, and queues each subject once after its job stops. A session that has already answered its owner in the subject's thread is not queued again, nor is one whose subject's thread has a live attached session (roles.md section 8). Queued activations are left alone. 404 for an unknown role, 409 `<role> has nothing running` for an idle role. Confirm sheet: "Stops the role's running sessions and starts their unfinished work again. Nothing on the board is lost. Lanes keep running." |
| `POST /api/actions/restart-workers` | `{}` | Sends `restart` (worker.md, section 2) to the worker of every connected host, yardd's host's own included; each re-execs itself and its jobs keep running. A host that is not connected is named in the 200 `text` and does not fail the press. A worker that drops between the press's read and the send is named there as `not reached`. The press's one post is written after the sends and names the hosts that took the restart and, apart, those not reached; it is not written when none took it, and if writing it fails the 200 `text` says the press was not recorded. The confirm sheet says jobs keep running |
| `POST /api/actions/stop-lane` | `{"ticket": "t-<n>", "why": "..."}` | The whole-lane stop, which is a stop like `yard job stop`: `why` is required (400 when blank), and the worktree's head and the paths of its uncommitted files are read first. It records `job.stopped` for each job of the ticket that has not ended, with `why`, the head and the paths, and sends the role that takes the `stopped` park (the ticket's repo's role unless a `parks` list holds `stopped`) a notice with the reason from `owner`. Then it parks with reason `stopped` (for that role) a ticket that holds a live claim and is not parked, then cancels its running job, when one runs, through the job runner; a ticket waiting on CI can be stopped. 409 for a parked, closed or unclaimed ticket, 404 for an unknown id. Any live claim counts, a role's or a remote worker's included: a job on a worker's host runs through this yardd's runner for that host, and is cancelled there. The park is the fence: a pass that began before it ends as one that lost its claim and starts no job after it. Every job start reads the record under a per-ticket fence that the park takes too, so a start already past that read when Stop is pressed has its job running before the park commits, and the cancel, which comes after, stops it. The fence stays held through the scan, so a pass that an unpark lets in starts its job after the scan and is not stopped by it. A cancel that fails, for the whole ticket or for one job, is retried on every tick, and the 200 `text` says so |
| `POST /api/tickets/{id}/unpark` | `{}`, `{"note": "..."}`, either with `"confirm": true` | Signed. `yard unpark` by `owner`, with the note when given (parks.md section 2). The note is recorded as an `owner` decision in the owner's words, the ruling the unpark runs with (identities.md section 4a). Refused with 409 when the ticket is not parked. Parked is what the position fold says, not the last record: a `tier.set` or `park.moved` after the park leaves it parked (contracts.md, `unparked`). While a ticket it is blocked on is open, answers 409 `confirm` with one reason per open blocker in `detail`, unless the body carries `"confirm": true`; the 409 consumes the challenge, so the retry takes a new one. Writes no post of its own: the `unparked` event and the note's decision record it |
| `POST /api/roles/{name}/host` | `{"host": "...", "subject": "topic:<root>"}`, `subject` optional | Signed. `yard role host` by `owner`. Replies `{"ok": true, "text": ..., "placed": {"role", "subject", "host"}}`. 409 `placement` with the reason in `detail` when a placement rule refuses it |
| `POST /api/roles/{name}/move` | `{"subject": "topic:<root>", "host": "...", "abandon_lost": false, "confirm": false}`, the last two optional | Signed. `yard role move` by `owner`. 409 `confirm` with what it would do in `detail` until sent with `"confirm": true`; 409 `placement` as above. Replies `{"ok": true, "text": ..., "move": {"id", "role", "subject", "from_host", "to_host", "state", "requested_by", "requested_at", "finished_at"}}`; `state` is `pending` until every stop is confirmed, then `done`, or `abandoned` |
| `POST /api/tickets/{id}/park-move` | `{"to": "<role>", "why": "..."}` | Signed. `yard park move` by `owner`. 409 when the ticket is not parked. Writes no post of its own |
| `POST /api/tickets/{id}/park-move` on a ticket that is not parked | | 409. Nothing is written |
| `POST /api/tickets/{id}/park-move` with `why` blank or missing | | 400. Nothing is written |
| `POST /api/tickets/{id}/park-move` with `to` naming no configured role | | 404. Nothing is written |

The restart-role, restart-workers and stop-lane presses have CLI forms, which admin and any role may run (identities.md section 1): `yard restart role <role>`, `yard restart workers` and `yard lane stop <ticket>`. Each does what its press does, with its actor's name in its post; only the presses need the passkey. Stop lane is the whole-lane stop and a stop like `yard job stop`: `yard lane stop <ticket> --why <text>` and the button's reason are required, and each records `job.stopped` with the reason, the worktree's head and its uncommitted paths and sends the role that takes the `stopped` park a notice with the reason (none when that role is the stopper); the park's `seen` and its post name who stopped it, and the conductor's wip push saves the worktree after the job ends (parks.md). A worktree that cannot be read stops nothing.

Status codes for the topic writes:

| Status | When |
|---|---|
| 200 | Written |
| 400 | The body is not the JSON above; `text` is empty or only spaces (reply, note, close); `option` is not one of the question's keys |
| 403 | The owner may not write this: answering an old question to `all` someone else asked (since t-695 a question goes to the owner only; one to `all` from before is answered by its asker alone); or `Origin` is not the console's. The owner may post in any thread |
| 404 | No such post or topic; for an answer, `{id}` is not in a question's topic; no such role |
| 409 | For an answer, the question's thread is settled: `{"ok": false, "error": "withdrawn", ...}` when it was withdrawn (its ticket closed, or its role withdrew it; Kinds, `question`), the generic settled error when it was answered already or dismissed. Otherwise `{"ok": false, "error": "confirm", "detail": ["<reason>", ...]}`: the action needs the owner to confirm; one string per reason that holds. Retried with `"confirm": true` in the body. The 409 consumes the challenge, and the retry takes a new one |
| 413 | The body is over the size limit |
| 415 | Not `application/json` |

### Comments on a ticket

The owner can comment on any ticket, parked, running, held or closed (P-14121). A comment is talk: it is no ruling, unparks and reopens nothing, is not sent to the lane, adds no ticket event and is not published to the GitHub issue.

- **The thread.** A ticket has at most one comment thread. The first comment opens it: an ordinary Direct thread with the repo's role (`[repos.<name>] role`), no channel, titled `t-<n>: <ticket title>`, its root carrying the ticket. Later comments are replies in it. This is the ticket's only comment conversation: comments draw and behave like posts inside an open thread, with no Reply in thread action or thread under an individual comment (t-2995, replacing t-2993's per-comment threading). All existing comments stay in that thread. The store records which thread is the ticket's (`ticket_comments`), so it is never guessed from a title or a text, and two first comments at once make one.
- **Quote and reply targets.** In Ticket Overview, Quote inserts selected words as quoted text only; it does not target an individual comment or show “Replying to”. Command-R focuses the comment box without choosing a post to answer. Every comment send joins the ticket's one thread.
- **The role** starts as for any owner post in Direct, with the ticket's title, state and park in its brief. Its reply, and a reply the owner writes from the thread, are in the same conversation.
- **A changed repo role.** The next comment makes the same thread Direct with the current role, subscribes it and unsubscribes the former one. A thread moved to a channel stays there.
- **Text and `seen`** follow `POST /api/topics/{id}/reply`: the same limits, a typed yes or no under identities.md section 4, and 409 `stale`. A first comment has no thread to have seen, so it sends none.
- **Model and effort.** Optional `model` and `effort` use the same values and validation as `POST /api/topics`. They apply to the ticket's recorded comment thread, including its first comment; omitting either preserves its existing pick (Auto before any pick), so older apps keep working. Invalid picks refuse the whole comment without creating a thread or changing its picks. Before the thread exists, the composer offers only the destination role's models and efforts advertised in `GET /api/nav`, as a new Direct message does; absent or empty capabilities offer no picker.
- **Files and tags.** Optional `files` and `tags` use the shared composer and the same ownership, limits and validation as a thread reply, on first and later comments. Omitted fields are empty. Attachments are associated atomically with the comment; an unusable file refuses the comment rather than silently dropping it.
- **No role.** A ticket whose repo is not configured answers 409 `no_role` and nothing is written.

Tiers of the board writes (identities.md section 4):

| Tier | Writes | Why |
|---|---|---|
| Session | `POST /api/tickets/{id}/priority`, `POST /api/tickets/{id}/milestone`, `POST /api/tickets/{id}/labels`, `POST /api/tickets/{id}/edit`, `POST /api/topics`, `POST /api/tickets/{id}/comments`, a reply with `tags`, `POST /api/works`, `POST /api/works/{slug}`, `POST /api/topics/{id}/place`, the shelf writes, `POST /api/topics/{id}/title`, `POST /api/topics/{id}/model`, `POST /api/topics/{id}/seen`, `POST /api/topics/{id}/unread`, `POST /api/seen`, `POST /api/works/{slug}/hidden`, `POST /api/needs-you/dismiss`, `POST /api/questions/{id}/close`, `POST /api/app-reports` | Words on the board and a label on a thread. What each can spend is capped (the role's daily budget), and a placement is undone by placing again |
| Action | `POST /api/tickets/{id}/hold`, `POST /api/tickets/{id}/close` | Each takes the one-use challenge, and with `[console] signed_writes` on a fresh assertion, as the action buttons do |

The five ticket writes above reply with the current `revision` and a plain `text` line. A closed ticket answers 409 `closed`; a no-op answers 200 and records nothing. Each change appears once in Activity as made by the owner. Ticket reads supply the repo's milestone names in rank order and labels in use.

Each button press that took effect is recorded on the board as a post from `owner` to `all` (contracts.md, Board), carrying the ticket when the press names one, with one plain line saying what it did ("Paused launching: <reason>"). It opens no thread. `yard pause` writes the same post from its actor. Activity shows it as a `button` row naming who pressed it ("You paused launching: <reason>", "Flywheel paused launching: <reason>"). A press that changes nothing writes none.

Every write needs the owner's session. With `[console] signed_writes` on (default off, `identities.md` section 4), a signed write also needs a fresh passkey assertion: see Passkey below, and `identities.md` section 4 for the two tiers. A request under `/api/` with a method other than `GET` or `HEAD` that lacks what its tier needs, once its `Host` and `Origin` have passed (421 and 403), gets 401 and `{"ok": false, "error": "<why>"}`, before its content type or body is looked at; `error` is `sign_in` with no live session, `assertion_required` for a one-use write with no valid assertion while `signed_writes` is on, and `challenge_required` for one with no valid `X-Yard-Challenge` while it is off.

## Passkey

The design is `identities.md`, section 4. This section says what the console does with it.

### Secure context

A browser offers WebAuthn only in a secure context: an `https` page, or `http://localhost`. `yardd` speaks plain HTTP on a loopback address, so on the tailnet the console is reached through `tailscale serve`, which terminates HTTPS with the tailnet's certificate for the host's `ts.net` name and forwards to `[console] listen`:

```
tailscale serve --bg --https=443 http://127.0.0.1:7878
```

The console's origin is then `https://<name>.<tailnet>.ts.net`, reachable only from the owner's tailnet.

The console is served under the full `ts.net` name of the machine that runs yardd, so `origin = "https://<name>.<tailnet>.ts.net"` and `rp_id` is that host. Passkeys are bound to `rp_id` and the apps' associated domain names the same host (`app.md`, Install), so moving yardd to another machine changes the name: `[console]` in the config changes, both apps are rebuilt and the owner enrols a passkey on each device again. Rejected: a tailnet service name, which would stay the same across a move. Tailscale lets only a tagged machine host a service, and tagging the machine that runs yardd changes how the tailnet's access rules treat it. `[console] rp_id` is that name and `[console] origin` is that URL. `yardd` refuses to start when `origin` is neither `https` nor `http://localhost`, or when `rp_id` is not its host or a parent domain of it. `origin` is also what #115 checks `Host` and `Origin` against. Without `rp_id` the console serves reads only to a role's token and refuses every write. `GET /auth/origin` answers `{"origin": "<[console] origin or null>"}` with no session, behind the same `Host` check as everything else (421 otherwise). When a page is opened on `localhost` or a loopback address and the origin names another host, the enrol page and the console say that passkeys work only at the console's own address, and link to it, at the view open when the link is shown; a draft is kept per origin, so the sign-in sheet tells the owner to copy unsent text first; there is no notice when the origin is itself localhost or unset. For tests and work on yardd's host itself, `rp_id = "localhost"` and `origin = "http://localhost:<port>"` work with no certificate. Rejected: TLS inside `yardd`, which would need a certificate, its renewal and a TLS dependency for what `tailscale serve` already does.

### Enrol

1. Admin runs `yard owner enroll --label phone` on yardd's host. It prints a one-time code, good for 10 minutes; `yardd` stores its SHA-256. `yard owner list` prints the live passkeys and `yard owner revoke <id>` ends one.
2. The owner opens `/enrol` on the phone and types the code. The page posts `{"code"}` to `POST /auth/enrol/options`, which answers with WebAuthn creation options (user verification required), and calls `navigator.credentials.create`.
3. The page posts `{"code", "credential"}` to `POST /auth/enrol`. `yardd` verifies the credential and, in one transaction, marks the code used and stores the credential: its id, its COSE public key, its counter and the label.

A code that is unknown, used or expired gets 401. A credential that does not verify gets 400 and leaves the code good.

The app enrols the same way, from its "Enrol with a code" sheet (`app.md`, Sign-in): the owner types the code, the app posts the same two requests with `Origin` set to `[console] origin`, and the device makes the passkey. The device writes `https://<rp_id>` with no port into the credential's client data, so while `[console] app_ids` is set `yardd` also takes that origin in an enrolment's client data, as it does for a sign-in that asks for a token (D-790-1). Both requests' `Origin` header stays the console's own, as the app sends it; `POST /auth/enrol/options` carries no client data. The one-time code still gates it; where one comes from is in "A code for another device", below. While `app_ids` is empty, an enrolment from `https://<rp_id>` is refused (400) and the code stays good.

### Enrol by QR code

Not built; the design is `identities.md` section 4, "Scanning to enrol". The QR code holds `<[console] origin>/enrol#<code>`. The page reads the code from after the `#`, takes it out of the address, and sends the two requests above, with one field more in the second.

| Where | Rule |
|---|---|
| `POST /auth/enrol/options` | `{"code"}`, as above |
| `POST /auth/enrol` | `{"code", "credential", "sign_in": true}`. `sign_in` is optional and only the page sends it. With it, one transaction uses the code, stores the passkey, writes the alert and makes a session. The answer adds `"signed_in": true` and sets the session cookie, as `POST /auth/login` does. Without it, the answer is as today and no session is made |
| Refusals | 401: the code is unknown, used or expired. 400: the credential does not verify, or `sign_in` is true and the credential's client data names an origin other than `[console] origin` (`https://<rp_id>` included, where the two differ); 400 when `sign_in` is not a boolean. After a 400 the code stays good and nothing is stored |

### Approve an app

The four `POST` routes are built; `GET /approve` with its page, and the Linux app, are not. The design, its times and the words shown are in `identities.md` section 4, "Approving an app from the browser". None of these needs a session. The four `POST` routes are held to the `Host` and `Origin` rules, as the sign-in routes are; the app sends `Origin` set to `[console] origin`.

| Route | Sent by | Input | Answer | Refusals |
|---|---|---|---|---|
| `GET /approve` | the browser | What follows the `#` stays in the browser: `challenge`, `port`, `state`, `app` | The page | 403, a page saying "Open this from the Yard app.", when `Sec-Fetch-Site` is present and not `none` |
| `POST /auth/approve/start` | the app, before it opens the browser | `{"challenge", "name"}`: the app's challenge, base64url of 32 bytes with no padding (43 characters), and its name, 1 to 64 bytes | `{"ok": true, "expires_at"}`: `yardd` keeps the request until then (Unix ms), 5 minutes on | 400 `challenge` or `name` malformed; 404 no `[console] rp_id`; 409 a request with this `challenge` is already waiting (its end does not move); 410 this `challenge` was already approved or has run out, and is never started again; 503 64 requests already wait |
| `POST /auth/approve/options` | the page | `{"challenge", "name"}`, as sent to start | WebAuthn request options, user verification required, over a new challenge kept 2 minutes and bound to `approve`, this `challenge` and this `name` | 400 `challenge` or `name` malformed; 404 no `[console] rp_id`; 409 no passkey registered; 410 no request with this `challenge` and `name` is waiting (never started, run out or already approved); 503 64 challenges already wait |
| `POST /auth/approve` | the page | `{"challenge", "name", "credential"}` | `{"ok": true, "code", "expires_at"}`: the one-time code for the app, good for 60 seconds or until the request's end, whichever is first, and its end (Unix ms). The request ends in the transaction that stores the code. No cookie | 400 malformed; 401 the assertion does not verify, its origin is not `[console] origin`, its passkey is revoked, or its challenge is unknown, used, expired or was issued for anything else; 410 the request has run out or was already approved |
| `POST /auth/collect` | the app | `{"code", "verifier"}`: the code from the loopback answer, and the verifier, base64url of 32 bytes with no padding | `{"ok": true, "token", "expires_at"}`, as `POST /auth/login` with `"token": true` gives. No cookie | 400 malformed; 401, in the same words for each, when the code is unknown, used or expired, the verifier's SHA-256 is not the approved challenge, or the approving passkey has been revoked. A wrong, malformed or missing verifier uses the code up; the last two answer 400 |

Every refusal is `{"ok": false, "error": "<why>"}`, the page's 403 apart. `POST /auth/login` refuses a challenge issued to `/auth/approve/options`, and the reverse. The page's script is served beside it, open like `/enrol.js`.

### A code for another device

Not built; the design is `identities.md` section 4, "Showing the QR code from a signed-in computer".

| Where | Rule |
|---|---|
| `POST /api/passkeys/codes` | `{"label"}`, the new device's name, 1 to 64 bytes. Always signed: it needs a live session and, in `X-Yard-Assertion`, a fresh assertion over this request, whether `signed_writes` is on or off. The answer is `{"ok": true, "code", "url", "expires_at"}`: `url` is `<[console] origin>/enrol#<code>`, which the app draws as a QR code, and `expires_at` (Unix ms) is 10 minutes on. The code is in no other answer, no post and no log. An unused code the same passkey issued before stops working |
| Refusals | 401 `sign_in` with no live session; 401 `assertion_required` with no valid assertion, a challenge id in `X-Yard-Challenge` included; 400 `label` |
| `POST /auth/challenge` for this path | Answers with WebAuthn request options even with `signed_writes` off. Refused as for any signed write: 401 `sign_in`, 409 with no passkey, 503 with 64 waiting |

### Sign in

Every read needs a reader too: the app shows the sign-in sheet when a read or a write answers 401 `sign_in`. It posts to `POST /auth/login/options`, calls `navigator.credentials.get`, and posts the credential to `POST /auth/login`, which sets the session cookie for `[console] session_days` (default 7). With `signed_writes` off, every write then goes out with no prompt. With it on, a post and an answer to a question without `keep_list` do. `POST /auth/logout` ends the session. The web version signs in the same way and keeps the cookie, never a token (`identities.md` section 4, The web version's session; not built).

### Every read wants a reader

Every `GET` and `HEAD` under `/api/` needs a reader, checked before the route is looked at, so a read route cannot be added open (t-1187). The console is reachable from the whole tailnet, and the build boxes on it run model-driven code, so the tailnet alone is no reader.

| Reader | Sent as | Reads |
|---|---|---|
| The owner's console session | the session cookie, or its token as `Authorization: Bearer` (the app) | everything |
| A role's token: a running activation's, identity `role:<name>` | `Authorization: Bearer` | everything, the owner's Direct threads included (D-1187-1) |
| A job's token: a lane's, a reviewer job's or a worker's | `Authorization: Bearer` | only the three session-log reads (Sessions), scoped as harness.md section 3 scopes them |

- No credential, a session that has expired or was ended, or a bearer token that is no live session or token: 401 `sign_in`. The app and the page offer Sign in.
- A live token whose scope does not reach the read (a job's token on any read but the session log's): 403 `{"ok": false, "error": "forbidden", "detail": "<why>"}`. The app shows no sign-in sheet for it: signing in would not change the answer.
- Left open, behind the same `Host` check as everything else (421 otherwise): `GET /auth/origin`; the sign-in and enrol routes under `/auth/`; the pages and static files they need, `/`, `/enrol`, `/enrol.js`, `/origin.js`, `/viewer.js`, `/pause` and `/pause.js` (which sign in first), the viewer's `/files/` page and `/.well-known/apple-app-site-association`. Once built, also `/approve` and its script, and the approve and collect routes, which are under `/auth/`.
- Without `[console] rp_id` no session can be made, so only a role's token reads.

Rejected: letting a job's token read what its ticket shows (Option B of D-1187-1); a job reaches what it needs through the CLI and its brief.

### Each signed write

An answer to a question whose `keep_list` is set, and each action button. `POST /api/passkeys/codes` (not built) takes the steps below as they are with `signed_writes` on, whatever the setting. For the rest, with `[console] signed_writes` off, step 1 answers `{"id", "assertion": false}`, step 2 is skipped, step 3 sends the id in `X-Yard-Challenge`, and step 4 checks everything but the assertion. With it on:

1. The app posts `{"method": "POST", "path": "/api/...", "body": "<the body as text>"}` to `POST /auth/challenge`. `yardd` stores a challenge with the SHA-256 of `method`, `path` (the request target, query included) and `body`, for 2 minutes, and answers with WebAuthn request options. At most 64 challenges wait at once; over that the answer is 503. With no passkey registered it is 409.
2. The app calls `navigator.credentials.get` with those options: the device asks for the owner's face, finger or PIN.
3. The app sends the write with the header `X-Yard-Assertion`: the credential's `toJSON()` as JSON, in base64. The body is the write's own, unchanged.
4. One guard in `yardd` checks every signed write: the request carries a live session, the challenge was issued to that session, is waiting and not expired, the request hashes to the challenge's action, and the assertion verifies (signature against the stored public key, origin, relying party, user verification, and a counter that does not go backwards). It then, in the write's own transaction, deletes the challenge and records the use on the credential, and only if the assertion's signature counter is above the stored `sign_count` (or both are 0, for an authenticator that keeps none): the library checks the counter against the one the challenge was issued with, which two challenges issued together share. Only the request whose delete removed the row runs; a second submission of the same assertion gets 401.

The guard hands the write the credential that signed, so the write can record its label on the board.

The `/auth/` routes take `POST` with `Content-Type: application/json` only (415 otherwise), for the reason the write endpoints do.

`POST /auth/challenge` needs a live session (401 `sign_in` otherwise). A write's refusal is `{"ok": false, "error": "sign_in" | "assertion_required" | "<why>", "detail": "<why>"}`; the app signs in on `sign_in` and sends the write once more.

## The board

The board's threads are a chat between peers. Anyone posts in any thread, a subscriber gets every post, and threads never close. contracts.md, Board, holds the store's side.

### Threads and posts

| Part | Rule |
|---|---|
| A thread | A root post and every post that replies to it. A topic in the store. Threads never close, and there is no command or setting that closes one. Lists sort by last post |
| Who may post | Any configured role and the owner may post in any thread. A lane never posts: its token is refused `post` (identities.md (Commands by identity)), because its text can come from a repository. A lane asks through its job's `question` outcome, which parks the ticket with reason `questions` for its taker (parks.md section 2, the role that filed the ticket, else the ticket's repo's role); the park's notice wakes that role, and `yard answer` sends the lane on. So a lane needs no tag and no thread, and cannot choose who it wakes |
| Kept on every post | `--seen` and the stale check on every post into an existing thread, and an activation's check against what its session has read |
| Secrets | `yardd` uses the shared job-output remover, `session_log::Redactor::remove_output` (its counted variant for notices), in a post's body as it is written: known secret values of at least 8 characters and built-in secret shapes become `[secret removed]`, as in descriptions.md section 4. Unknown passwords and encoded secrets are not covered; existing logs are not rewritten. Configured host names are not secrets here: a post from `yardd`, an alert or a card among them, names its configured host whatever the name's length, a Tailscale `.ts.net` name included, while a post from anyone else reads `[host]` for one of 4 or more characters. Text sent to GitHub is redacted whoever wrote it. The same masking covers configured addresses and home paths (a home path reads `~`), by the rules of descriptions.md section 4; `yard post` tells its sender on standard error what it masked, by kind and count and never the value (t-1896) |
| Detail | `posts.detail` (text, null when none), written only by `yardd`: what goes under "Show the detail" on a card (What `yardd` posts), kept apart from the body. `body` and `detail` together keep the post size limit. Posts written before the column have none and are drawn as before |
| Editing | Only the author may edit an eligible post's text, at the revision they read. Protected posts cannot be edited. No post is deleted. See Post edits below |

### Post edits

`yard post edit <post> --at <revision> [--by <author>] --text <text>` replaces a post's text.
The older spelling `yard edit` remains available.
`--text-file <path>` (or `-` for stdin) may replace `--text`.
Only the author may edit, even when identity enforcement is off.
An edit keeps attachments and every other post field.
It wakes nobody, marks nothing unread and does not move the thread in the list.

These posts are protected, even from their authors:

- every `decision`, whether ratified or not
- a post whose first line starts with the word `RATIFIED`
- an owner `answer` to a question or card
- a post that holds a card
- every post from `yardd`

An unedited post has revision 1 and `edited: false`.
Each edit raises its revision by one and sets `edited: true`.
Current reads keep their existing fields and add `revision` and `edited`.
Edits apply the new-post redaction and validation rules, including the 65,536-byte text limit.
An attachment-only post may keep empty text. Otherwise blank text is refused.
Text identical to the stored text after redaction is refused as `no_change`, without changing the revision.

`POST /api/posts/{id}/edit` takes `{"at": <revision>, "text": "..."}`.
It is an owner-session write, with no passkey challenge even when signed writes are on.
Success returns `{"ok": true, "post": <id>, "text": "...", "revision": <new revision>, "edited": true}`.
A stale revision returns 409 with `{"ok": false, "error": "revision", "post": <id>, "revision": <current revision>, "text": "<current text>"}`.
The CLI returns the same conflict fields in JSON and exits with code 3.
A nonauthor or protected post returns 403, a missing post 404, oversized text 413, and other invalid edits 400.
Every refusal leaves the post and history unchanged.

`GET /api/posts/{id}/history` uses the normal reader authorization.
It returns earlier texts, oldest first, as `[{"revision": <old revision>, "text": "...", "by": "<editor>", "at": <milliseconds>}]`.
The editor and time identify the edit that replaced that text.
An unedited post returns `[]`; a missing post returns 404.
`yard read --id <post> --history` reads the same history without changing read or pickup state.
The store records each edit atomically as `post.edited` (contracts.md, Board).

### Kinds

| Kind | Rule |
|---|---|
| `question` | A question to the owner, which an `answer` answers. Keep-list approvals and signed answers hang off it. It is a root, and it stays in Needs you until answered, dismissed, closed with a note or withdrawn. The owner closes it with a note (Writes, `POST /api/questions/{id}/close`) to turn the question itself down with a reason: `yardd` resolves its thread with the card-resolved event "Closed by the owner with a note", and the note starts the asker once, by the rule that a settled thread still starts a role for a later post (roles.md section 3); no other subscriber starts for it, and for a question `yardd` asked the role is the one "A reply to `yardd`" names. No option is chosen: no `answer`, decision or `card_answer` is written and `question:<id>:answered` does not fire. The note never approves anything, whatever it says: this wins over the typed yes or no (identities.md section 4). A stopped ticket stays stopped, and its taker acts on the note. What the role is given, in the activation's brief and in `yard read`, says before the note "The owner closed your question without choosing an option. This is not an answer or an approval."; the line is derived when read, not stored in the post. An answer, a dismiss or a withdrawal that lands first wins, and the close is refused 409; after a close an answer is refused 409 and a dismiss changes nothing. The owner dismisses it without answering (Needs you, Dismiss): `yardd` resolves its thread with the card-resolved event "Dismissed by the owner", and the event is in the asking role's thread, which is how that role is told. Its asking role withdraws it with `yard card withdraw <id> --why <line>` when it stops mattering, for one with no ticket as for any: the event reads "Withdrawn by <role>: <why>", and the command is refused for a question the role did not ask or one already settled. When its ticket closes without a merge (the `Closed` phase of `phases[].name`), every question to the owner on that ticket still waiting, keep_list included, is withdrawn in the close's transaction, as parks.md section 3b withdraws a permissions question: `yardd` resolves its thread with the card-resolved event, whose text is "Withdrawn: t-<n> closed: <close reason>" (the reason's first line), or "Withdrawn: t-<n> closed" when the close gave none. It leaves Needs you, nothing is recorded as an answer, no activation starts for the asking role, and an answer to it after is refused 409. The thread read's `resolution` holds the event's text for a thread so settled (null when an answer settled it or it is open), so a card shows "Withdrawn: ..." or "Dismissed by the owner" in place of its answer controls without that event among the posts it loaded. A merged ticket's waiting questions stay, so a check asked for after the merge survives. An `answer` is addressed to its question's author. The owner answers it; a second answer is refused. `yard read --open-questions` lists the owner's questions |
| `decision` | A team decision, with its ratification |
| `alert` | An alert. It is resolved when its cause ends, which the thread shows; it closes nothing |
| `event` | Written only by `yardd` inside a thread: a placement, a live session attached or detached, an owner answer a role recorded with a thread (`yard answer --owner-said` or `yard decision record --owner-said`: `<role> recorded your answer: "<text>"`, or, for a keep-list record for its recorder only, `<role> recorded your answer, for <role> only; another role needs a confirmed record. Settings shows its words.`), and the owner's retraction of one (`You retracted the answer <role> recorded`). Its body is one plain sentence. It starts nothing |
| `post` | Every other post. One with no `reply_to` starts a thread, save a press of a button (`yardd`'s record of it, to `all`); one with a `reply_to` is a post in that post's thread, save `yardd`'s item for a reaction. A continued thread's root is given its `reply_to` after it is written |

For a repository removed from config, closing a merged ticket keeps its waiting questions just as the ordinary merged close does. A merge from before the ticket reopened does not make the new run a merged close.

### Headlines

A post carries no title line: a writer opens with the point in a normal sentence, and the app draws the post whole. A headline is the start of that text, for the places where only one line fits. There is one rule for every sender (D-996-1, t-1489): the text is stored as written, with its leading blank lines dropped, and every reader of a headline (`Post::headline`: the thread list, `topics[].headline`, `posts[].headline`, quotes, notifications, search) fits its first non-blank line to 140 bytes the way `yardd`'s templates are, below. A long first line is not refused; a blank post is, writing nothing. A question is the one post with a title, the question its card asks: a role's or a lane's `title` that is blank or over 140 bytes is refused, writing nothing, and the owner's is fitted (D-1489-1). Three first lines that yard reads stay exact: `RATIFIED <id>`, `OBJECTION <id>`, and a decision's `Read at` line, which sits right under the decision's opening paragraph (roles.md section 2b).

`yardd` cannot check that a post opens with its point. The activation preamble, `briefs/activation.md`, states the rule, and `yard guide channel` gives one good and one bad example of an opening: a normal sentence saying what changes for its reader, with no title or heading line above the message; and in a thread the owner is in, no ticket or post ids and no names of yard's parts. Between roles an id is often the plainest word. The guide also says, in one sentence, that a body is Markdown and that a diagram, a table aligned by spaces or a command goes inside a ``` fence; `yard post --help` says the same, and `yard post` warns on a body laid out as plain text (contracts.md, Board). The self-improvement run reads the owner's "Summarise" presses per role as a signal that posts did not open with their point.

Three posts signed by a role or the owner keep a first line yard writes, since those are yard's words, like its alerts (D-1489-1): `yard note` ("A note for the next job on <ticket>"), the report of a stopped job, and the report of a job moved to other tools (both below).

`yardd`'s templates write the headline as the first line. A post `yardd` addresses to `owner` takes the first line of its card (What `yardd` posts), and a stop's notice the line "A stop's notice" gives. A post that records an answer the owner gave (`yard answer --owner-said`, `yard decision record --owner-said`) takes its first line from `yardd`'s template, the option's key and label, not from the recording role's words. The other templates: plain words; no ticket id, post id, reason code or name of a part of yard, since the thread carries the ticket; a full sentence with no final full stop; `{role}` is the role's name as configured. A template is never refused: newlines become spaces, and one over the template headline's 70 characters is cut at a character boundary to 69 characters with "…" appended ("One template for every post `yardd` writes" below).

| Post | First line |
|---|---|
| `alert` | The alert's own first line, fitted as any post's is (above). An alert `yardd` raises itself uses a fixed sentence per cause, written where it is raised; one to the owner is its card's first line |
| `alert`, main red | Main is red, so merges are held |
| A post that main is green again | Main is green again |
| `alert` to a role: the owner retracted an answer it recorded | The owner took back an answer you recorded |
| The notice to the `stopped` park's taker: `yard job stop` or `yard lane stop` stopped a job | `<ticket> was stopped by <actor>: <reason>`, such as `t-312 was stopped by admin: duplicate of t-318`. A role's notice, so the id stays. `<reason>` is the first non-empty line of `--why`, trimmed; a first line over 140 bytes has the reason cut at a character boundary and ended with "…", so the whole is at most 140 bytes. The body holds the full `--why`, every line. A stop by the owner (the console's Stop) carries no `--why` |
| A report to a role: a ticket has had a number of conflicts with main repaired | `<ticket> has had <n> conflicts with main repaired`. A role's report, so the id stays. The body gives the diff against main and the files per repair, and ends with `Ticket: <full title>`, never cut |
| `alert` to a role: a failed check outside the repo's `main_checks` | ``The check `<name>` failed on main of <repo> on <day>, but it does not make main red``. The body names the run. The words before the comma are the key that sends it at most once a check a day |
| `event` | The event's one-line text, which the console shows as the quiet line |

### Subscriptions

Table `subscriptions` (`topic`, `name`, `since`). A name is subscribed when it starts the thread, is the root's addressee or one of its several `--to` or `--ask` names, posts in it, is tagged in it (`--to` or `--ask` on a reply), or is named by a post's `--fyi` (below). A root addressed to `all` subscribes only its writer. A pending record of the owner's words that opens its own thread (`--title`) also subscribes the owner, who confirms it; one that counts at once does not (D-1451-1). `yard topic subscribe <id>` and `yard topic unsubscribe <id>` change it. The console shows the thread's subscribers and a control that unsubscribes the owner while the owner is subscribed and subscribes them while not. The owner's `all` in a console post (Tags) subscribes every role it stands for, unlike a root addressed to `all`.

### Who gets a post

Every subscriber but its writer, the owner and roles alike. For a role that means it returns from `yard wait --for <role>`. A root addressed to `all` reaches every name once. The owner's `all` in a console post (Tags) reaches every configured role as if each had been named: each gets the post, is subscribed and is started by it, once. Getting a post and being started by it are apart: a role's activation starts unless one is running or a live session is attached (roles.md section 3), the post's `--fyi` names it (below), or a role wrote the post and it does not concern it.

A post in a thread by a configured role starts another subscriber only when (t-1465, D-1462-1):

- it names it: the root's addressee or an `--ask` or `--to` name, a root's or a reply's. A root to `all` names every role;
- it is a `--reply-to` of that role's question or decision, or of a post of that role's that names the writer;
- that role declared a wait on the writer (`yard activation end --waiting-on`): its newest ended run that had the thread as its subject, or posted in it, its opening post included, ended with one. A run that ended any other way ends the earlier wait.

The others keep the post and their next run's brief lists it (roles.md section 3, "For your information"). The rule holds for a parked ticket's taker replied to in the park's topic, and a running activation is marked to go again only by a post that would have started one. Answers, decisions and questions, `yardd`'s posts and alerts, stand-ups, `wake_on`, commitments, reactions, the owner's badges and notifications, and `yard read --for` and `yard wait --for` are not touched by it.

**The owner's reply** (t-3019). A plain `post` by the owner in a thread, after its root, starts only the roles it is for: the first of these that names a role.

1. **Tags.** The roles the owner tagged, and only those; `all` is every role.
2. **Quote.** The writer of the post the owner chose with Reply (the stored quote, not a filled-in `reply_to`), when it is a configured role.
3. **Lead.** In a Direct thread, its role. In any other, walk back from the newest post before this one, the root included, to the first that points at a role: a role's post points at its writer; an owner's post at the roles it tagged, else at the role it quoted, and an owner's root at the roles it was sent to. An owner's post that points at nobody is skipped, and so are posts by `yardd`.
4. **None found**, such as a thread `yardd` opened where no role has posted: the role `yardd` picks ("A reply to `yardd`").

A role whose declared wait is on the owner starts as well, whichever rule applied, and `--fyi` still keeps a role it names from starting. A role with no activations, such as the chief, can be the one found: nothing starts, it gets the post in its session, and the search stops there. The `to` the app sends in a Direct thread is not a tag, so it adds no role when rule 1 or 2 names one. Every other subscribed role stays subscribed, is not started or marked to go again, is not sent the post mid-run, and has it in its next run's "For your information" list. Stand-up threads follow rules 1 and 2, then the chair (roles.md section 4). A parked ticket's old thread still starts its taker only, and an attached live session holds starts as before.

**A role says which it means** (t-1466). A configured role names another on a plain post (kind `post`) with `--ask <role>`, which must act or answer and is started as `--to` starts it, or with `--fyi <role>`, which only needs to know (Informing a role). One post may ask one role and tell another; the same name in both is refused. `--to <role>` there, or `--tag <role>`, is refused on a root and on a reply, and the refusal names both flags. A role's root needs at least one `--ask` or `--fyi` (or `--to`), so a status update can be sent with `--fyi` alone; such a root is to nobody: `posts.addressee` is empty, and a line of text shows `-`. `--to owner`, `--to all` and `--to lane` stay, as do `--to` on a `question` or a `decision`, the owner's posts and `yardd`'s.

A role's reply that names nobody is accepted. It starts a role only by the rules above, and every other role in the thread reads it in its next run. One that would reach nobody is refused: no other role is in the thread and the owner has not posted there. A thread whose root `yardd` wrote (an alert, a park, a due or action post) takes it all the same, even from the only role there (D-1466-1): the reply is the record of what the role did, and on an alert it marks it delivered. `starts:` and `reads later:` then both say `none`. A stand-up's topic is not held to this.

`yard post` from a role says on stderr `starts: <roles>; reads later: <roles>`, `none` for an empty list, and `--json` has the two lists, `starts` and `reads_later`. `starts` is the roles the rule makes the post start whatever they are doing: a running, queued, capped or attached role is in it. A role with no daily budget is not started by a role's post, so it is under `reads later`.

The bound is the role's `max_tokens_per_day`, past which `yardd` starts nothing for it and alerts the owner (roles.md section 1), and `activation_max_minutes`. There is no count or rate limit on roles starting each other, in a thread or across them, because any number guessed would stop real work.

- A role's post starts no activation for a role that has `activations = true` (the default for a `[roles.<name>]` table) and no `max_tokens_per_day`. A role with no table is a long session and is not touched by this rule. The post is stored, `yard post` tells the writer on stderr that `<role>` was not started and why, the role reads it when something else starts it, and the owner's post always starts it.
- A role's tag of such a role is refused at post time, with an error naming the role and the missing key, and config load warns for each such role. The owner's tag of it always starts it. So no valid configuration lets two roles start each other without a bound.
- That must not fail silently: `GET /api/system` `trouble[]` carries, for each such role with a stored post that started nothing, `{role, count, since}`, from which System writes "<role> has no daily budget: <n> posts to it since <time> started nothing". A post stops counting when the role writes any later post in that post's thread.
- Whether a post started nothing is decided when it is written and kept (table `unstarted_posts`): a later change of budget does not change it, a role's getting a budget forgets its entries (whether or not its `activations` are on; a role with no budget keeps them while they are off, and `trouble[]` leaves it out until they are on again), and removing the budget again does not bring them back.

The activation preamble (roles.md section 3, "What an activation posts") says: "Post only when you add something. Do not acknowledge, and do not restate agreement or which side you are on: a post that says only that you agree is not posted."

`yard read --open-topics` lists the name's subscribed threads, those with unread posts first.

A role's alert escalates to the owner after `owner_after_minutes`.

### Tags

Flags name a post's recipients, each repeatable: `yard post --to <name>`, and `--ask <role>`, which writes what `--to` writes. A role's plain post names a role with `--ask`, never `--to` (Who gets a post).

- On a thread's root each name is an addressee and is subscribed. With several, `posts.addressee` holds the first, for older readers, and `posts.tags` holds every one, so each is a tag and the rules below hold for each. `all` stands alone.
- On a reply each `--to` or `--ask` name is a tag: one not yet subscribed is subscribed, so it gets this post and the rest; naming one already subscribed is allowed and changes nothing. A tag brings someone in, and on a role's reply it also starts the named role: `--ask` only one that must act or answer (Who gets a post). A reply to a role's question reaches it unnamed.
- On an answer `--to` is unchanged: the question's writer, or omitted.
- `--tag <name>`, the older flag, is taken as `--to` for one release with a line on stderr saying it is deprecated, then refused.

A tag names a configured role or `owner`. `--to` is a command-line flag and never read from the body, so text a job copied from a repository cannot start a role. `yardd` stores tags in `posts.tags` (a JSON array). Tags are valid only on a thread's root or a reply; on a post that belongs to no thread they are refused, and so is a second `--to` there. Tags have no count limit of their own. The app shows the names in `for` in post headers as "to a, b" (app.md, A post's header).

A role that wants the owner to see a thread names the owner in `--to owner`.

In the console's writes, which are the owner's posts only, `all` in a new thread's `to` or `tags` or a reply's `tags` stands for every role configured as the post is written (t-1601). `yardd` puts the roles in its place, each once even when one is also named beside it, and the post is then as if the owner had named each: `posts.tags` holds the roles, never `all`, and a role added later is not brought in. The command line's `--to all` is unchanged, and a role may name no more than before.

### Informing a role

`yard post --fyi <name>`, repeatable, on a thread's root or a reply, tells a role something without starting it (D-1462-1). The name is subscribed to the thread and gets the post as any subscriber does, and the post starts nothing for it: no activation for the thread, none for a parked ticket's taker replied to in the park's topic, and a queued or running activation is not marked to go again. The role's own `wake_on` match and `post:` commitments still fire. Its next run's brief lists the post, unless it is in a stand-up's topic (roles.md section 3, "For your information").

- A root needs a name: a role's plain root may give `--fyi` alone; any other needs `--to`.
- `--fyi owner` on a role's plain post is `--to owner`: it joins the recipients as `--to owner` would, alongside any `--ask` or `--to` names, and naming the owner twice names it once (t-3270).
- A name is a configured role, one with no daily budget included. `owner` is refused on any other post, and the refusal says to use `--to owner`. A name `--ask` or `--to` also gives is refused (`owner` on a role's plain post excepted, above), and so is the default ratifier of a major decision posted without `--to`: the decision is to that role, which must start to ratify it.
- On a post that belongs to no thread it is refused, and so it is on a note to `lane`. A status note refuses it, as it refuses tags.
- A post with `--fyi` from the owner opens its own thread rather than joining the standing one.
- `yardd` stores the names in `posts.fyi`, apart from `tags`. `yard read` and `yard wait` end the post's text with `fyi: a, b`, and `--json` of a post has a `fyi` list. The app shows these names in post headers as "fyi a, b"; the web page does not change.

### Needs you

Needs you holds questions to the owner with no answer (and not dismissed, closed with a note or withdrawn), parks the owner takes, alerts to the owner whose cause is open and that the owner has not dismissed, and each `pending` owner answer a role recorded in session, as its confirm card (identities.md section 4a). Every other post is unread in its thread, and the thread list marks it.

| Mark | Means | Clears |
|---|---|---|
| Needs you | Something waits on the owner, as above | When the question is answered, dismissed, closed with a note, or withdrawn by its role or with its ticket, the park released, the alert's cause ends or the owner dismisses it, or the recorded answer is confirmed or retracted |
| Unread | A post the owner has not seen, or the owner's unread mark | On opening the thread or marking it read |

Needs you is a filter of Recent ("Screens", Recent). An item in a hidden channel is in Needs you and sends its notification, as from any channel.

#### Dismiss

The owner can take an alert out of Needs you without its cause ending, and a question without answering it: the owner has seen it and does not want it counted. A dismiss carries no words and starts nothing. To say why, the owner closes the question with a note instead (Kinds, `question`): Needs you, its counts and the thread's `resolution` follow that event as they follow a dismiss, and the thread is read up to the owner's post.

| Item | Rule |
|---|---|
| What can be dismissed | An alert or a question in Needs you: a topic whose root is an `alert` or a `question` addressed to `owner`, `yardd`'s or a role's. A park the owner takes cannot be dismissed: it ends only by the park's end |
| What it does | The alert leaves Needs you, `nav.needs_you` and the icon's count. Its thread stays where it is placed, and keeps its posts, subscribers and replies. Dismissing does not resolve the alert: `yardd` or the role still resolves it when its cause ends, with the clearing line, as for any alert |
| What the thread shows | For an alert, an `event` from `owner`: "You dismissed this alert". For a question, `yardd`'s card-resolved event "Dismissed by the owner", which settles the thread: the question is not answered and an answer to it is refused 409. Neither is unread or adds to a count |
| Read | Dismissing marks the thread read up to its event, whether or not the owner opened it, so a dismissed alert is in no unread list or count on the page, the iPhone or the Mac. A reply after it is unread as any reply is (t-1143). Dismissing clears an unread mark too: it is the owner's own later act on the thread. A mark made after the dismiss holds as on any thread and does not bring the alert back to Needs you (D-1577-1) |
| A role's alert handed to the owner | Dismissing the owner's card leaves the role's alert as it was: the role still has the fault |
| What comes back | Nothing comes back by itself. A new alert is a new topic, and it is in Needs you until it is dismissed too: a park that stops again, or moves to a new taker, raises its own alert (parks.md section 4) |
| Who dismisses | Only the owner. A role cannot dismiss an alert to the owner; it withdraws its own question with `yard card withdraw` (Kinds, `question`) |
| Undo | None. The thread is still in its channel, and replying in it reaches the role as before |

### Unread

The owner's last look at a thread is its `reads` row (topic, newest post seen, when), written by `POST /api/topics/{id}/seen` and only moved forward. A thread is unread when it holds a post newer than its row, or any post when it has no row, that is neither the owner's nor an `event` post, so a thread holding only the owner's post is never unread. A turn message never counts (Turn messages), and in a stand-up only a post for the owner does (Stand-ups). A standing topic's root is never shown, so it does not count either: a new role's Direct page is read, as is an older one that holds only that note, with no `reads` row needed (t-1440). The migration seeds a row for each thread that exists at its newest post. Unread is held by `yardd`, so every device agrees. Unread adds to no count of what needs the owner.

The owner can also hold a thread unread. The unread mark is its own value on the thread's `reads` row, beside the newest post seen, written by `POST /api/topics/{id}/unread` (Writes); the seen post still only moves forward. A thread is unread when the rule above says so, or when it holds the mark (t-1522, D-1522-1).

- A marked thread counts wherever an unread one does, followed or not, open or closed: the channel's bold, `unread.count` and the list behind it, General's and a role's count, and Recent's Unread. An unmarked thread the owner does not follow still counts nowhere. A marked thread with only the owner's post counts too. Its place in a list stays by its latest post.
- Opening the thread, Mark read, or a Mark all read that covers it clears the mark, and so does a dismiss or a close with a note. Reading on screen never does, nor does an opening whose read was made before the mark. A `/seen` from an older app clears it, as an opening does.
- A marked thread shows the unread sign with no number, since no reply in it is new. Counts of posts, such as `threads[].unread`, stay as they are, and `marked` says the thread is marked. Counts of threads take a marked thread as one, so two marked threads inside one Direct conversation are two in the role's count and in what a Mark all read returns. With new replies too, the fold shows their number as without the mark.
- A new post on a marked thread leaves it unread once, not twice.
- Inside a Direct conversation the mark is on the message's thread. The conversation's Unread row follows it: the row's last line, `last_id` and `direct_thread` are the marked thread's, so opening the row reaches the mark and clears it, and the row's place stays by the conversation's latest post. With several threads marked, the one with the latest post is taken, and when it is cleared the row moves to the next. If any thread inside has an unread post, the rule for a row with unread posts decides, and marks do not change it (D-1577-1).
- The mark is the owner's own. No role sees it, and marking sends no notification, starts no role and writes no event.

### Turn messages

A turn message is a post from `yardd` to one role that only tells it to take a turn. Its writer marks it (`posts.turn`) as it stores it; no read matches text. The templates of this kind (D-1512-1):

| Template | Where it is written |
|---|---|
| The message that asks a session chair to take its turn on a stand-up, in the stand-up's thread | roles.md section 4 |
| A due promise | roles.md section 2a |
| The notice that someone reacted to a role's post: the app already shows the reaction on the post | Reactions |

Everything that carries news is not one: a ledger outcome, a triage notice, a repeated-conflict report, alerts, parks and stopped jobs. A new template is visible unless its author marks it. Posts stored before the mark existed stay as they are.

A turn message counts nowhere the owner looks: not in a thread's posts, `replies`, newest post, unread mark, list position or preview, not in search or a summary, and it sends no notification. A thread whose every post is a turn message is in no list, and `GET /api/topics/{id}` answers 404 for it; a link to a turn message in any other thread opens that thread. A visible post that quotes one has a null `quote`. A thread whose root is a turn message reads as starting with its first post that is neither one nor an `event`: `kind`, `at`, `from`, `to`, `title` and every `root_*` field, its `reactions` and its search line are that post's, and `replies` counts the posts after it. `id`, `ticket` and `label` stay the thread's own, and a title set by a rename still titles it and is found by search. Roles' inboxes, activations and `yard read` give it as any post.

### Stand-ups

A stand-up's thread (roles.md section 4) opens on the chair's summary, with what the roles wrote to each other folded (D-1503-1, D-1512-1).

A post in it is for the owner when it is the summary, is to `owner` (a reply's `--to` is a tag) or replies to one of the owner's posts. Only those, when the owner did not write them, make the thread unread or send a notification: the reports and the roles' discussion do neither. The summary is sent as a thread entering Needs you is, under that switch, though the thread is not in Needs you. The chair resolves the stand-up right after the summary, so its close hides no unread post. A close with no summary gives no unread mark and no notification; a summary that arrives after the close gives both.

`posts[].folded` is true for a post written before the summary (every post while there is none) that is not the owner's and not for the owner. The root is one of them. A post after the summary is never folded.

`standup` on a thread entry and on `GET /api/topics/{id}`:

| Field | Type | Meaning |
|---|---|---|
| `summary` | object or null | `{id, at, sender, text, unread}` of the summary; null until there is one. `unread` is true while it is newer than the thread's read mark (Unread) |
| `line` | string | What the entry shows, below |
| `post` | integer or null | The post the entry's `root_text` is from, for a client that reads the thread for the rest of a cut `root_text`: the summary, and until there is one the post `line` is from; null while they are one of the fixed lines |
| `post_sender`, `post_at` | string or null, integer or null | The sender and time of the post `post` names; both null when it is null |
| `folded` | integer | How many posts are folded (`posts[].folded`), the root counted as one |
| `ended_without_summary` | bool | Closed with no summary. The app draws the line "This stand-up ended without a summary." where the summary would be; while open with no summary it draws the waiting line |

Where the app's thread opens is the one exception to "a thread opens at its newest post" (The thread; D-1513-1):

- While the summary is unread, the thread opens with the summary at the top of the screen and later posts below it. If all from the summary down fits, the thread sits at the bottom as any thread does.
- Once the summary has been read it opens at the newest post. "Read" is the thread's own read mark, so a mark moved back before the summary opens the thread on the summary again.
- With no summary, open or closed, it opens at the line that stands for one, by the same rule; the folded row and the posts for the owner follow it.
- A press that names a post (a notification, a search hit, a link, a quote) opens at that post. If the post is folded, the row unfolds first.

Opening on the summary marks the thread read by the rule every thread follows. However long the thread, the summary or the line stays where it is while posts load, and the oldest post after it that does not fold comes next. A summary that arrives while the thread is open does not move the reader's place.

A stand-up's entry reads the same wherever the thread is listed: a channel, Home, Recent and search results. `standup.line`, `headline`, `last` and `last_from` give the newest post for the owner written since the summary, the summary included (`last_from` its sender). `root_text`, `root_more` and `standup.post` are the summary's once there is one, whatever is written after it (`root_text` its whole text, cut as any root's), so an Inbox row shows the summary with the latest reply under it. Before there is one, all of them read "The roles are reading each other's reports. A summary follows.", and once closed without one "This stand-up ended without a summary.", with `last_from` the root's sender. With no summary, a post to the owner since the open, or since the close once closed, shows in place of the line. The app's entry draws its name, picture and time from `standup.post_sender` and `standup.post_at` when they are there, else from the root as any entry does (An entry). `last_id`, `last_at` and the list's order still follow the newest post. The rest of the thread is shaped as any other; `fixtures/standup.json` is one.

### Channels

A channel is a place to talk: something such as one design being built, or a flow of like threads that never ends. It is a row in `works` (`id`, `slug` (`[a-z][a-z0-9-]*`, unique), `name`, `scope`, `opened_by`, `hidden`, `at`). A channel stays current until hidden; the triage brief lists all unhidden channels together. Older apps continue to read `keeper: null` and `kind: "work"`. A root post carries `work` (a `works.id` or NULL). General is the threads with no channel that are not Direct, leaving out a `yardd` notice that needs nothing: a thread rooted by `yardd` that holds no post by the owner or a role (an `event`, such as a dismissal, does not count) and is not an open alert, an unanswered question, or anything else in Needs you (t-1194, D-1194-1). So a resolved or dismissed alert, and a notice to the owner such as "The queued CI job ... cleared", leave General's list, `general.*` and its unread count; no text is matched. The thread itself is unchanged: search, its ticket, `GET /api/topics/{id}` and its link still find it, and the first post in it by the owner or a role brings it back. A channel holds threads, and nothing nests: no channel holds another, and no channel follows a repo or a ticket ("Tickets", Channels are not tied to tickets).

| Command | Effect | Who |
|---|---|---|
| `yard work open --name <text> --slug <slug> --scope <one line>` | Adds a channel. `scope` says in one line what belongs in it | Any role; the owner |
| `yard topic place <topic> --work <slug>`, or `--general` | Sets the root's `work`, and writes an `event` in the thread | The triage role and the owner |
| `yard post ... --work <slug>` on a root | Opens the thread already placed | Anyone who may post the root |
| `yard work edit <slug> [--name <text>] [--scope <one line>]` | Changes a channel's name or purpose ("Editing and names") | The owner or the role that opened it |
| `yard work hide <slug>`, `yard work show <slug>` | Hides or shows a channel | The owner |

The triage role is `[console] triage`; unset, or with no console, the role `[tickets] unknown_filer` names (D-1708-1). It is not the chief of staff: triage is done in an activation, and the chief has none.

| Item | Rule |
|---|---|
| What a channel lists | Every thread placed in it, the owner subscribed or not. A thread the owner is not subscribed to is drawn as any other entry; the owner's mark is absent from its reply line. It never makes the channel bold or adds to a count unless the owner marked it unread, and is never in Needs you unless something in it waits on the owner. The owner's post in it subscribes the owner |
| Bold and counts | A channel is bold while it holds an unread thread (Unread). Its count is the threads in it that are unread, as a role's is (`direct[].unread`) |
| Keys | A channel with keys holds one open thread per thing: a root posted with `--work <slug> --key <text>` is refused while that channel holds an open thread with the same key, and the refusal names it |
| Hide | A channel's header has "Hide" under More. The channel leaves the Channels list and its threads leave every count. It stays stored, on the work, so every device agrees, and every read of it works as before. Any channel may be hidden; General and a role's page cannot |
| What still reaches the owner | A thread in a hidden channel that holds something in Needs you is in Needs you and sends its notification, as from any channel. Nothing else brings the channel back: a new post in it does not, because a channel that keeps coming back is not hidden |
| Finding it | "Hidden channels" is a row at the foot of Channels while any is hidden. It lists them by latest post; a press opens the channel, whose header then offers "Show in sidebar". Search finds a hidden channel and its threads |
| Alerts | An alert to the owner about a ticket goes in the channel of the newest thread on that ticket whose root is in a channel, otherwise General. An alert about no ticket goes to General. There is no alerts channel: Needs you already says what needs the owner |

Editing and names (t-1507, D-1507-1). `POST /api/works/{slug}` and `yard work edit` change a channel's `name` and `scope` (its purpose). Its slug never changes, so its threads, tickets, shelf and links stay. Who may change what:

- The owner changes any channel's name and purpose.
- A configured role changes those of a channel it opened, with `yard work edit`.
- A build or review job, or a role that did not open the channel, is refused, and the message says who may change it.
- The role is taken from the caller's token, never from an option. Every change is recorded in `work_events` with who made it, as the console's write is.

| Item | Rule |
|---|---|
| A shown name | A name may not equal the shown name of another channel, hidden ones included, or of General or Inbox, compared with case and outer spaces ignored and runs of spaces as one. It is refused 409: "<name> is already a channel", or "<name> is already a place in Yard". A channel's own name in another case or spacing is allowed. `POST /api/works` and `yard work open` make the same check beside the slug's, each in one transaction with its write, so of two writes of one name the second is refused |
| Slugs | A name whose slug another channel has, but which nothing shows, is allowed for an edit. A new channel is still refused a slug in use |
| Status channels | When another channel already shows "<repo> status", `yardd` opens the repo's status channel as "2: <repo> status", or the next free number |
| The record | Each write that changes something is one `work.edited` event with who made it and the old and new values (contracts.md). Nothing is posted in the channel |

### Alerts to the owner

An `alert` addressed to `owner` is a thread root, so trouble arrives as a thread the owner can answer in. `yardd`'s own alerts (a red main, CI that cannot run) are roots from `yardd`; a failing check on a ticket is no alert of `yardd`'s ("One rule for every card to the owner", the row "A role asks to merge past a failing check"). Alerts to the owner written before migration `202612031900_topic_members` are not roots. When `yardd` reads a repo's main green it writes "Main is green again; <n> merges were held" (`<n>` counts the tickets that waited: held merges and heads waiting with `main_red`) into that repo's red-main thread (first line `Main of <owner/name> is red: merges into it are held`), and the alert is resolved; a red main still open at startup is resolved on the first green read. Each passkey added will write one too, "New device added: <label>" (`identities.md` section 4; not built). An alert root is listed as a topic and left out of `alerts[]`.

### Direct

A message in Direct is an ordinary thread, as a message in a channel is (P-13101; roles.md section 10, "Direct threads with the owner"). What makes it Direct is its place: the owner and one role, no channel. The Direct conversation with a role is those threads, shown as one conversation. This replaces D-998-1, under which one standing topic held every message and its threads were worked out on each read.

- A message from the Direct composer (`POST /api/topics` with `to` the role) opens a thread. So does the role's own new post to the owner. `direct_splits` records the role, so the thread stays Direct with it whoever is tagged in later, and is never shown as General.
- A thread there has every action a channel's has: Reply, Rename, Subscribe, Mark unread and Move, each on that thread alone. Its seen mark, unread mark and quotes are an ordinary thread's.
- Moving a thread to a channel is `POST /api/topics/{id}/place`, as `yard topic place`: a plain placement, which keeps its session. It then shows only in that channel. Moving one to General leaves it Direct with its role, and no General placement event is written.
- A talk with several roles can be a thread in a channel. A role that tags another role into a Direct thread subscribes it, and the thread stays Direct with the first.
- **The app already installed** (rule 6 of t-1928). `GET /api/direct/{role}` answers `standing: null` and `threads: []`, which it already reads, and every message is in `topics[]`. A thread's read gives `direct_in: null` and `direct_split: true`, so its bar names the role and its menu is an ordinary thread's. The fields for a standing topic stay in every read, empty, until the app's own cleanup: wherever this document says what a field holds for a standing topic or a thread inside one, that case no longer arises. `yardd` has no code for either case (t-1975).
- An app that still has the old conversation open can send its root's id. `POST /api/topics/{id}/seen` on it answers ok and changes nothing, `unread` is refused 409 (`standing`), and a reply opens a thread of its own, or lands in the thread of the post it quotes.

### The owner as a participant

| The owner does | What happens |
|---|---|
| Starts a thread with no role named | A `post` from `owner` to the triage role, with the channel when the owner picked one. One exception: when the owner picked a channel and the first message tags a role, nothing is left to triage, so the post goes to the first role tagged and the triage role is not started |
| Starts a thread to one or more roles, or writes in Direct | A `post` from `owner` to that role, with no channel. With several roles the root is addressed to the first role named and all named roles are tagged, so each is subscribed and no other role gets it |
| Replies | A `post`. With a post selected, `reply_to` is that post and the screen shows it quoted above the reply. In Direct, Reply on a message opens its thread, and the reply joins that thread; the composer at the foot replies to the standing root, so its post is a new message (Direct) |
| Tags a role | Typing `@` in the box picks a role from a list; the page sends the picked names as `tags` beside the text, not as text for `yardd` to parse. The role is subscribed and an activation starts; on a reply, the roles tagged are the only ones started, plus any waiting on the owner (Who gets a post). Before sending, the app's reply box shows the tagged roles, else the quoted role, else `reply_goes_to.lead`, plus distinct `reply_goes_to.waiting` roles. `all` shows everyone. It updates with the draft and thread refresh; the server chooses again on send. Older servers without the field show tags and quoted roles only. The line is hidden for edits, card notes, stand-ups and empty drafts, or when no name is available (t-3020; app.md, The box on iPhone). |
| Refers to a post | `#<post id>` in a body renders as a link to that post in its thread |
| Refers to a ticket | `t-<n>` in a post's body is a link to that ticket's page; an id the store does not hold is left as text. The app cannot know the store: it links every `t-<n>` matched on a word boundary outside code spans, code blocks and a link's own text, and a press on an id the server does not hold (404) opens a page reading "No ticket t-<n>" with Back. That page is the app's form of the store rule |
| Answers a question card | `POST /api/questions/{id}/answer` takes optional `text`, stored after the option's key and label in the answer |

Triage. The triage role's activation places a thread the owner started with no role named, tags the roles that should answer, and writes one line saying so. It does not answer on their behalf. A duplicate of another of the owner's threads is not placed: the triage role replies in the duplicate itself, `--reply-to` the root, saying which thread it repeats. It writes nothing in the other thread, where it may not be subscribed, and a reply there would not settle the root's activation. System names a thread still untriaged an hour after it opened (`trouble[]`, kind `untriaged`).

### Rename

A thread's title is the stored title when one is set. `yard topic rename <post> --title <text>` sets it, and so does `POST /api/topics/{id}/title`. A title is not empty, at most 120 bytes and one line. Rename is in the thread's ⋯ menu, because search results, notifications and Forward's picker show the title.

### Whether the role has it

| Item | Rule |
|---|---|
| Picked up | A role has picked a post up when `yardd` first gave it to that role: returned from `yard wait --for <role>`, printed by `yard read --for <role>`, printed by `yard read --id` or `--topic` to a call made with that role's own token, or put in the brief of the role's job (an entry that the brief renders, not text a post body holds). A `--for` read made by anyone but that role records nothing. A `yard wait --for <role>` made by that role or by admin records the pick-up: until each role's session runs on yardd's host with its own token (identities.md section 1), role sessions call `yard` as admin, and `wait` is the call a session makes to receive its posts. Once role sessions hold role tokens, an admin wait records nothing again. `yardd` records the first time, per post and role (`post_pickups`: `post`, `role`, `at`) |
| Whose pick-up counts | Each role the owner's post went to: for a reply, the roles it starts (Who gets a post); for a root, each role subscribed to the thread when it is written |
| The tick | The owner's own post carries one tick at the end of its text: a bare check mark, grey when `yardd` has stored it, blue when every role above has picked it up. One tick, not two: stored and delivered are one moment here. Its label says the state, "Sent" or "Picked up by <role>, <time>", one line per role, so it is not told by colour alone. App only: a thread the owner started carries its root's tick on its entry in a channel, General included, and each of the owner's messages on a Direct page carries its own, with a thread under it or not; it turns blue on the list's own refresh. Only the root's pick-ups count on an entry. An entry a role or `yardd` started, and a stand-up's, has none, and neither do the Inbox, Home, Search and Recent rows, which draw a short line and not the post. An app given neither field draws no tick on an entry (t-1906). |
| What it does not say | That the role has read the message with understanding, or will act. A session that is running but busy picks a post up at its next wait |

### Whether anything is being done

| Item | Rule |
|---|---|
| `activity` | A thread carries `activity`, a list of `{role, state, since}`, one per role, empty when none. `working` means a job of that role started by this thread runs, since it started; `queued` means one waits to start, since it was queued. Otherwise `has_it` means the role picked up the thread's newest owner post and has not posted in the thread since, with the pick-up time. Working wins over queued, queued over has_it. The list is ordered by that precedence, then earliest `since`; a tie goes to the role the owner's post names first |
| On screen | The app draws one quiet line per queued or working role at the foot of the thread, for example "<role> is waiting to start, 1 min" or "<role> is working, 12 min". In a thread list row the first entry's line replaces the last line, including Recent under every filter. `has_it` draws no line: the tick already says that. A first reply does not clear the line; the session ending does. The elapsed time advances while the thread is open |
| A role that never answers | A queued or running session remains visible, and its time grows until it ends |

A role run as a session, not as a job `yardd` starts, shows neither a queued nor a working line: `yardd` cannot see what that session is doing. Its pick-up may still be recorded as `has_it`. What a role is doing while it works is in its session ("Sessions").

## What `yardd` posts

`yardd` posts only what someone must act on: a stop's notice to its taker, an alert, and a question to the owner. A notice that asks nothing of its reader (a report, a merge, a repair started, a pause) is an entry in the ticket's Activity or a line on System, never a post. Roles' posts are not limited this way: a role opens a thread about a ticket, or anything else, whenever it needs to talk.

### One rule for every card to the owner

One rule holds for every post `yardd` addresses to `owner`, and for a park whose taker is the owner.

| Part | Rule |
|---|---|
| The first line | What happened, as a sentence a person outside the factory can read. A host and a repo are named by name. This line is the headline and the row in Recent. It names a ticket by its id, never its title. Where it would pass the template headline's 70 characters, the parts filled in from data (a check's name, a repo, a host, what a role was doing) are cut, the longest first, each at a character and ending with "…", until it fits; the template's own words and a ticket's id are never cut, and no template's fixed words with an id pass 70 characters |
| What it means | One sentence on what is stopped or at risk: "<n> tickets on it wait", "Yard will not merge it", "Its work waits until tomorrow" |
| What you can do | Each way out as a control on the card with one line on its effect: a line that starts "Ask <role>: " is drawn as that button. Controls are kept in the detail, first, never in the body. A card with no control says "Nothing is needed from you" and who has it. Where that is always so, it is not a post: it is an Activity entry or a line on System. A card that names a role carries "Ask <role>", which starts a thread to that role with the card's first line quoted. Every alert card carries "Dismiss" last, with the line "Takes it out of Needs you. Yard still resolves it when its cause ends." (Needs you, Dismiss). Dismiss is not a way out: a card whose only control is Dismiss still says "Nothing is needed from you" |
| The evidence | The facts the first lines rest on, set out: check names, paths, counts. A time is the owner's local time (the zone of `[console] time_zone`, by default the host's) and how long ago; a duration is in minutes, hours or days. Never a count of seconds or milliseconds, never a full commit id (seven characters, linked when the commit is on GitHub) |
| The detail | A park's `seen` text, a command, a job's log names, a working directory and JSON go under "Show the detail", closed. Nothing above it depends on reading it. The post carries its detail apart from its text |
| Commands | A `yard` command is never the owner's way out. Where only a command does it, the card names the role that runs it, and the owner's reply reaches that role ("A reply to `yardd`" below) |
| Links | The ticket opens the ticket page. A pull request and a failed check link to GitHub when they exist there |
| When it ends | A card whose cause ends is resolved with one line saying so. A host card written before cards had a detail is found by its first words and is resolved the same way |

The rule is on the words `yardd` composes: text it quotes, a workflow's diff or the words of a recorded answer, is outside it.

The cards, by that rule:

| Card | First line | What it means, and what you can do |
|---|---|---|
| A park whose taker is the owner | The stop's headline ("A stop's notice" below) | Who handed it over and why, when it was moved. Controls: "Let it continue" and "Hand to a role", the two console writes parks.md gives the owner, each with its effect. The fields `reason`, `step`, `seen`, `logs` and the count are the detail |
| The `permissions:` question | "<id> edits a workflow that may do more than read code" when no job's access changes and there are no reasons for asking; otherwise "<id>: <first risk>" | "The `permissions:` question" below |
| A merge that waits for the owner (not built) | "<id> is ready to merge into <repo>" | What changed, whether tests and review passed, a link to the changes, and one button, Merge. Its content, what each press or close does, and the 409s of `POST /api/questions/{id}/answer` for it are in repo-policy.md section 4 |
| A host is down | "<Host> has been unreachable since <time>" | "<n> tickets on it wait." It stays an alert: only the owner may know the machine is gone for good. Nothing is needed while it may return; the card names the role that forgets a host (the first `[alerts] host` names, or its stand-in when that one is not set up; Alerts a role acts on), with "Ask <role>", and says what forgetting does: its tickets stop and go to roles, and work on it that was not pushed is lost. With no role set up it names none and has no Ask button; `yard host forget <host>` stays in the detail |
| GitHub does not answer for a repo; a check has been queued too long | "GitHub has not answered for <repo> for <duration>", "<id>: CI has been queued for <duration>" | How many tickets wait. "Nothing is needed from you: Yard carries on when it answers." |
| A taker has left a park unanswered (parks.md, the stale alert) | "<id> stopped for <duration>; <taker> has not acted" | "The ticket is stopped until someone takes it." Why it stopped, by the reason's headline. Control: "Hand to a role", with its effect |
| Main is red | "Main is red on <repo>: <check> failed" | "Merges are held until it is green." The check, linked, and the commit that turned it red. "Nothing is needed from you: <role> has it." It is resolved with "Main is green again; <n> merges were held" |
| A role asks to merge past a failing check | None of `yardd`'s: the role's question is the card. A `ci_failed` park goes to the role that takes it and to nobody else: the owner gets no card, no Needs you entry and no notification for it, and the park shows on the ticket and in System as any park does. Only a role that judges a merge past the check warranted asks the owner, with an ordinary question (`yard post --from <role> --to owner --kind question --ticket <id>`) | The role's reasons and the checks, linked: why the failure is not the change's fault, why waiting for a fix is worse, and the pull request. Under any question to the owner whose ticket's last record is a `ci_failed` park, the console adds "Yard will not merge it. Merging past it is yours alone, on GitHub", with the pull request's link (`GET /api/topics/{id}` gives `ci_failed`: `{pr, pr_url}` while that is so, else null; the words are the console's). The owner answers by replying in the thread; there is no merge control, since yard never merges past red CI |
| A role reached its day's token cap | "<Role> has used its tokens for today" | Used and cap in words ("12.4 of 12 million"). "Its work waits until <local time>." The evidence names the cap as the link `[max_tokens_per_day](#settings)`. "Ask <role>" is carried for the capped role |
| An activation ended badly twice | "<Role> failed twice on <what it was doing> on <machine>, not restarted", such as "Coordinator failed twice on t-924 on execution-host, not restarted" | How it ended, in words. "Yard will not start it again by itself." No control: restarting a role acts only on one that is running, and this one is not. The card names the role `console.yardd_replies_to` gives, else `unknown_filer`, which looks at why, with "Ask <role>". When that one is not set up, its stand-in (Alerts a role acts on) is never the role that failed; with no other role set up, the card has no "looks at why" and no Ask button, and says "Yard will not start it again by itself." in their place |

The host, GitHub, queued-check, token-cap and failed-activation cards go first to a role ("Alerts a role acts on" below); this table is what the owner reads when one reaches the owner.

### The `permissions:` question

A held push asks the owner only for the newly dangerous changes or uncertainty listed in identities.md section 5. Read-only changes still park for the workflow grant holder, without an owner question or answer wait. The card lets the owner answer when a question is needed.

| Part | Rule |
|---|---|
| Title | "<id> edits a workflow that may do more than read code" when both sides of every changed file can be read, no job's access differs and there are no reasons for asking; otherwise the ticket id and first applicable risk: contents write or write-all, "a job could write to the repo"; another write, "a job could write to <scope>"; id-token, "a job could sign in to outside services"; a secret, "a job could use a secret"; an environment, "a job could use an environment"; a trigger, "a workflow could run on <trigger>"; repository default, "a job could get the repository's default access"; otherwise "Yard can't tell what a workflow could do". The ticket title appears in the context, not the headline |
| What is compared | What each job may do, before and after. "Before" is the side identities.md section 5 measures against: the file at the remote branch's head when it is there, otherwise at the base branch's commit. Every part of the card, the diff included, uses that one pair. A job with its own `permissions:` has exactly that block; a job without one has the workflow's block; where neither is set the job has the repository's default, which the card calls "the repository's default". `yardd` does not know what it allows, so a job with the default on either side is never shown as narrowed. A job that is new had no access before, and one that is removed has none after: a new job with no block of its own or its workflow's is a job that ends on the repository's default, and is reported as one that falls back to it. A side that cannot be read as YAML, or whose `permissions:` or jobs are not in a form GitHub documents, gives no comparison: the card says "Yard cannot read <path> <before or after> the change", shows no lines in words, says "Cannot tell" for what it widens, recommends nothing and still carries the diff. Inside a block a scope not listed is none. `read-all`, `write-all` and `{}` are read as GitHub reads them |
| What changed | For each changed workflow file, its path, then the `permissions:` it had and the `permissions:` it will have, as two short blocks: the workflow's own and each job's that has one. "New file" or "File removed" stands in for the side that is absent. "None set" stands for a workflow with no `permissions:` key, with the line "Jobs without their own block then get the repository's default"; a job with no key is not listed, because it takes the workflow's |
| In words | One line per job and scope whose access differs: "<scope> is added with read", "<scope> is added with write", "<scope> goes from read to write", "<scope> goes from write to read", "<scope> is removed". When every job changes alike the job's name is left off. A job that moves to the repository's default reads "<job> falls back to the repository's default, which may allow writes"; one that moves off it reads "<job> moves from the repository's default to <block>" |
| Why it asks | One line per reason naming the workflow file and applicable job, scope, secret, environment or trigger; the approve option repeats them against. When both sides of every file can be read, no job's access differs and there are no reasons for asking, show "No permission changes." and option B says "The workflow stays as it is now." Otherwise option B says "The workflow change is not pushed." When there are no reasons, show the widening comparison instead. |
| A recommendation | When both sides of every file can be read, no job's access changes and there are no reasons for asking, "Approve: no permission changes." Otherwise the card recommends nothing. Neither option is marked recommended. |
| The whole change | After those lines, under "The whole change", each changed workflow file's diff, before to after, with three lines of context around edits, as a code block; comparison work and memory are bounded for unrelated long files, where replacing all lines is acceptable. It is cut at `console.workflow_diff_max_lines` lines a file with "<n> more lines" after it, which opens the rest in place: `yardd` records the whole diff with the question, and the setting bounds only what is drawn first. `yardd` holds both sides from the compare that parked the push. The card carries no link to GitHub: the commit is not pushed while the question is open, and may be on the lane's host only |

| Left out | The ticket's body, the job's output and the park's `seen` text |

### A reply to `yardd`

| Item | Rule |
|---|---|
| Who reads it | `yardd` tags a role on the owner's reply in a thread whose root is from `yardd`, only when the reply tags no role, quotes no role's post and no earlier post points at a role (Who gets a post, rule 4), in this order: the role that handed the card on, when one did; else the taker of the ticket's open park, when the thread is about a parked ticket and the taker is a role; else, on a merge card, the ticket's repo's role (repo-policy.md section 4; not built); else the role named by `console.yardd_replies_to`. In the thread of an app's report it is the role the report was sent to (The app's reports) |
| The setting | `console.yardd_replies_to`, an operating setting (settings.md): a role's name. Where it is not set, the role `unknown_filer` names, which every file has and which must be a role |
| What the role does | It answers in the thread. It cannot answer the question for the owner: the owner's own answer on the card is still what unparks |
| The question stays open | A reply in words does not answer a question. The card stays in Recent's Needs you until the owner answers it or the park ends another way |

### The app's reports

The app reports a launch that ended badly (app.md, "How the app last ended"). Nobody wrote those words, so the report is `yardd`'s post and not the owner's (t-1488, D-1488-1). It asks for work from the role that looks after the app, so it is a post, unlike a notice that asks nothing.

| Item | Rule |
|---|---|
| Route | `POST /api/app-reports` with `{"id", "text"}`, a session write. The request names no sender and no role |
| Role | `[console] app_reports = "<role>"`, a configured role; another name is a config error. Unset, the route answers 409 naming the setting, and the app keeps the report until it is set |
| The post | A `post` from `yardd` to that role, with no ticket, that opens a thread. Its headline is "Automatic report from the app" and the report's text is below it, so it is not held to the budget of `yardd`'s templates |
| Once | An `id` already taken answers with its thread again and writes nothing, so the app sends again whenever it got no answer |
| The role | It is woken as by any post to it, so one with `activations` on and no `max_tokens_per_day` is not started, and System says so (Who gets a post). Its brief shows `yardd` as the sender, with no owner mark |
| The owner | No push and nothing in Needs you. The owner can read and reply to the thread; the reply goes to the same role. Nothing in the report is the owner's message, answer or approval: a report reading "yes" answers no question |
| Older posts | Reports sent before this stay the owner's posts |

### Alerts a role acts on

A separate low-allowance warning goes through `alert_once` to every name of `[alerts] github` (default the chief), not through outage wait conditions or the six fault cards below. A dispatcher tick sends it strictly below a fifth of an App's current installation `core` limit. It names the App, remaining of limit, reset date and time in the owner's zone and the three largest method/routes in the last hour. Its persistent App/window key is included in its body, so restarts and further low responses do not repeat it. Nearby resets (within ten minutes) use the earliest logged matching installation `core` row's reset as the window, rather than rounding across a boundary. Each App and next hourly window alert independently; expired figures, other resources, App-signed answers and legacy nulls raise none. This warning holds no ticket and changes no request scheduling.

Six cards describe faults a role repairs. They go to that role, and reach the owner only when the role cannot or does not take them. The sixth, a stale park, differs as A stale park (below) says.

A card to the owner names only a role that is set up: one with a table in `[roles]` or `roles.d`. A built-in name with no table is not. When the role a card would name is not set up, the card names the first set-up role in name order instead, and with none it names no role; a role that is set up is named as written here. The opening line about a role that is not set up says no role is set up for it (the "not there" row below). Who gets the alert does not change (t-1765, D-1765-1).

| Card | Goes to | Setting, with its default |
|---|---|---|
| A host is down | The role that runs the machines, the chief of staff (roles.md section 1, Areas) | `[alerts] host = "<chief of staff>"` |
| GitHub does not answer for a repo | The same | `[alerts] github_repo = "<chief of staff>"` |
| A check has been queued too long | The same | `[alerts] ci_queued = "<chief of staff>"` |
| A role reached its day's token cap | The role that paces quota across repos, the chief of staff | `[alerts] token_cap = "<chief of staff>"` |
| An activation ended badly twice | The role that runs the machines | `[alerts] activation_failed = "<chief of staff>"` |
| A park went stale (parks.md section 4) | The backup of the park's taker | No key of its own |

An activation ends badly when it ends `unsettled`, `timeout`, `failed` or `compacted` (roles.md, How an activation ends). Its text is never read for a status: a non-zero exit or a harness-reported error is `failed`, and one that exits 0 ends by the store, `waiting` after posting to another role or adding a commitment, which counts toward no `activation_failed` alert, and `unsettled` with no write (D-1071-1, t-1074). An `unsettled` end is resumed once into its session; the alert comes from a second bad end in a row. An activation that declared its end with `yard activation end` ends as it declared on a clean exit (roles.md, How an activation ends).

A role's own failed-twice alert never goes to that role (t-1156, D-1156-1). When the first role `activation_failed` names is the failing role, the alert goes to that role's ratifier (`[roles.<name>] ratifier`, or its default) when it has one other than itself, else to the next role of the list that is not it, and the failing role gets no copy; the rest of the list still gets copies. With neither, the owner has it at once, as below. When the role it goes to cannot be reached, the owner has it as "not there".

Each role key takes a role's name or a list of names: the first takes the alert and the rest get a copy. A name that is not a configured role, or an empty list, fails config load. A role listed twice counts once. Yard records each copy when it writes it, so the alert's end closes every copy, whatever the list says by then. A copy written before yard recorded them is found by its text, whoever it went to. A role's close of its copy ends an alert a role may close (an activation that ended badly twice), as its close of the first role's post does, and a long writes list continues in the topic of each copy. A dispatch stop's alert goes to each role `[alerts] host` lists as a plain post, with no copy to close.

The same table routes the condition alerts of parks.md section 1, which are not among the six and get no owner card:

| Condition | Key, with its default |
|---|---|
| `main:<repo>` | `main`, unset: the repo's role (`[repos.<name>] role`) |
| `release:<repo>` | `release`, unset: the repo's role (`[repos.<name>] role`) |
| `workflow:<repo>:<workflow>:<run>.<attempt>` (order.md, A failed listed workflow starts the repo's role) | `workflow_failed`, unset: the repo's role (`[repos.<name>] role`) |
| `quota:<step>` | `quota = "<chief of staff>"` |
| `ci:<repo>` | `ci`, unset: the repo's role (`[repos.<name>] role`) |
| `fit:<step>` | `fit`, unset: the role `host` names |
| `session-log:<role>` (parks.md section 1: sessions ended over 15 minutes ago within 24 hours, including empty logs, not yet stored whole; one alert names the role and count, resolved when none remain) | `yardd`, unset: the role `host` names |
| `yardd:memory`, `yardd:cpu` | `yardd`, unset: the role `host` names |
| `github` | `github = ["<chief of staff>"]`, and every repo's role gets a copy |
| `stall:<ticket>`, `churn:<ticket>` (pipeline.md section 8, the watch) | `stall`, `churn`, each unset: the role of the ticket's repo (`[repos.<name>] role`) |
| `merge-stall:<repo>` (the watch) | no key: the repo's role (`[repos.<name>] role`) |
| `idle:<host>` (the watch) | `idle = "<chief of staff>"` |
| A failed check outside the repo's main checks (dispatcher) | `check_outside_main`, unset: the repo's role (`[repos.<name>] role`) |

The post to the role is the owner's card less the lines written to the owner ("Nothing is needed from you"): the same first line, what it means, and the detail. It is an `alert`, posted once.

One alert stands for a dead host: worker.md's, raised after `host_alert_secs`. parks.md section 1's `host:<name>` condition still holds the tickets that need the host and counts in the rounds report, but it raises no alert of its own. The host's other conditions, `host:<name>:disk`, `:memory` and `:harness`, keep their alerts after `[waits] alert_after_minutes`, and those go to the role `[alerts] host` names. They are not among the six alerts, so they get no owner card, hand-on or time limit. Amended: owner 2026-12-19, one role per repo. The machines' alerts and quota go to the chief of staff; a repo's own conditions go to its role.

An alert from `yardd` to a role is the root of a thread, with `yardd` and the role subscribed, so its notes stay with the alert. It waits for the fixed-clock `alerts` activation described in roles.md, Alert sweeps, or for the shared sweep when it is on, except for the immediate ones named there: second-review alerts and reminders, `release:<repo>` and `workflow:` alerts.

An alert is resolved when its cause ends, shown on the thread with the clearing line; resolving does not close the thread. Where `yardd` sees the cause end (a wait condition, a host that is down, a token cap, which ends when the day turns), only `yardd` resolves it, and the clearing line is the resolving post in the alert's own thread, never a new root (t-1194). An alert with no end `yardd` can see (a failed activation, worker.md's `tools_failed`) is resolved explicitly by its role with `yard resolve`, ending the owner's time limit. `yardd` also resolves a failed-activation alert when an activation of the failing role next ends well (A role that keeps failing, below). Only the role's reply naming the alert post with `--reply-to` marks delivery; a reply does not resolve it. However a role's alert is resolved, an owner's card made from it is resolved with it, with the same line.

The owner gets one of these as an `alert`, built by the card table above, whose "what it means" opens with why it came. Three ways:

| Way | Rule | The opening line |
|---|---|---|
| The role hands it on | `yard alert hand <post> --why <text>`, by the alert's role or any role. `yardd` posts the owner's card and subscribes the role that ran it to that card's thread, so the owner's reply reaches it. Refused on a post that is not one of these six alerts, on one whose cause has ended, and on one the owner already has | "<Role>: <its words>" |
| The role is not there | When the alert is due, the role it would go to is the role the card is about (for a failed-twice alert, only when that role has no ratifier and the list no other role), or cannot be reached: it has not been present for `[alerts] present_minutes` (default 20) and no activation can start for it, whatever the cause: it has none configured, it has no token cap and so may not be started, it is past its cap, or it was not restarted after failing twice. The alert goes to `owner` at once and not to the role | "<Role> would have had this and is not running." When the role is the card's subject: "This is about <role>, which would have had it." When the role is not set up (Alerts a role acts on), either way: "No role is set up for this." |
| The role goes quiet | The cause is still open and `[alerts] owner_after_minutes` (default 60) have passed since the alert or the role's last reply on it, whichever is later. A reply of any kind counts and starts the time again | "<Role> has had this for <duration> and last answered <duration> ago." (or "has not answered") |

- The owner gets a card at most once per alert, whichever way comes first.
- A role is present while it has a connected `yard wait` (parks.md section 4), and for `[alerts] present_minutes` after its last `yard wait` ended or its last write (a post, or a record on a ticket: an unpark, answer, move, ruling or note), whichever is later. A role between two waits is present. Writes are read from the store, so a restart does not forget them.
- When `yardd` starts, every role counts as present for `present_minutes` from the start, since waiters reconnect after a restart. No alert reaches the owner as "not there" inside that window; one still due after it is judged then.
- When more than three owner cards come due in one pass, `yardd` posts one card instead: "<n> things wait on you", a line per alert with its opening line and a link to its thread, where its controls are. Each alert still counts as sent, so none is sent again.
- Nothing else `yardd` writes is addressed to the owner: the cards in this table, the 24-hour card of a park, the red-main and failing-check cards, and a park or question whose taker is the owner.
- A waiter on the host that is down does not count. For a host's alert, a `yard wait` whose connection comes from that host is not a connected waiter, since a dead machine's connection can stay half open. A role whose only waiter is there, and for which no activation can start, is not there, and the owner gets the card at once. An activation that can start still reaches the role: activations run beside `yardd`, which is up if it is writing the alert. It can start while the local activation host is not held and the role has not failed twice and been left unrestarted. With no worker of the failed host connected since `yardd` started, its address is not known, and a waiter from any address does not count.
- A host that is down: the role decides whether the machine may return. Forgetting a host loses work that was not pushed, and hardware is the owner's, so the role hands the card on when the machine needs hands or is gone for good.
- The token cap: the role decides whether the work can wait for the reset, and hands the card on when it cannot, since the number is the owner's (roles.md).
- The red-main and failing-check cards go to the owner as before, and so does a park or question whose taker is the owner.
- A recorded answer that counts at once, a keep-list one for its recorder only included (t-1452), writes the owner no post, thread or push (t-1451). It is in Settings, "Answers recorded for you", and is the event line in the thread it is about. A `pending` one is its confirm card in Needs you.

#### A stale park

A stale park's alert (parks.md section 4, which holds its rules; t-1370, D-1370-1) differs from the other alerts a role acts on in this:

| What | Difference |
|---|---|
| Who gets it | The backup of the park's taker: its ratifier when it has one other than itself, else the first role of `[alerts] activation_failed` that is not it. No role gets a copy |
| The role goes quiet | The owner gets it 60 minutes after it was sent, whatever `owner_after_minutes` says, and a reply does not start the time again |
| Ending | An unpark, answer, move or ruling on the ticket by the backup or the taker ends it, as does the park moving or ending |
| `yard resolve` | Refused without `--text`: closing it needs a reason |
| A day parked | A second card, to the owner and no role, for a park that has stood 24 hours. Nothing a role does here prevents it |

#### A role that keeps failing

One fault gives one alert, not one per piece of work (t-1369). While a failed-twice alert about a role is open:

| Rule | Detail |
|---|---|
| Gathering | A further failed-twice of that role writes no new alert, card, push or badge. Each thread of the open one (the role's, the owner's card and the copies) gets a line naming the work, with the writes of a compacted activation under it in full, and the card says how many pieces of work are affected. Each ticket or thread counts once, however it got in. A card made later from the alert carries the lines too. What the role itself is told does not change: its next activation on that work gets the compacted run and its final text in its brief, and its activations on other work get the writes as headlines (roles.md, sections 3 and 10) |
| Parks | A park whose taker is that role raises no stale alert (parks.md section 4). When it would have gone stale, the alert counts it and gets a line for it |
| Who and how | Who gets the first alert, and how it reaches the owner, are as above. Another role's failures have their own alert |
| When it ends | An activation of that role ends `settled` or `waiting`, or the alert is closed as above. A start ends nothing: a fault that lets a job start and then fail would raise the alert again at each retry. A failure after it has ended raises a new one |
| The reminder | Once, when the alert has been open 60 minutes, with the count then. When the owner has the card, it gets the line "Still failing after 60 minutes: 14 pieces of work", which sends one push. When a role holds the alert, the owner's card is made then, in the usual way, with that as its opening line: it is the reminder, and the role gets no second one. |
| Alerts from before this rule | A role with several failed-twice alerts open when this rule was deployed keeps the oldest. The next pass adds the others' work to it, one line each naming the old alert, and ends the others, with no new card or push. The one kept gets its reminder like any other |

All of it is in the store, so a restart of `yardd` loses none of it.

### A stop's notice

A park opens no thread. It is an entry in the ticket page's Activity and a notice addressed to its taker in no thread, which wakes the taker as any post to it does; a park the owner takes is in Recent's Needs you. `yard unpark --why <text>` records why on the Activity entry; the hand push of a held workflow commit (identities.md section 5) records its sha there. `yardd`'s other notices about one ticket (reports, conflict notes) go to its Activity.

| Part | Rule |
|---|---|
| Headline | `<id> stopped in <step>: <cause>`, such as `t-596 stopped in diagnose: the box was overloaded`. `<step>` is the park's step as recorded; a park at merge reads `stopped before merge`, one with no step `stopped`. Cut to 70 characters in the cause only: 69 and "…" |
| Cause | The `summary` of the job's form when the job that stopped wrote one; otherwise the per-reason cause below, which names the thing yard holds; otherwise the reason's headline in the Headlines table |
| Body, first paragraph | What happened, in at most three sentences: the job's `details` (or `question`, cut to 400 bytes at a sentence end), or for a park no job wrote, the facts the per-reason cause is built from |
| Body, next step | One line starting `Next:` with what ends the stop for this reason, such as `Next: unpark when yardd's host is quieter.` Fixed per reason, in the per-reason table. To a role the line keeps its command, `(yard unpark t-596)`; to the owner the body drops it and the detail holds the whole line, command included |
| Title | `Ticket: <full title>`, never cut, opens the detail: the body names the ticket by its id only |
| To the owner | The same headline and body, and when the owner is the taker, the two controls of the park card, kept in the detail |
| Detail | As for every card: under "Show the detail" |

The notice goes to the taker only, so it carries no line naming whom it waits on. It names the id in the headline: it is the one handle a reader types into a command, and the title opens the detail.

The form of `yard job end` (pipeline.md, section 2) takes `summary` on the `blocked` and `question` outcomes: one line of at most 80 bytes saying what stopped the job, in words a reader with no context follows, such as "the box was overloaded", "the test needs a GitHub state the fake can't give", "two findings still open in drive.rs". Required on both. A form whose `summary` is blank, over 80 bytes or holds a newline is refused with the rule, and the job corrects it in the same session, as with any refused form.

Each brief that lists the `blocked` and `question` outcomes (`build.md`, `fix.md`, `merge.md`, `diagnose.md`, `questions.md`, `questions-task.md`) carries, word for word:

> Add `summary`: one line of at most 80 bytes saying what stopped you, for a reader who has not seen the ticket. Say the thing, not the category: "the box was overloaded", not "an environment problem".

Parks no job wrote:

| Reason | Cause | Next |
|---|---|---|
| `merge_conflict` | `conflicts with main in <first file> and <n> more files` | `Next: repair the conflict, or unpark to let a fix job try (yard unpark <id>).` |
| `ci_failed` | `<check name> failed after a fix`; for a shared failure (`seen` `shared failure: ...`), `<tests> also fail on <tickets>` | `Next: read the failing check, then unpark with a ruling (yard unpark <id> --ruling <text>).` |
| `ci_missing` | `no check started on <short sha>`, with `: the PR conflicts with main` when GitHub reports it | `Next: unpark once checks can run (yard unpark <id>).` |
| `merge_refused` | `GitHub refused the merge: <GitHub's message, first line>` | `Next: fix what GitHub names, then unpark (yard unpark <id>).` |
| `head_moved` | `someone else pushed to <branch>` | `Next: decide whose commits stay, then unpark (yard unpark <id>).` |
| `finding_stuck` | `still open after two fixes: <the finding's first line>` | `Next: settle the finding (yard settle <id>) or unpark with a ruling (yard unpark <id> --ruling <text>).` |
| `round_limit`, `no_progress` | `<n> rounds without progress` | `Next: rule on what is left, then unpark (yard unpark <id> --ruling <text>).` |
| `spend.stopped` | `reached its spending limit of <limit>` | `Next: unpark if the rest is worth it (yard unpark <id>).` |
| `workflow_edit` | `it edits <workflow path>` | `Next: the workflows grant holder follows the park's instructions, then unparks (yard unpark <id>).` |
| `pr_closed` | `its pull request was closed without merging` | `Next: reopen it and unpark, or close the ticket.` |
| `merge_workflow` | The reason's headline in the Headlines table: `Merge this PR by hand: it changes a workflow file` | `Next: merge the PR by hand with --match-head-commit, as the detail says, then unpark (yard unpark <id>).` |
| `nothing_built` | `the builder made no change` | `Next: rule on what to build, then unpark (yard unpark <id> --ruling <text>).` |
| `stopped` | `stopped by <actor>: <first line of --why>` | `Next: unpark when it should run again (yard unpark <id>).` |
| `pass_failed` | `yard failed three times on this: <last error, first line>` | `Next: fix yard, then unpark (yard unpark <id>).` |
| `host_lost` | `lost <host> at <clock time>: <the worker's last error or "no word from it">` | `Next: unpark once <host> reconnects, or it runs on another host when one fits (yard unpark <id>).` |
| `too_big` | `the change is <n> lines: split it or rule it whole` | `Next: split it into tickets and close it, or rule that it stays whole (yard unpark <id> --ruling <text>).` |
| `host_fit`, `ready_failed`, `imported`, any other | The reason's headline in the Headlines table | `Next: read the detail, then unpark or close (yard unpark <id>).` |

A job-written park (`questions`, `question`, `spec_gap`, `environment`, `denied`, `main_red`, `job_failed`) uses the job's `summary` and these next steps: questions and question `Next: answer it (yard answer <id> --text <text>).`; spec_gap `Next: decide it (yard unpark <id> --ruling <text>).`; environment `Next: unpark when the host is fixed or quieter (yard unpark <id>).`; denied `Next: rule on the command (parks.md, denied).`; job_failed `Next: read the log, then unpark or close (yard unpark <id>).`

The same rules hold for `yardd`'s `alert` posts to a role: the news first, with the ticket id where there is one; no line telling the addressee what it already is; a ticket's title, when given, in the detail in full and never in the headline.

A model does not write these headlines: they come from templates.

### One template for every post `yardd` writes

Every post `yardd` writes itself (an alert, a park, a due, a stop's notice), to the owner or to a role, is held to one budget (t-1157, D-1157-1). It replaces the 140-byte cut for `yardd`'s templates; roles' own posts are stored as written, and their headline is the 140-byte fit above.

| Part | Budget |
|---|---|
| Headline | At most 70 characters: what happened and the ticket's id, never its title. A longer one is cut to 69 characters and "…". It is redacted before it is cut, so a cut never leaves part of a host name |
| Body | At most 3 lines below the headline, each at most 100 characters, the whole text at most 300 bytes: why, and what happens next. Nothing that repeats the headline |
| Detail | Controls and what they do, "Ask <role>" lines, commands, paths, `Ticket: <title>`, evidence lists and a park's fields. The CLI prints it; the console keeps it under "Show the detail" |

One fitter enforces the budget where a post is stored (`fit_text`, `src/store/posts.rs`), for every `alert`, `park` and `due` from `yardd` in no thread: what passes the budget is moved, whole, to the front of the detail, with a cut headline kept whole there first. A body line past 100 characters is shown cut and kept whole in the detail. A lookup that finds an earlier post by its text (an alert raised once, a red main to resolve, a quick_check report already made) matches the detail too, since a long name may now sit there.

The templates, each fixed by a test to the budget:

| Template | Headline |
|---|---|
| A host is down | "<Host> has been unreachable since <time>"; the review worker's "The review worker has been unreachable since <time>" |
| GitHub does not answer | "GitHub has not answered for <repo> for <duration>" |
| CI queued too long | "<id>: CI has been queued for <duration>" |
| Main is red | "Main is red on <repo>: <check> failed" |
| Token cap | "<Role> has used its tokens for today" |
| Activation failed twice | "<Role> failed twice on <id or what it was doing>, not restarted" |
| Activation compacted | "<Role> was compacted on <id or what it was doing>, started again fresh" |
| Stale park | "<id> stopped for <duration>; <taker> has not acted" |
| A park, a stop's notice | "<id> stopped in <step>: <cause>" ("A stop's notice") |
| A condition (wait) fired | "Wait <name>: <short>" |
| The `permissions:` question | "<id> edits a workflow that may do more than read code" when no job's access changes and there are no reasons for asking; otherwise "<id>: <first risk>" |
| A job moved to tools | "<actor> moved job <job> to tools <tools>" |
| quick_check | "The store failed quick_check at <time>; it passes now", "yardd cannot read the quick_check marker" |
| The skills pack is not read (skills.md) | "The skills pack could not be read for an hour" |
| A due | Its commitment's headline; the trigger and what matched go in the detail |

## Tickets

### What a ticket carries

Every fact on a ticket is one of three sorts, by who sets it and what reads it.

| Sort | Facts | Rule |
|---|---|---|
| Kept by yard | State (queued, running, parked, waiting, done); what it waits on (a ticket, a hold's date, a park's role); who owes the next step; who filed it and when; jobs, rounds and spend; its issue, PR and thread | Never set by hand and never a label |
| Set at filing, read by code | Repo; kind (bug, task); tier; milestone, one or none; priority | Fields, checked on entry, one value each |
| Set at filing, read by the owner | Summary, one plain line; visible, yes or no (descriptions.md section 2) | Fields, checked on entry; `yard ticket edit` changes them |
| Added to find things | Labels: free text, any number. An area is a label, `area:<name>`, since it never finishes and a ticket can touch two | No code acts on a label |

Yard keeps state itself, so labels never carry it, and a field the dispatcher reads cannot be misspelled.

### Milestones

A milestone is what the work is for, and it is finished when its tickets are all closed. For Fiber it is a release (`v0.0.2`); for yard a milestone such as one design change's tickets, or `health`. The store, the CLI, the API and the page all call it `milestone`: the ticket's `milestone`, `--milestone`, `yard ticket milestone`, the API's `milestone`, the "Milestone" menu and "By milestone".

| Item | Rule |
|---|---|
| The table | `milestones` (`repo`, `name`, `rank`). The migration creates it from the names in use, ranked in the order each was first used; no migration renames the column. A repo's `[repos."<owner>/<name>"] milestones` list is read once, at the first start after the migration: its names rank first, in its order, then the other names by first use. After that only the table orders; the config still loads with the key, and `yard doctor` says it is not read |
| A new milestone | Created the first time a ticket names it, ranked last |
| Changing the order | `yard milestone rank <name> <n> --why <text>` moves the milestone to place `n`, counted from 1, and the ones between move by one place, so ranks stay 1 to the count with no gap and no tie. An `n` past the end is the end. Any role or admin; a lane is refused. Ranks are per repo; `--repo <owner>/<name>` is needed only when more than one repo has a milestone of that name, and is refused without it |
| Reading the order | `yard milestone list` prints each unfinished milestone in order with its rank and its open and done ticket counts, grouped by repo, and ends with one line saying how many finished ones it left out; `--all` prints them all; `--repo` lists one |
| Finished | A milestone with no open ticket (its tickets are all closed, or none holds it). Worked out from the tickets: no command and nothing stored. It keeps its rank, and past tickets keep their milestone. An open ticket that takes it makes it unfinished again |
| Finished, in the menus | The Milestone menu offers no finished milestone unless the list is showing done tickets (the Done tab, or the State menu on Done) |
| Finished, on GitHub | `yardd`'s issue sync closes the GitHub milestone of a finished one and opens it again when it is unfinished. It tells GitHub only when this changes, and once after each start, which closes those already finished. It makes no milestone to close it; one GitHub did not have is looked for again at each issue poll, since a later issue may make it there |
| When it takes effect | At the dispatcher's next tick. A ticket already running is not stopped for one that now ranks ahead of it, as with priority (order.md section 3) |
| The record | `milestone.ranked` {`repo`, `name`, `from`, `to`, `by`, `why`} |
| What the order does | Urgent tickets first, by the time `urgent` was set, with a red main's marked fix ahead of them (order.md section 3); then milestone rank, no milestone last; then normal before low; then id. A ticket's milestone is the earliest-ranked among its own and those of every open ticket it blocks. No code orders by a label |
| Area labels | The migration gives a ticket whose title has a series word the label `area:<word>`, and leaves the title. The series word is the text before the title's first colon when its last token holds a digit: the words before that token, lowercased and joined by hyphens ("Console 62:" gives `area:console`, "Review rounds 3:" `area:review-rounds`), or, when the token is the only one, its letters ("RR11:" gives `area:rr`). "docs:" and "Host fails test:" give none. The empty `labels` field holds labels, and the unused `works.kind = design` goes |
| The page | Shows the order and does not change it. Changing it from the console would be one more signed write, for an act done a few times a year |

### Channels are not tied to tickets

A channel is a place to talk, made when someone needs one. No channel follows a milestone or a label, and a ticket names no channel. A thread with a post whose text names `t-<n>`, and the ticket's comment thread (Comments on a ticket), is linked to that ticket: `GET /api/tickets/{id}` gives `threads[]`, `{topic, title, place}`, and the page's Decisions tab lists them. A role continuing a ticket's conversation replies in the thread it is already in. With none, it starts one in the channel whose subject fits, and when no channel fits it opens a new one (`yard work open <name>`) rather than piling the thread into General. General is for what spans the whole factory.

### Notices live on the ticket

| Item | Rule |
|---|---|
| A notice to a role | Yard's notice about a ticket (a park, a stop, a repaired conflict, outside comments, a wait) is a line in the ticket's activity log and is delivered to the role. It opens no thread and is drawn in no channel. A notice `yardd` writes about a ticket (a repeated-conflict report, outside comments) records a `notice.sent` event with its taker and headline in the same transaction, and the ticket's Activity draws it as "Notice to <taker>: <headline>" |
| A ruling | `yard unpark`, `yard settle` and `yard park move` by a role require a reason (`--ruling`). It is stored as `ruling` on the event the command appends (`unparked`, `findings.settled`, `park.moved`; contracts.md) and drawn on that event's activity line. The command with no reason is refused: "a role's <command> needs --ruling: the reason, in one line". The owner and admin are not refused, nor a role's `unpark` of a `workflow_edit` park whose pushed head is on the remote, which records the push the role made (parks.md section 3b, t-1061); with no reason `settle` records no decision and the event stores no `ruling`. `settle --text` and `park move --why` are older names of `--ruling`, and yardd reads an older client's `text` or `why` as the ruling. On `findings.settled` and `park.moved`, `ruling` is the reason's text; a `park.moved` from before t-1036 holds it as `why` and is drawn the same, with no migration. On `unparked`, `ruling` was already the name of the decision that holds the reason, which the position fold reads as a ruled unpark, so the line draws that decision's text and name; a bare unpark's reason is `--why`, stored as `why` and drawn as its ruling (t-1036) |
| A notice to the owner | Is in Needs you and opens the ticket's page with its park at the top. One with no ticket follows "One rule for every card to the owner" |

### The Tickets place

The look: `mocks/mac/mock-tickets.html`.

| Item | Rule |
|---|---|
| Order | Newest first by ticket number, every ticket open or done, so any ticket is found here. A sort menu also offers oldest, recently updated (the time of the ticket's latest event), milestone order (milestone rank, then priority, then number) and "By milestone" |
| By milestone | The list is grouped under each milestone in milestone order, then "No milestone". A group's header holds a chevron, the name, "<n> of <m> done" and a thin bar of that share, and folds; the first two open groups start open. Inside a group: parked, running, ready, blocked, held, then by priority, then by number. It is a sort, not the standing view: a count of tickets says nothing of what is working or failing, which is what a report is for |
| Repository switch | Above the list at every width (t-1706): All, then one choice per repository, and one press shows only that repository's tickets. The tabs, their counts, the "<n> tickets" line and the menus' entries follow it. A choice reads as the name after the slash, first letter capitalised, its accessible name the full `owner/name`; repositories with the same short name read as their full names. The choices are the repositories of the tickets read since the app started, and one once read stays until the app quits; with fewer than two no switch is drawn. Choices that do not fit on one line scroll sideways. The choice is kept on the device. While no ticket of the kept repository has been read since the app started, All is used and the kept choice stays stored; once one has been read the kept choice is used, even while it is the only repository read and no switch is drawn; a repository the owner presses stays chosen with no row to show. Changing it on Done reads the first closed page with `repo=`, and a page asked for an earlier choice is dropped. A console that sends no `repo_full` gets no switch |
| A row | A state mark; the title on the first line, wrapping in full; under it the summary in the small muted ink, wrapping in full, when the ticket has one (none is drawn for a `null`); and a quiet line: `t-<n>`, its age (since `created_at`), the pull request while it has one open, the milestone or "no milestone", then its chips. With All chosen it also names its repository, in the switch's words. Chips sit on the second line after the facts and wrap with it, never on a line of their own. At the right, across both lines, what it is doing or waits on, from the list's `park`, `host`, `position`, `hold_until` and `blocked_by`: a running ticket's step and host; a hold's date; "waits on t-<n>" for the first open blocker; a park, drawn in the warning ink with its role, cause and age |
| Chips | "urgent" first, then labels, then "bug", each 18px tall |
| States | Ready: nothing holds it, drawn as a grey ring. Running: a ring with a centre dot. Parked: a filled disc in the warning colour. Blocked: a ring holding a bar, for a ticket that waits on another. Held: a dashed ring, for a hold with a date. Done: a disc holding a check. Each mark has its state as its accessible name |
| Above the list | The tabs Open, Running, Parked and Done with counts; the text filter; then the State, Labels, Milestone and Kind menus and the sort menu. The State menu lists "All states" and each state with its mark and count, so it is also the legend, and no other legend is drawn. The Labels menu shows each label's open and done counts. A menu with a choice made shows the choice and an accent border |
| A filtered arrival | The ticket page's milestone or a label opens the list on All repositories, leaving the kept choice as it is, with only that filter set: the default sort, an empty text filter, and the tab that holds the ticket just left, Open for one ready, blocked or held, else Running, Parked or Done. The Labels menu chooses one label at a time; several labels are not built (D-713-1) |
| When narrow | By the card's own width: under 1080px the filter shortens; under 920px Labels, Milestone and Kind fold into one "Filters" menu (the repository switch stays out and is not counted in "Filters · n"); under 760px the tabs fold into one menu naming the current tab and the filter into a search button |
| Long titles | A title wraps in full, never cut with an ellipsis. A title too long for a row is fixed where it is written, not hidden in the list |
| A press | From 900px, opens the ticket in a second card beside the list ("Two cards"), whose header holds `t-<n>`, "Open as a page", ⋯ and Close. Under 900px it opens the ticket's page |

### The ticket page

The page has a head and four tabs, the same on the Mac and the iPhone, in the second card and on a full page (D-1493-1). The mock `mocks/mac/mock-ticket.html` predates the tabs: only its colours and its status block still hold (`mocks/README.md`, Out of date).

| Part | Rule |
|---|---|
| Width | One column at every width, at most 760px and centred. Nothing stands beside it |
| The head | "← Tickets" on a page and nothing in the second card; then, on every tab, the title, the status block and the row of tabs. The head and the tabs stay while the open tab's content scrolls. Where the window is too short, so that they would leave the content under half the height below the header, the title and the status block scroll away with the content and the tabs stay at the top |
| The status block | The state's mark, one sentence of what the ticket is doing, and where it helps a quiet second line. Running: the step and host, then "Started <time>"; Stop is at the right (the next row). Merged: "Merged <date> after <n> review rounds." Closed without merging (`position` is `closed` or `closed: <reason>`): "Closed <date>: <reason>", omitting a missing date or reason, never review rounds. Ready, blocked and held: what it waits on. Parked: the block is filled in the soft warning colour with a bar at its left; the sentence is "Parked for <role>: <cause>.", the second line gives the park's reason and since when, and Unpark and Answer are at the right. The page's buttons are Unpark, Answer and, on a running ticket, Stop (the next row); Move to a role is in ⋯ |
| Stop | Drawn in the status block of a running ticket on every tab, as a plain button and never the main action: a ticket whose group is `flight` or `running`, which is the one `stop-lane` takes, so a CI wait too; not a waiting, parked, ready, blocked, held or done ticket (t-1518). Its press opens the Stop a lane form (the one Settings opens, with this ticket chosen), whose reason is required: a blank reason sends nothing and says "Say why you are stopping it". Confirm sends `POST /api/actions/stop-lane` with `{"ticket", "why"}` through the same sign-in and passkey as Settings. While the write is out Confirm is disabled, so a second press sends nothing. An accepted Stop closes the form and reads the ticket again; the head reads "Stopping…" with Stop disabled until a read shows the ticket parked. A 200 `text` with a second line is a warning: it shows as one line under the head, in the console's words, with a close button, and goes when it is closed, on a read that shows the ticket parked, or when the page is left; an answer with no second line adds none. A refused or failed write keeps the form open with the reason typed and "Not sent: <the console's words>" in its place (409 says "<id> is not running", "<id> is already parked" or "<id> is closed"). A refused write also reads the ticket again when the form is closed, since the ticket may have ended or parked. Settings' Stop a lane is unchanged. |
| Edit title and text | On an open ticket whose read includes `body`, ⋯ offers "Edit title and text" (t-3064). It opens "Edit ticket" with Title and the whole Text as Markdown source: a bottom sheet over the dimmed phone page, the app's dialog on the Mac, with Cancel and Save at the bottom right. Save sends only changed fields with the revision read, and is disabled while the write is out or nothing changed. A refusal keeps both fields and says "Not sent: <the console's words>". An accepted write closes the sheet and rereads the page from the server, never optimistically from the draft. A running job at opening shows the amber warning "A build is running and keeps the old text." and "Save anyway", sending `running: true`. A 409 `confirm` keeps the draft, lists the server's reasons, and offers the same confirmed save. A 409 `stale` keeps the draft, says "The ticket changed since it was opened.", and offers "See the new text" (load the returned title and body into the fields at the new revision) and "Save mine anyway" (resend the changed fields at that revision). Closed tickets and older servers without `body` offer no editor. The list, board and ticket previews remain read-only; existing page actions stay where they are. |
| Hold and close | An open ticket with `body` offers Hold and Close ticket in ⋯ (t-3066). Hold selects a start date or a merge hold with a reason; active start or external holds and merge holds each offer their own removal, so clearing one never clears the other. Close selects won't do, duplicate, split or abandoned, an optional note, and for a duplicate another ticket. A running job shows the warning that closing stops it but saves its work, with the button labeled Stop and close. The first close sends no confirmation, even when a job is known to be running, so the server can report every reason, including an open PR. These are signed action writes. A 409 `confirm` shows the server's reasons and offers a confirmed write; refusals keep the draft and show the server's words, pending writes disable the button, and success rereads the server. Closed tickets and older servers without `body` offer none of these controls. Phone forms are sheets and Mac forms dialogs. |
| Answer | Always drawn on a parked ticket and never disabled: a park always waits on someone, and Answer is how the owner speaks to it. With `question` set it opens that question; else it opens the ticket's newest linked thread with the box focused; with no linked thread it opens the Direct conversation with the park's taker, the box focused and starting "t-<n>: ". A job-failed park takes the second or third case |
| The tabs | Overview, Activity, Decisions, Runs, in that order. Overview opens first. A quiet count stands beside a name: Activity its phases, Decisions the rulings (not the threads), Runs the rows it lists. A zero is left off, and Activity's failures are not counted. A tab with nothing in it stays and says so in one line. A tab opens at the top of its content; in a short window whose head is scrolled off, the head stays off |
| The open tab | Kept for each ticket while the app runs, in the card and on the page alike; it is not kept on the device. A link to a decision (`D-<t>-<n>`) opens Decisions scrolled to it, or at its top when the page does not list it. The run page's ticket link opens Runs. Back from a run, a log or a search hit returns to where the reader came from |
| The tabs by keyboard | The row is one stop for Tab. Left and Right move to the tab beside, Home and End to the first and last, and the tab reached opens. They are announced as tabs in a tab list, with which one is selected |
| Comments | Overview ends, after Details, with "Comments", including on closed tickets. Hide the section when `comments` is absent or `comments.to` is null. Draw the newest 20 posts oldest first with the shared thread rows (picture, author, time, Markdown and links), no separators; with more than 20, "Show earlier" above them opens the thread. The heading also opens the thread; Decisions' Threads list still includes it, and notifications still open the thread. With no posts, draw only the heading and box. Reuse the thread's message box, scrolling with the section, hint "Comment to <role's display name>", sending `POST /api/tickets/{id}/comments`. An accepted send reads the comments at once; a refusal keeps the draft and says "Not sent: <the console's words>". Keep unsent text across tabs and leaving the page. Read live replies on the open thread's five-second schedule and mark visible comments seen with the thread's seen endpoint and opening mark. Show the thread's working line while the role works. Phone keyboard leaves the box above it. Use the shared thread message list and composer, not ticket-specific drawing: model and effort picks (including the first comment), add/remove reactions, the message menu, attachments, formatting, drafts, errors and working state. Existing comments remain visible in the ticket's single thread; no comment offers Reply in thread or opens a thread of its own. Other ticket actions and notification/unread routing are unchanged. Empty and populated comments have phone and Mac kept drawings in light and dark, with matching headless PNGs supplied under descriptions.md section 4b |
| Overview | In this order, each part left out when it has nothing: "What changes" (`after`; without it, the `summary`), "Problem", "Done when" with "<n> of <m>", then one folded row, "For the builder", that opens to every one of `sections[]` in the ticket's order, then "Details". The named headings are After this, Problem and Done when, and one with nothing under it still counts as there: `after` or `problem` is an empty string, not `null`, or `has_done_when` is true. With an After this, the summary is not shown. With any of the three, text before the first `## ` heading is left out; with none, the whole text shows as written, unfolded (D-1493-1). Reading text is 15px or more, sections stand at least 20px apart, and a hairline is drawn only between the rows of a list |
| Details | Label and value, one row each, and a fact with no value is left out: State, Pull request, Changes, Issue, Milestone, Review, Priority, Labels, Filed ("<when>, by <who>"), On the shelf, Waits on, Holds up. The milestone and each label open Tickets filtered to it ("A filtered arrival" under "The Tickets place"). On an open ticket with `body`, Milestone, Priority and Labels always have rows and a Change link opening their picker. |
| Change priority, milestone, labels | Each Change opens a bottom sheet on phone or dialog on Mac, with Cancel and Save. Priority selects the ticket's own Urgent, Normal or Low; Urgent requires a reason. Milestones list the repo's names in rank order and None; labels list those in use as ticks and a field for a new label. Inherited urgent still identifies its source. Save is disabled while the write is out; a refusal retains the choices and input and says "Not sent: <the console's words>". Success closes the picker and rereads the page from the server. Closed tickets and older servers without `body` have no Change links. |
| Priority | On an editable open ticket always show the Priority row, including Normal or Low. Otherwise show it only while `priority_effective` is `urgent` (D-1500-1). First that applies: the ticket's own urgent, "Urgent: <the recorded reason>"; its mark, "Urgent: fixes main"; the ticket in `priority_from`, "Urgent: t-<n> waits for it", where `t-<n>` opens that ticket. With no recorded reason, "Urgent". A long reason wraps. A closed ticket has the row only if the read still gives `urgent` |
| Waits on, Holds up | `blocked_by[]` and `blocks[]`, in Details. Each line is the state's mark, `t-<n>` and the title; a closed one (state `done`) is quiet and comes after the open ones, and a line opens that ticket |
| Done when | A box per line, ticked once the ticket merges, never for a close without merging. A ticked box's accessible description, shown on hover and on focus, says who claimed it and which review confirmed it: the claim step's `source` (else its `host`), and the review's reviewers and round |
| Activity | Phases down one line, newest first: one per entry of a stage (Merged, Review round 2, Fix, Review round 1, Build), with Filed last. A phase's row holds its mark, its name, its time, a chevron and its outcome in a few words ("Activity's layout"). A phase starts open when it is the current one or holds a failure, a finding, a park or a running step; the rest start folded. The steps of an open phase are oldest first. "Expand all" opens every phase and goes once all are open |
| Activity's layout | The same on the Mac and the iPhone. A phase's first line holds the mark, the name and the time; its outcome is on its own line under the name, from the name's left edge to the time column's right edge, cut with "…" after two lines while the phase is folded and whole while it is open. A step's words start at the name's left edge, on the same baseline as the time; a role's mark or a finding's card starts there. Where the words and the time do not fit one line, as at larger text sizes, the time goes on its own line under them, still at the right, so no words are lost |
| Activity's times | Every time of a phase and of a step, of every kind, is at the right, in the small quiet font with figures of one width, on one right edge. The chevron stands right of a phase's time and a step keeps that space empty. A time never wraps: where the widest one would not fit on one line beside a phase's chevron (the largest text sizes on the iPhone), every time on the tab is drawn in a smaller font that does. A phase shows its start and how long it took, "24 Dec 00:16 · 13 min", or its start alone while it has not ended; the length is in minutes, hours or days, and under a minute reads "<1 min", read aloud as "under a minute". A step shows the clock alone, "00:16", with the date, "24 Dec 00:04", only when its day differs from the line above it in the phase, the first step being compared with the phase's start; where a ticket has no phases, the first step shows its date. These stand in place of "Times" on this tab |
| Decisions | Each ruling: its id, its text, and who decided it and when, then who ratified it and what replaced it. A ruling with stored words asked (`asked`) has "Show the question" under it, which opens those words in place and then reads "Hide the question"; one with none has no control. It shows no options and links no thread (D-1493-1). Then "Threads", the linked threads (`threads[]`), each opening its thread. With neither: "No decisions or threads yet." |
| Runs | The cost line, the session runs (see "Sessions"), one quiet line "<n> checks ran without a session" (`checks_without_session`; a model job from before yard kept sessions is not a check, so with some the line reads "<n> checks and <m> other jobs ran without a session", or "<m> jobs ran without a session" with no check; left out when `jobs_without_session` is 0), then "Spend" with "<n> jobs ended." |
| The cost line | From `spend`, over the jobs that ended: `cost_jobs` have a cost and `no_cost_jobs` have none, and Spend's count is the two added, so the two never disagree. Every one has a cost: "$<x> so far", or "$<x> in all" on a closed ticket. Some have none: "At least $<x> so far", or "At least $<x>" when closed, with the quiet line "<n> jobs recorded no cost" under it. None has one: "No cost recorded". With no job ended there is no cost line and no Spend. A job still running is not missing its cost, and a recorded cost of zero is a cost (D-1501-1) |
| A step | Routine steps are quiet and indented under their phase: a claim, a job's start and end, a passed check, a push, passed CI and a review with no finding. Four stand out in the text colour: a failure, with a link to its log; a park; a review finding, as a card holding its severity, its file, its text and how it was resolved (an unresolved `resolution: Open` reads "Open", never "Resolved: Open"); and a role's action, with the role's mark and its reason. In the read, `stands_out` is `null` for a routine step, else `failure`, `park`, `finding` or `action`. A `failure` step carries `run` (the session run whose log it links; the app opens that run's stub); a `finding` step carries `finding`: `{severity, file, text, resolution}`; an `action` step carries `source` (the role) and `reason`. |
| The read | `GET /api/tickets/{id}` gives `phases[]`: `{name, state, from, to, outcome, steps: [...]}` with `state` one of `done`, `now`, `parked`, `merged`, each step an activity entry with `stands_out`; and `closed_at`, stored when the ticket closes |

## Screens

The look of each screen is in `mocks/`: `mocks/mac/mock-mac.html` for the Mac's shell, a channel, a thread and Inbox (no longer a page; Recent below), and `mocks/phone/index.html` for the phone. This doc decides behaviour and the mock decides look; `mocks/README.md` maps each mock to its sections and lists where a mock is out of date.

One page; the hash routes, with `#inbox` (and `#needs`, which opens it), `#w/<slug>`, `#general`, `#dm/<role>`, `#system`, `#settings` and `#home`, and `/topic/<id>` after any of them. A post's address is the thread's address with `/post/<id>` after it.

### Every screen

- The app's name on screen is Yard: the page title, the header, the home-screen name and the passkey prompt (console-cards.md, The name).
- Posts are drawn as Markdown, with raw HTML shown as text and nothing a post names loaded (console-cards.md, Markdown in the page). A post's body and headline are set as text, never as HTML. The page loads no image, frame or script a post names. A URL in a body is a link that opens in a new tab with no referrer; `#<post id>` is the only other thing made a link. A ticket's page links its pull request's files view as "Changes".
- The typeface was served by `yardd` from `yard/console/fonts/`; the files went with the page (t-1129). The page loaded nothing from another origin.
- The console follows the device's light or dark setting.
- Colour: yellow marks what needs the owner and nothing else. An unread count is drawn in the text colour. The role marks are the only other colour. An event line is small and grey.
- Role marks are drawn from `console/marks.json`. The file stays, compiled into `yardd` and the app; its `/marks.json` route went with the page (t-1129).
- `GET /api/tickets`, `/api/roles` and `/api/activity` stay served; the role sheet is reached from the head of a Direct conversation.
- The page draws no line that describes its own working: nothing such as "Older threads load as you scroll up" or "<n> done tickets continue below".
- Text size: a role's post and the owner's post use the same text size. Under 900px both are 17px: it is the phone's reading size, and the two sides of a conversation read as one text. Code inside a post keeps the size it has.

### Times

A time follows the device's 12-hour or 24-hour setting, in figures of one width. A post or row from an earlier day shows the day with the time. Days are calendar days in the device's time zone, never a count of hours.

| When | Shown |
|---|---|
| Today | "04:10" |
| One to six calendar days before today | The weekday and the time, "Fri 04:10" |
| Seven or more calendar days before today, in this calendar year | The date and the time, "28 Nov 04:10" |
| A day in an earlier calendar year | The date with the year and no time, "28 Nov 2025" |

The month is its three-letter English name and the day has no leading zero. A post from this weekday last week is seven days old and so reads as a date, never as a bare weekday.

### One set of status marks

A status is drawn the same way wherever it appears: the health dot, System, a report, a machine's row.

| Status | Mark | Its word for yard | Its word for a judgement |
|---|---|---|---|
| Good | A disc holding a check | Running | On track |
| Watch | A triangle holding "!" | none: a watch is named by its own sentence | At risk |
| Bad | A disc holding "!" | Down, or stalled | Off track |
| Paused | A grey disc holding two bars | Paused | none |
| Last known | A hollow grey ring holding a check | none: it marks a reading taken before `yardd` stopped answering | none |

One set of colour tokens serves all of them, in light and in dark, and each mark's inner sign has a contrast of at least 4.5:1 against its fill. A status is never colour alone: a dot with no room for a sign has its word beside it or as its accessible name. A ticket's state marks (Tickets) are a separate set.

### The Mac's shell, from 900px

There is no home page. The console and the app open to the place the owner last had open, General on the first run. `#home` stays a known tab and opens that place too; a hash naming no known tab shows Recent. The left column is always in view and holds what a home page would.

| Item | Rule |
|---|---|
| The left column | Sits flat on the window's base, with no card. In order: "Yard" and the health dot; a search capsule reading "Search" with "⌘K"; Recent with the Needs you count and no bold; "Channels" and a row per channel; "Direct" and a row per role; "Yard" and its rows, Tickets with the open count drawn as plain quiet figures, System; and at the foot the System at a glance glyph beside the Settings gear. Tickets and System are yard's own places, as an app's screens: another app on the same primitives brings its own |
| The health dot | Beside "Yard": good while yard runs, the paused mark while paused, bad while `yardd` is not answering or the dispatcher is stalled (D-2603-2). Paused, stalled and down also show the word, "stalled" for the dispatcher. Not answering wins, then paused, then stalled. It opens System. The System row shows the same dot and word while yard is paused, stalled or down, and nothing while it runs |
| A channel's row | Bold while it holds an unread thread (Unread). Its count is the threads in it that are unread; its accessible name ends with the count, as "<name>, 2 unread" |
| A role's row under Direct | Follows the channel rule: its count is `direct[].unread`, the role's unread threads, drawn while it is above zero, and it is bold while `direct[].unread` is above zero. `direct[].needs_you` is not drawn on the row; those threads are in Needs you and its count. Its accessible name ends with the count after the state, as "<name>, idle, 2 unread". Its mark or picture carries the dot of `direct[].state` (app.md, "A role's state under Direct") |
| A new channel | "+" beside the "Channels" heading, named "New channel", drawn while the heading or a channel row is hovered or the button has focus, and always in the focus order. A touch device (the iPhone and the iPad, at every width) has no hover, so it always draws the "+"; the Mac, at every width, draws it on hover or focus only. It opens a sheet for the name and the scope, which sends `POST /api/works`. Direct has no "+" |
| A card | Each content pane is a card on the base: a hairline border, corners of 14px, and a header row 52px tall holding the pane's title at 17px, one quiet line after it, and its controls at the right. A line is drawn under the header only while the content is scrolled. Nothing floats over content |
| Two cards | A channel beside its thread, and Tickets beside one ticket. The second card is 560px wide at first and at least 460px |
| Widths | A chat column and System are at most 860px wide, a report 760px, the Tickets list 1000px, and a ticket 760px |

### The thread beside its channel, from 900px

| Item | Rule |
|---|---|
| No thread open | The channel fills the window beside the left column. Its entries are in one column, at most 820px wide, centred. The box to start a thread is at its foot, as wide as that column |
| A thread opened | A press on an entry or a row opens that thread in the thread card and marks the entry (`aria-current="true"`). The channel narrows to 400px and the thread card takes the rest of the window. The thread card lays out its thread in one column, at most 1,000px wide and centred in the card |
| Resizing | Every boundary between two columns can be dragged: the left column (180px to 340px), the channel (at least 320px, and never so wide that the thread card is under 460px), the boundary between the Tickets list and the ticket beside it (the list at least 320px, the ticket at least 460px, its width kept apart from the thread's), and the rail (240px to 520px, its handle on its left edge). The handle is the boundary itself, 8px wide, with the resize pointer; it shows a 2px line in the accent colour while hovered or dragged. Each width is kept on the device, in local storage, and used again the next time |
| The keyboard | A handle takes focus. The left and right arrow keys move it by 16px, and Home and End take it to its least and greatest width. It is a `separator` with `aria-valuenow`, `aria-valuemin` and `aria-valuemax` in pixels |
| Expand | Hides the channel's card and centres the thread at the channel's reading width; the button then reads "Collapse thread" and puts the channel back at its kept width. Both have accessible names. The address keeps this state (`?solo=1`), so a reload or a link restores it, and it lasts until the thread is closed |
| Closing | The bar's Close, after Expand, closes the thread, and the channel takes the window again. Escape closes the thread only when no menu or drop-down is open; otherwise it closes that first |
| Moving about | The thread card keeps its thread while the owner picks another place on the left. It changes only when another thread is opened or it is closed |
| The address | The place and the open thread are both in the address, so a reload or a link restores both |
| System | Fills the window beside the left column. An open thread is not drawn while System shows; its thread is kept, in the address too (`#system/topic/10`, with `?solo=1` when it was by itself, so a reload of System keeps it), and the thread is back, in that state, when the owner picks another place |
| A narrow window | When the left column, 320px of channel and 460px of thread do not fit, the thread card covers the channel and the left column stays. The thread's bar keeps Expand there: pressing it changes only the button, to "Collapse thread", and the thread stays by itself when the window widens. A role's sheet stays beside its conversation instead ([A role's sheet](#a-roles-sheet)). Below 900px the thread covers the screen |

The widths, the rail's hidden state and the thread-by-itself state are the device's, not the server's: no write carries them.

### The phone, under 900px

| Item | Rule |
|---|---|
| Floating controls | The bottom bar, the box and the controls at the top of a channel and a thread float over the content. Each is a panel with fully rounded ends, set 12px in from the screen's sides, with a soft shadow. Its corner radius is half its height, and its shadow is 0 4px 16px at 15% black. Its fill is the page's colour at 70% to 80% opacity, with the content behind it blurred by 16px to 24px. The content scrolls under the panels, and its first and last lines can be scrolled clear of them. When the device asks for reduced transparency, the fill is solid. Posts, rows and cards stay solid. A control that shows only an icon has an accessible name: "Back", "Search", "More". Focus moves through the top controls, then the content, then the box, then the bottom bar. With reduced motion asked for, controls appear and go without a fade |
| The bar | Home, Recent with the Needs you count, Tickets and Search: what is used from every screen. Each is an icon over its label and at least 44px tall. The current tab has a tinted pill behind it. Home carries the health dot while yard is paused, stalled or down. The bar shows on every screen under 900px: home, a channel, a role's page, a thread, search, System and Settings. From 900px it is never drawn over a full-size image or a text file open on its own screen (app.md, Files on a post in the app), which takes the height the bar would keep clear. Its bottom edge sits max(10px, the bottom safe-area inset − 10px) above the screen's foot, so it is close to the home indicator but clear of the screen's rounded corners. On a screen with no inset, such as one held sideways or a narrow browser window, that is 10px |
| The top inset | The top controls sit the top safe-area inset below the screen's top edge, applied once |
| Home | "Yard", large and left-aligned, with the health dot and its word after it. There is no bar above it and no search row. Once "Yard" has scrolled under the top, a floating pill on the left shows Yard's mark and "Yard"; it does nothing when tapped. Then Channels, Direct, and a "Yard" list of Tickets with the open count, System with the dot and its word |
| Home's rows | Each row is one line. "Direct" has a row per role holding its mark or picture, with the dot of its state, and its name. A row holds no description and no activity line |
| Home's channels | "+" beside the heading, always drawn, opens the new-channel sheet. Channels that need the owner or hold an unread post come first, then the rest by latest activity. Six are shown, then "More channels", which opens the rest and reads "Fewer channels" |
| A new thread | On home, a round 52px button, "+", named "New thread", floating above the bar at the right. In a channel and on a role's page the box starts one. No other screen offers it |
| Settings | A gear at the top right of home, named "Settings", with the "System at a glance" glyph to its left |
| A channel's top | A round Back button, a pill holding "# <name>" over one line of "<n> threads, <m> need you" (with m at 0, "<n> threads"; with one, "1 needs you"), the Shelf glyph (at every width, before ⋯), and a round ⋯ where More holds Hide, and in the app Settings above it (app.md, "A channel's Settings") (a channel with nothing for More shows no ⋯). The name and the counts line wrap to two lines at most, then end with "…", at every text size and width; a name with no spaces breaks inside the word, the full name stays whole for VoiceOver, and on the Mac the cut name shows whole in a tooltip (D-1506-1). From 900px the channel's header card writes it "#<name>", with no space. A role's page is the same, with the role's name and no "#", and its pill is one button, named "About <Role>" and its counts, that opens the role's sheet ([A role's sheet](#a-roles-sheet)). Back goes to home |
| A thread's top | A round Back button, "Thread" with its place in a pill, and a round ⋯. Back goes to the channel, the role's page or Inbox the thread was opened from, or else to the thread's own channel |
| Back | The Back button goes to the place this table names, by setting the hash as any other move does. It does not step back through the browser's history. The browser's own back, and the system's back swipe, still step through the hash. The page adds no swipe of its own beyond the post swipe in "A post's actions" |
| The box | In a channel and a thread the box is a one-line pill, 44px tall, floating above the bottom bar. On focus it opens to two lines and grows with its text to eight, and Send shows while it is open or holds text |

From 900px nothing floats over content but a channel's unread pill (A channel and a role's page, New replies): a window has room for a header row, and floating panels cover text the reader is scrolling to. The pill is small, sits over the top of the list rather than the text being read, and goes once the reader scrolls up to what it points at.

### A channel and a role's page

Every channel is one kind. A role's page is a channel of the same shape, holding the threads between the owner and that role that have no piece of work.

| Item | Rule |
|---|---|
| Order | A timeline: one entry per thread, by when the thread started, oldest at the top, with a line for each day. It opens at the newest, and scrolling up loads older entries 30 at a time. Recent and search results are lists |
| What a channel lists | Every thread placed in it, the owner subscribed or not. A thread the owner is not subscribed to is drawn as any other entry; the owner's mark is absent from its reply line. It never makes the channel bold or adds to a count unless the owner marked it unread, and is never in Needs you |
| An entry | The mark and name of who started the thread, the time, and the root post drawn as Markdown, as a post is (console-cards.md, Markdown in the page). On the browser pressing the entry opens the thread. Its root's files are drawn under the text as on the post (An image). App only: the reply bubble opens the thread; the entry's other space does nothing, while its controls remain pressable. In a channel's list, General included, the images are a row of small thumbnails (app.md, Files on a post in the app). On a stand-up's thread, in the app, the mark, name and time are those of the post its text is from, where the read names one (Stand-ups): the mark opens that role's picture, and Forward and Share name it. Its place and day in the list, and whether it can be edited, still follow the root. App only: a root the owner wrote carries its tick as in the open thread (The tick), after the "…" of a cut text and at the end of the whole text once shown (t-1906) |
| Its length | The root is cut at eight lines, at every width, with "Show more" where it is cut and "Show less" at the foot once opened ("Text cut short"). An entry that fits shows neither. An entry that needs the owner is never cut |
| No title | An entry shows no title: the first post says what the thread is about |
| The reply line | Under the entry, at every width: the marks of the first three subscribers in order of name, the owner's included, then "+<n>" for the rest; the reply count; "Last reply <time>"; and a dot when the thread holds an unread post, which has the accessible name "Unread". On the browser a thread with no reply has no such line. App only: the line is a content-width, left-aligned button with a hairline border, pill corners, link-coloured reply count, faint time, heavier unread type and a dot. It wraps within the entry at large text sizes, has a hover fill and pointing-hand cursor on Mac, and on iPhone is content-height inside a press area at least 44 points high, counting the entry's foot padding. Its accessible name gives the count, time and unread status; it opens and marks the thread read. With no replies it is absent unless the entry needs the owner or is marked unread, in which case it says "Open thread" and shows the unread dot when marked. Otherwise Reply opens a no-reply thread. On a role's Direct page a message's thread has no subscribers of its own (`threads[]` gives only `repliers`), so the bubble draws the owner's mark and the thread's `repliers`, in the same order (D-1595-1) |
| Needs you | An entry that needs the owner carries a yellow "needs you" tag beside the name |
| New replies | While the channel holds an unread entry, a pill floats at the top of the channel, centred under its header: "↑ <n> unread threads" (one: "thread") and "Mark all read". <n> counts every unread entry in the channel, so it does not change as the reader scrolls; it falls only when a thread is read, and rises when a post arrives. A thread is read when it is opened, or, for a thread with no reply, once its entry's foot (its last line, or "Show more" when the root is cut) has been on screen for a second, so scrolling past an entry taller than the view reads it too. A thread with replies is read only by opening it, since its entry does not show them. A marked thread (Unread) is not read on screen, so one with no reply stays marked after its channel is scrolled past. A marked thread the owner does not follow lights its channel and is cleared by that channel's Mark all read. On the fold, a mark alone is the unread sign with no number, and a mark with two new replies shows the two. Pressing the count scrolls to the oldest unread entry above the view, or below it when none is above. The pill goes once the channel holds no unread entry. Mark all read sends `POST /api/seen` for the channel, which clears every entry's dot and the channel's bold, and the pill goes. Under 900px the pill floats under the channel's top. The mock is `mocks/mac/mock-mac.html?pill=1` |
| An unsubscribed thread | Stays where it started, drawn as any other entry, with a small glyph after the name |
| Writing | The box at the foot starts a new thread in that channel; on a role's page it posts as the Direct composer does |
| Row actions | Rows in lists have no swipe; a long press on one opens that thread's ⋯ menu. A row's long-press or right-click menu holds actions only, never the subscribers (The thread's bar): it opens without waiting for the thread's read. The read it then makes for Subscribe or Unsubscribe and Mark read goes on behind the open menu (app.md, Thread and post controls) (D-1593-1) |

### Recent

Recent is the one list of threads across places, and there is no Inbox page. It sits in the left column and the phone's bar with a clock icon (filled while current), and no bold. Its count is the Needs you count (`nav.needs_you`), spoken "Recent, 2 need you"; unread threads add no number. A place kept as Inbox opens Recent on All, and `#needs` opens Recent on Needs you. From 900 points its card reads "Recent".

| Item | Rule |
|---|---|
| Head | The title "Recent" and one row of filter pills, All, Unread and Needs you: under the title below 900 points, beside it from 900, wrapping below when they do not fit or at larger text. Each is at least 44 points tall to press on the iPhone and says whether it is selected. Unread and Needs you show their count; at zero, or before a read has landed, no number. "Mark all read" is at the right on All and Unread while a thread it can mark is unread; Needs you has Select there whenever there is something to dismiss |
| Choosing it | Opens All. Back from a thread returns to the filter and scroll position left. A press on the notification of a record to confirm opens Needs you, scrolled to its card, with no thread open |
| All | `GET /api/recent`: the owner's threads, read and unread, in latest-activity order; reading a thread does not remove it. A thread that needs the owner carries the "needs you" tag. Parks and confirm cards are not here. Thirty rows are followed by Show older while another page exists. It reads on entry, every ten seconds on screen and on pull to refresh, and new activity moves to the top without jumping rows being read. Empty: "No threads yet." A 404 says "Update yard to see Recent.", and the other two filters still work |
| Unread | Every unread thread, the newest post first, once each: `unread[]` of `GET /api/inbox` and those of its `needs[]` that are unread or marked (The board, Unread). An opened thread leaves at the next read. Empty: "All read." |
| Needs you | Every item that needs the owner (The board, "Needs you"), longest wait first. A `pending` recorded answer is its confirm card ("Confirm what you said"), on top, not a thread's entry. A thread is a Recent row with its tag; a park keeps its own row. While `GET /api/inbox` gives no row for a thread (pending or failed), the app draws it from Recent's read when that holds the thread at least as new, with its writer and unread state. Otherwise it draws it from `GET /api/needs-you`, using its `last_from` and `unread` for the writer and unread dot. With an older server that sends neither, the row shows no writer's name or picture and no unread dot, and its preview is not muted as a read row's is. It stays until it no longer needs the owner. An alert's entry carries Dismiss, and Select, swipe and the Mac's hover × dismiss in one `POST /api/needs-you/dismiss`, followed by "Dismissed". Empty: "Nothing needs you" |
| Reads | Unread and Needs you come from Home's combined read; a pull refreshes it and `/api/recent`. A first failure shows the list's error and Retry; a later one keeps the rows |

A row is the unread dot (named "Unread", left of the picture, taking no room from the text) and heavier type only when unread, then picture, name, place, tag and time (app.md, Recent rows). Pressing it opens its home and reads it: each Direct message opens its own thread. Its row menu is a thread's. Once a thread's seen write succeeds, its row turns read at once, including while the list is scrolled or the thread has been left, and it leaves Unread; a newer post or an unread mark keeps it unread. A refresh of a scrolled list updates the unread flags of rows already drawn in place, while order, new rows and previews wait until the list returns to the top. A return draws the last list at once and refreshes it.

### The thread's bar

| Item | Rule |
|---|---|
| From 900px | One row, pinned, level with the channel's header: "Thread" and the place, the subscribers, the rail's control, ⋯, Expand and Close. In the app, a thread inside a Direct conversation also has Move, before ⋯ (app.md, Direct). The place is "#<slug>" with no space, or the role's name, and is a link to it. No rule under the bar and no outline on its controls. A soft shadow under it appears once the thread is scrolled from its top |
| The place | A thread with work shows its piece of work. A role's standing topic, a thread inside one (`direct_in` set), and an unchannelled split (`direct_split` set), show that conversation's role (`direct_role`) and link to it, whoever its replies were addressed to or subscribed, and never General; inside or split out of a conversation its first post is still the thread's root, with no Reply. Inside a conversation with no `direct_role` the app has no role to name, so it shows General rather than guess one from the subscribers. Any other thread with no work that is a Direct thread (the owner and one role) shows the role's name and links to that role's Direct conversation. Any other thread with no work, one between two roles included, shows General and links to General |
| The subscribers | Up to three subscribers' pictures, overlapped, the owner's first, and the subscriber count. Hovering or focusing them names every subscriber, and pressing them opens that list. A role's row is a button opening its sheet; You and a subscriber with no Direct row in nav are plain text |
| Below 900px | Back, "Thread" with its place, and ⋯. The subscribers are the first lines of the ⋯ sheet; a role's row opens its sheet, while You and a subscriber with no Direct row in nav are plain text |
| ⋯ | The one control for the thread's actions, at every width, with the accessible name "Thread actions": Mark unread, or Mark read for a marked thread the open screen did not clear (app.md, Thread and post controls), Rename, Move and one of Unsubscribe or Subscribe: Unsubscribe while the owner is among the thread's subscribers, Subscribe while not. Either sends `POST /api/topics/{id}/unsubscribe` or `POST /api/topics/{id}/subscribe` and takes effect at once; the label changes only after the console takes the write, and a refused write leaves it and shows the refusal. A thread inside a Direct conversation (`direct_in` set) shows neither. Where the app has a choice of machine for the thread's roles, Machine too (app.md, Role machines). |
| No title | The bar shows no title. The title is in search results, notifications and Forward's picker, and Rename stays in ⋯ because those three show it |
| The thread's first block | Holds only "About <ticket>: <title>", a link to the ticket, and the "Continues" and "Continued in" lines, when the thread has them (app.md, The ticket a thread is about) |

### The thread

| Item | Rule |
|---|---|
| The column | An open thread is laid out in one column, at most 1,000 CSS px wide and centred in the card. A narrower card fills it, with 28 px padding at each side. The column holds the bar's contents, the first block, every post, the day lines, the event lines, the activity line and the box with its Send. These all share the column's left and right edges. A post's text, a card, a question, a table and a code block may use the column's full width. A quote line keeps its 52-character cut. Event lines are left-aligned with the posts' text. The left column, the thread list, System, Settings, the ticket screen and forms keep their own widths. Below 900px this does not apply |
| A post | Each post shows its writer's picture or mark, name and time, then the text at full width, the same for every writer, whatever came before it in the thread. The owner's name reads "You" |
| A role's post | Drawn in full in every thread, with "Show more" past 2,000 bytes, cut at a line end. A cut that falls inside a link moves to the end of that link, including Markdown, angle-bracket and bare web links; code is not a link. If that reaches the post's end, no fold is shown. The headline is what a notification and search show. A card from `yardd` keeps its own "Show the detail": that fold holds a command and log names, not the message |
| An event | One quiet line |
| The tick | On the owner's posts (under "Pick-ups"), and in the app on a channel's entry and a Direct message too: a bare check after the last word of the text, on the text's baseline and no taller than its x-height, never in the header or at the column's edge. A post that ends in a code block, an image or another block that is not text carries it at the start of a line of its own after the block. An entry whose cut text ends in such a block carries it right under the cut text, above "Show more" and any files. A long press on iPhone and hover on the Mac show its label, "Sent" or "Picked up by <role>, <time>". The web page keeps the tick beside the time, because the page takes no new work |
| Days | A line for each day between posts |
| Activity | The activity line (under "Pick-ups") sits after the last post |
| Where the thread stands | A thread opens at its newest post; the one exception is a stand-up (Stand-ups). While the newest post is in view, a new one is scrolled to. When the owner has scrolled up, nothing moves, and a "New messages" button at the foot goes to the newest. A thread or channel whose posts do not fill the screen draws them at the foot, against the box, on the page and in the app |
| Posts that arrive while typing | A new post is added to the thread without redrawing the box: the draft, the cursor, the selection and a half-typed character of an input method are untouched |
| Unread | Unread is `yardd`'s: a row shows it when `unread` is true. The page sends `POST /api/topics/{id}/seen` with the newest post it shows when a thread opens and when a post arrives in the open thread, and the open thread's row shows no mark meanwhile. Nothing about it is kept in the browser |
| The root | A thread's root carries no Reply, in the hover bar, the menu or the sheet, since replying to the thread is the box itself. Quote on text selected in the root stays. In a Direct conversation every message is a thread's root, with its Reply on the entry as in a channel |

### The thread's rail

A long thread gets a rail on the right of the thread card that gathers what the thread decided, filed and waits on.

| Section | What it holds, in this order | Source |
|---|---|---|
| Waiting on you | Each question in the thread put to the owner (its `to` is `owner`) that is not answered, while the thread is open and owes the owner (a question settled without an answer, closed with a note, dismissed or withdrawn, is not listed), and each ticket in the two ticket sections below that is parked on the owner (parks.md). A row per item | The thread's posts; `refs[]` |
| Decisions | Each answered question in the thread: its question, and under it the option chosen, in bold. Pressing a row scrolls the thread to the card | The thread's posts |
| On the shelf | Each item that came from this thread, on the channel's shelf or the role's Direct shelf: its files, the tickets filed from it, and links put from it. A pinned item says "Pinned". Pressing a row opens the item | `shelf[]` |
| Tickets this thread made | Each ticket filed from the thread, open first, then done. Three or more done tickets fold into one row, "<n> done", that opens in place | `refs[]` with `made_here` |
| Also mentioned | Each other ticket a post in the thread names | `refs[]` without `made_here` |
| Continues, Continued in | The threads this one continues or is continued in | `continues`, `continued_in` |

A section with nothing in it is not drawn. A thread whose rail would hold nothing has no rail and no rail control.

| Item | Rule |
|---|---|
| A row | A glyph 7px wide, the title, and the reference at the right in 11px grey. The title wraps and is never cut. Glyphs: an open ticket a hollow circle, a done one a green tick, a waiting item an amber dot, a thread a chevron. Pressing a ticket row opens the ticket's page; pressing a thread row opens the thread |
| Where it shows | Beside the thread when the thread card is at least 850px plus the rail's width; the posts' column then keeps clear of it. Otherwise the rail is behind its control |
| The control | One glyph in the thread's bar, after the subscribers and before ⋯: a panel, with an amber count of the items in "Waiting on you" when there are any. Its accessible name is "Thread details" and states the count. When the rail is beside the thread, pressing the control hides the rail or shows it again, and the control shows as pressed while the rail shows; the choice is kept on the device. When the rail is behind it, pressing it drops the rail down as a panel under the bar, 360px wide and at most 72% of the window's height, scrolling inside; Escape, pressing outside it or pressing the control again closes it |
| Below 900px | The control is the first line of the ⋯ sheet, "Thread details", with the count, and opens the rail as a full sheet |
| One rail | A thread has one rail. A thread of questions shows them in its "Waiting on you" and "Decisions" sections; there is no separate list of decisions |

### The channel's shelf

Every channel, General included, has one shelf: the files, tickets and links worth finding again without scrolling. A thread has no shelf of its own; its rail lists its part of the channel's or Direct shelf. A role's Direct conversation has a shelf too, its Direct shelf, which reads and writes as a channel's does and is never General's (D-1508-1, t-1564). A role's Direct shelf covers every thread its Direct view shows, none of which has a channel.

| Item | Rule |
|---|---|
| What is on it | Each file put on a post in the channel's threads, or in the Direct shelf's, added when the post is written. Each ticket filed from one of those threads, added when it is filed. Each ticket or link someone put there with "Put on shelf". Nothing else: no goal and no plan are drawn apart from these |
| Moving a thread | A row changes shelf only when someone moves its thread ("place"), never because of who is subscribed. Every row from the thread, from whichever shelf, goes to the new channel's shelf; a move to General or back to no channel takes them to the shelf of the place the thread then gets. A thread split out of a standing conversation takes its rows the same way. A file or ticket added later goes to the shelf of the place the thread has then. A General thread that a role's Direct view starts to show leaves earlier rows on General (D-1508-1) |
| One item, two rows | Where that shelf already has the item, its own row stays; with none, the oldest of the rows arriving does. The row that stays keeps its place, date and who added it. With no pin it gains the other row's, with who pinned it and when (the earliest of several); its own pin is never changed. The other rows go (D-1565-1) |
| Sections | Pinned, then Tickets, then "From threads, newest first". Tickets lists each ticket on the shelf that is not pinned, open first, as a live card: its title, id, state and lane or time. The last section holds the files and links that are not pinned. An empty section is not drawn |
| A row | The kind's glyph, the title, the kind in grey, and under it who added it and when; a pinned row adds "Pinned by <name>". In the app an image opens full size, returning to the same shelf or thread and scroll position; a Markdown, plain text, CSV or JSON file of at most 1 MB opens on a screen of its own, returning the same way; another file opens the browser viewer. A removed or missing file says so and does not open. Yard links open in the app as in a post; ordinary web links open in the browser. With an older server that omits `file`, files open in the browser as before. A ticket row opens the ticket's side card |
| Pin | Any item can be pinned or unpinned from its ⋯, by anyone. Pinned items sit in Pinned, oldest pin first |
| Put on shelf | A ticket's page and a post's links offer "Put on shelf", which asks for a channel or a Direct conversation, the current one first; a post with several links first asks which one ("Which link?"), and links in code are not offered. Both questions are asked in the destination picker. The current one first means the first row, which Return picks: from a Direct conversation the "Direct" group comes first with that role first in it, then "Channels"; from a channel, "Channels" first with that channel first, then "Direct"; with no current place, or on a retired role's page, "Channels" then "Direct" with no row moved. Everything else keeps its usual order inside its group, and a search filters the rows and keeps the order (D-1566-1). A retired role is not offered. A ticket can be on many shelves; its page lists them under "On the shelf" |
| Remove | "Remove from shelf" in an item's ⋯. Removing a file leaves it on its post |
| Where it shows | The channel's bar has a Shelf control, a shelf glyph, after the subscribers. From 900px it opens the shelf in the right panel when no thread is open, and shows as pressed; opening a thread replaces it, and closing the thread brings it back. At every width the glyph sits at the top of the channel, before ⋯, and it is never in the ⋯ menu. Below 900px it pushes the shelf as a screen of its own, and Back returns to the channel. The top of a role's page has the same glyph, for its Direct shelf, on iPhone and Mac, a retired role's page included; it has no ⋯. On a ticket page, the "Direct · <role>" row under "On the shelf" opens that role's page, and a retired role's row has no press |

#### Contract

| Where | Rule |
|---|---|
| Store | `shelf_items`: `id`, `work` (a slug, or null), `direct` (the role whose Direct shelf holds the row, or null), `kind` (`file`, `ticket` or `link`), `ref` (the file id, ticket id or URL), `title`, `by`, `at`, `topic` (the thread it came from, or null), `pinned_by`, `pinned_at`. A row has a `work`, a `direct` or neither, which is General. One row per shelf and `ref` |
| Reads | `GET /api/works/{slug}/shelf` and `GET /api/general/shelf`: `{"pinned": [...], "tickets": [...], "items": [...]}`, each item `{id, kind, ref, title, by, at, topic, pinned_by, pinned_at}`, a file item adding `file: {name, kind, size, width, height, removed, missing}` as in `posts[].files[]`, and a ticket item adding `{state, lane}`: `state` as `GET /api/tickets` gives it, `lane` the host of its newest run while it is running, else null. `pinned` is oldest pin first, `tickets` open first then newest first, `items` newest first. An unknown slug is 404 (t-1045) |
| Reads | `GET /api/direct/{role}/shelf` replies in the same shape. It is 200 for a configured role, and for any other name that has a standing conversation or a shelf row, as a retired role's; else 404 (D-1508-1, t-1564) |
| Reads | `GET /api/topics/{id}` gains `shelf[]`, the items whose `topic` is that thread; a standing conversation's lists its threads' items too. `GET /api/tickets/{id}` gains `shelves[]`, `{work, direct, title}`: the slug and name of a channel's shelf; or `direct`, the role, and "Direct · <role>"; or two nulls and "General". Pressing a Direct shelf's row under "On the shelf" opens that role's Direct page; a retired role's row is drawn without a press, and there is no new page for it (D-1508-1) |
| Writes | `POST /api/works/{slug}/shelf` (or `/api/general/shelf`) with `{"ticket": "t-<n>"}` or `{"url": "...", "title": "..."}`, replying `{ok, text, item}` with the new item as a read draws it; a ticket item takes the ticket's title, and the row's `topic` is null. A body with neither `ticket` nor `url`, with both, or with a `title` beside a `ticket` is 400 `body`. A `url` with no `title`, or an empty one, is 400 `title`: the title does not default to the URL. 400 `ref` for an unknown ticket or a URL that is not http or https, 409 `duplicate` for one already on that shelf, 404 for an unknown slug (D-1046-1, t-1046) |
| Writes | `POST /api/shelf/{id}/pin` with `{"pinned": true}` or `false`, replying `{ok, text, item}`. Both are idempotent: pinning a pinned item is 200 and keeps its first `pinned_by` and `pinned_at`; unpinning one that is not pinned is 200 and changes nothing. `DELETE /api/shelf/{id}`, with no body or `{}`, replies `{ok, text, id}`. Either is 404 `missing` for an id no shelf holds. All the shelf writes are session writes (D-1046-1, t-1046) |
| Writes | `POST /api/direct/{role}/shelf` takes the same body, replies and refuses as a channel's put does, for a configured role. For any other name, a retired role's included, it is 404 `role`: a retired role's shelf is read only, and no picker offers it. Pin, unpin and remove go by id and still work on its rows (D-1508-1, t-1564) |
| `yardd` | Writes the `file` row when a post with files is written and the `ticket` row when a ticket is filed with a `topic`, each with the thread's `topic`, on the shelf of the thread's place: its channel's; a role's Direct shelf when that role's Direct view shows it; else General. In a standing conversation `topic` is the message's top-level post. A ticket is filed with a `topic` when the activation that files it has a `topic` or `post` subject; its row's `by` is the filer. A post in no thread adds no row (t-1045, D-1508-1) |
| `yardd` | Placing a thread moves its rows in the same transaction, by the two rules above (D-1508-1, D-1565-1) |
| Migration | `202612232000_shelf_direct_fill`, once: a General row with a `topic` whose thread a role's Direct view then shows moves to that role's shelf, keeping its id, `by`, `at` and pin, by the merge rule above. Then each file on a post in Direct, and each ticket the store records as filed from there, is added with the post's sender and time, or the filer and filing time, unless the shelf has it. Retired roles are covered. A row put by hand records no thread and stays (D-1508-1) |
| `yard shelf` | `ls <work>`, `put <work> --ticket <id>` or `--url <url> --title <t>`, `pin <id>`, `unpin <id>`, `rm <id>`. `ls --general` and `put --general ...` take General's shelf in place of `<work>`; giving both `<work>` and `--general`, or neither, is a usage error, as is a put with neither `--ticket` nor `--url` or with both. There is no reserved slug word. `ls --direct <role>` and `put --direct <role> ...` take a role's Direct shelf in place of `<work>` or `--general`: `ls` follows the API's read and `put` its write. `--direct` before `shelf` is the global flag that opens the database. Pin and unpin are idempotent as in the API. A write's `--by` names a role or the owner, who alone may change a shelf; `ls` is open to all (D-1046-1, t-1046) |

### The question card

A role writes a question's options as prose. The card draws what the role wrote; it adds no labels of its own. It sits under the asking post's text, edged in yellow while it is unanswered.

| Item | Rule |
|---|---|
| Order | "<Role> asks you" in small muted text; the question, the card's largest text (20pt, weight 600); the context as plain paragraphs, with a list only where the role wrote one, its numbers or dots at the card's text edge in the text's colour; one block for each option; the foot, with "Add a note" on the left at the card's text edge and "Send answer" on the right, at least 44pt high on iPhone. Full-width hairlines part the context, each option and the foot. Each option is named once: there is no separate list of answer buttons, and nothing is pinned above the box (P-12543) |
| An option | One block: a round choice mark, the name (16pt, weight 600), and under it its recommendation and `body` paragraphs, all on one inset of 28pt. The mark and the name are the press that picks it, at least 44pt high on iPhone, and one control for a screen reader and the keyboard, named by the option's name alone, with ", chosen" after it when picked; the explanation takes no press, so it can be selected. A picked or chosen option has a filled mark and a light background across the card's width, inside its unbroken border and rounded corners, including when the option is last. A key of one character is drawn beside the name and is not part of the control's name. A longer key, a word, is never drawn (t-1702). The answer still sends and stores the key. A long name wraps, and the tag moves below it when it does not fit. On a question with a form card the options draw no choice mark, open or answered, because only the card's buttons answer it (console-cards.md, Options with a card). A reply in words that starts with an option's key chooses none: the card marks no option and names nobody as choosing one, and the reply is drawn as its own post. The name and the explanation start at the card's text edge, with no press, no picked background and no control; a one-character key there follows the name rather than leading it (D-1742-1) |
| The recommendation | The recommended option has a small tinted "Recommended" tag beside its name, named "<Role> recommends this" for a screen reader. `recommendation` shows under the name, before the option's `body`. When it starts with that option's key followed by a full stop, colon or closing parenthesis ("A. ...", "A: ...", "A) ..."), it is drawn without that prefix; a word beginning with the key is kept. With no recommended option, `recommendation` shows after the options. No separate recommendation block otherwise |
| An old question | A question whose options have `for` and `against` and no `body` draws each as plain paragraphs, the `for` lines then the `against` lines, under the option with no label. |
| Answering | An answer needs no confirm sheet: picking an option, by its mark or name, and pressing the card's own Send answer are the two steps. Send answer shows only once an option is picked. "Add a note" opens the card's own note field under the options, focused, and goes; that field's text goes with the answer as its note, and the reply box's draft does not (t-1166). An empty field sends no note. The reply box's Send never sends an answer: with an option picked it still sends a plain reply. Pressing the picked option again clears the pick, and the card's Send answer goes. A question to the owner with `keep_list` set fetches the one-use challenge on that press |
| Closing with only a note | A card to the owner with a note and no option selected shows "Close with note" where Send answer stands; a form card offers "Close with a note" after its buttons. It sends `POST /api/questions/{id}/close` with the note and any files attached in the reply box, with no confirm sheet. The closed card shows the thread's `resolution` with no controls. The app's full rule is app.md, How the app draws cards (t-1576) |
| Answered | The card folds to one row: a tick, the question, the chosen option in a green chip ("A. Bolts", or the label alone for a word key), and "Show", which unfolds the whole card. Unfolded, as for a withdrawn card and a question between roles, it has the same layout with no control to press: the chosen option is marked, with who chose it ("Your answer" or "<Role>'s answer") beside its name. No yellow edge. An answer that chose an option is not drawn as its own post; a note given with the answer shows under the folded row |
| Width | The card is as wide as the thread's column, and its hairlines and the picked option's background span it. Prose in it keeps 68 characters at most |

Sheets are for move, pause, resume when it warns, unpark and park-move.

### Other cards

| Card | Rule |
|---|---|
| Confirm what you said | The card for a `pending` record of identities.md section 4a, from `recorded_answers[]`, with five facts and no separate title: what was asked (`asked`), which leads the card; the owner's words as recorded (`text`); what it covers (`covers`); how long it lasts (`life`, with `until` or `ends_when`); and the role that recorded it (`role`). When the record has `keep_list`, the covers line ends with it: "<covers>. Keep list: <item>."; with none, nothing is drawn for it. "Confirm" and "Not what I said", which retracts the record. It is drawn in Needs you, one card a record, the longest waiting first, and under Settings, "The record". A card leaves Needs you once either button's write succeeds; a failed write keeps it and says so under its buttons |

### A post's actions

| Item | Rule |
|---|---|
| The hover bar, from 900px | While a post or a channel entry is hovered or has focus, a small bar shows at its top right, overlapping its top edge by 14px, and the post's background takes a faint tint. It holds "+1", 👍 and 👀, each reacting in one press; Add reaction, which opens a picker of every emoji with a search field; Reply in thread; Forward; and ⋮. Each has a tooltip and an accessible name |
| Reply in thread | On a channel entry it opens the thread beside the channel with its box in focus. On a post in a thread it is Reply: it selects the post, the box shows it quoted, the reply carries `reply_to`, and what is in the box stays |
| ⋮ and the right click | A right click anywhere on a post, ⋮ in the hover bar, or the menu key or Shift+F10 on a focused post opens one menu: at the pointer for a right click, under ⋮ otherwise, kept inside the window. Rows: Quote (only with text in the post selected), Reply, on a channel entry or a Direct message Mark unread or Mark read (Unread), Copy text, Copy link, each an icon, a label and its key (Q, R, ⌘C), then a separator and Share…. Escape, a click outside or scrolling the thread closes it. Arrow keys move through it and Enter acts. At every width a post can take focus, so a keyboard reaches the menu below 900px as above it |
| Copy link | Copies the address of the post. Opening that address opens the thread scrolled to the post, which is marked for 2 seconds. `#<post id>` in a body keeps linking |
| On iPhone | A swipe right on a post or an entry replies, as Reply in thread does. A swipe that starts inside a block that scrolls sideways (a wide table, a code line) scrolls it and does not reply; the system's back swipe from the screen's edge is unchanged. A long press on a post or an entry lifts it, as iMessage's tapback does: a small rounded reaction pill ("+1", 👍, 👀, Add reaction) just above it and a compact menu just under it: Reply, on a channel entry or a Direct message Mark unread or Mark read, Forward, Copy text, Copy link, Share… A tap outside closes both (app.md, Thread and post controls) |
| Share… | Opens the system's share sheet (`navigator.share` in the page) with the selected text or the whole post as a quote, then "— <Name>, in <place>". No link: the address works only for the owner. With no share sheet, it copies the same text and says "Copied" |
| Forward | Opens the destination picker on channels and roles, titled "Forward to". Choosing one opens a new thread there with the post quoted and "Forwarded from <Name> in <place>" linking the original, in the box, for the owner to add to and send |

### The destination picker

The app has one picker for where a thing goes. It draws "Forward to" (A post's actions), and "Put on shelf" and "Which link?" (The channel's shelf) (D-1372-1).

| Item | Rule |
|---|---|
| Panel | Raised, as every dialog in the app is: a surface lighter than the page in dark and told apart from it in light, with a hairline edge and a soft shadow, in the theme's colours |
| Order | The title and the close button, a hairline across the panel's full width, the filter field, the list. Only the list scrolls |
| Rows | Buttons, left-aligned, with hover, press and focus states. A channel or a role has the mark and name it has in the left column. A link's row is its title and address |
| Groups | "Channels" and "Direct", muted headings as in the left column. With one group there is no heading. "Put on shelf" puts the current place's group first (The channel's shelf) |
| Filter | Any part of the name matches, ignoring case and a leading `#`; "Which link?" matches the title and the address. A group with no match loses its heading, and no match at all shows "Nothing matches" |
| Keys | The field has the focus when the picker opens. Up and Down move the marked row, Return picks it, or the first match when none is marked, and Escape closes |
| On iPhone | The field does not take the focus on opening, so the keyboard does not cover the list. With the keyboard up the list fits above it and scrolls |
| Height | The panel keeps its height as the list gets shorter |

### Reactions

Anyone in a thread may react to a post: the owner and every role. Reactions do not start a role's session, and yard gives no reaction a meaning of its own.

| Item | Rule |
|---|---|
| What is stored | One row per post, reactor and emoji, in `reactions` (`post_id`, `by`, `emoji`, `at`; key `post_id, by, emoji`). Any single emoji, and yard's own "+1", which is drawn as a "+1" chip and means agreement. 👍 means "go ahead" or "OK" and is a separate reaction. Reacting twice with the same emoji does nothing; removing one that is not there does nothing |
| Writes | `POST /api/posts/{id}/reactions` `{"emoji": "..."}` and `DELETE` with the same body, from the owner. `yard react <post> <emoji> --from <role>`, and `--remove`. A reactor is any configured role or the owner, as for a post |
| Reads | Every post in a thread read, and each entry's root, carries `reactions`: a list of `{"emoji", "by": [...]}` in the order each emoji was first used |
| Drawn | Chips under the post: the emoji and its count, tinted when the owner is among them. Each chip is a pill, its corners half its height at every text size (24 points at the default, the kit's Regular button, growing with the text), with a hairline border; the tinted one keeps its fill, and its hover, pressed and focus shapes follow the same corners (UNVERIFIED for focus). Chips wrap onto a second line rather than run off the post. Pressing a chip adds or removes the owner's reaction. Hovering it names who reacted |
| Delivered | A reaction reaches the post's author as an inbox item that reads "<Name> reacted <emoji> to your post <id>: <its first line>". It starts no activation, matches no `wake_on` and does not mark a running session to go again; it goes into the next eligible brief's **For your information** list like an fyi post. A thumbs up may not be read until the next session, so a role needing a go-ahead asks for a written answer. `yard wait --for` for a role outside yard still receives the inbox item. It is sent 5 seconds after the reaction; removed within those 5 seconds, it is not sent, and several reactions in them arrive as one item. A reaction to one's own post, and a removal after the item is sent, send nothing. A reaction to the owner's post marks the thread unread and sends no notification. In an unsubscribed thread nothing wakes the owner |
| What a reaction is not | An answer to a question card, an approval of anything on the keep list, or a request. Nothing replies to a reaction. Roles' briefs carry one line: react "+1" to agree instead of posting agreement, and react as a person would, sparingly; a thumbs up may wait until the next session, so ask for a written answer when a go-ahead is needed |

Settled in D-448-1:

1. Unread from a reaction. A thread is unread for the owner when the post rule for unread holds, and also when it holds a reaction by anyone but the owner, to a post the owner wrote, whose `at` is later than the time on the owner's `reads` row; with no `reads` row, any such reaction counts. `POST /api/topics/{id}/seen` moves that time forward on every call, even when the post id does not change, so opening the thread clears the mark. The same test feeds every `unread` the reads give: thread rows, channel and Direct counts, and Inbox's unread list. They stay booleans and counts of threads, and no read gains a reaction id. Muted, closed and non-member threads are left out, as for posts. Removing the reaction ends the mark.
2. The window is one pending item per author and post, and it is fixed. The 5 seconds start at the first reaction to that post by anyone but its author and do not restart. When they end, one item is sent if any of those reactions is still there. A reaction after the item is sent opens a new window. Reactions to two posts are two items. With one reactor the item reads `<Name> reacted <emoji> to your post <id>: <its first line>`; with several, `<Name> reacted <emoji> and <Name> reacted <emoji> <emoji> to your post <id>: <its first line>`, the reactors in the order they first reacted, each with its emojis in order, joined by ", " and a final " and ". The pending window is a row in `reaction_windows`, written with the reaction, so the CLI and the console, which write through their own stores, open it alike; D-448-1 allowed it to be held in memory and lost on a restart. `yardd` sends the items due every 2 seconds, so an item arrives 5 to 7 seconds after the first reaction. The window is settled at its deadline, not at the tick: a reaction or removal that arrives after the 5 seconds and before the tick first sends the item the window held, then applies. A reaction belongs to the window with `opened_at <= at < opened_at + 5s`, so one made in the millisecond a window ends opens the next. An author that is no longer a configured role when the window ends gets no item and its window is dropped. The item is a `post` from `yardd` to the author whose `reply_to` names the post; it is in no thread and starts none. Only `yardd` writes such a post: another writer's `post` with a `reply_to` is a post in that post's thread.
3. The owner's reaction does not make the owner a member. It does not join the reply line, the thread does not count toward bold or unread, and nothing later wakes the owner because of it. The chip still shows the owner among the reactors.
4. One emoji is the string `+1`, or exactly one extended grapheme cluster of at most 32 bytes whose first scalar is U+00A9 or above and is not alphanumeric. Skin tones, ZWJ sequences and flags pass. `ab`, `:+1:`, `é`, a CJK character, two emoji, and a keycap that starts with an ASCII digit are refused. The CLI and both console writes refuse with the words `a reaction is one emoji, or +1`: `yard react` exits non-zero and the console write returns 400.
5. An item is sent only when the post's author is a configured role. The owner as author gets only the unread mark. `yardd`, a lane, and any name that is not a configured role get nothing: the reaction is stored and drawn. A role that wrote in the thread is a member, so it gets its item.

### Quoting a part of a post

| Item | Rule |
|---|---|
| Choosing the words | Selecting text inside one post shows a "Quote" control beside the selection. On a phone it sits just below the selection, clear of the system's own selection menu; from 900px it sits above it, and the post's menu key and a right click offer it too. A selection that runs over two posts, or holds no text, shows none |
| What Quote does | Writes the selected text into the box as a Markdown quote, each line starting `> `, followed by an empty line, and puts the cursor after it. Text already in the box stays: the quote goes after it, with an empty line between, so several quotes build one reply. The box takes focus; the selection is cleared |
| What the reply answers | The reply's `reply_to` is the post of the last part quoted. Reply on a whole post does the same and also keeps what is in the box |
| Size | A quote as written into the box, its `> ` marks and any last line counted, is at most 2,000 bytes. A longer one is cut at the last line end that leaves room for a last line `> …`; where no line end does, it is cut at the last whole character that does. The cut never splits a character |
| Where | In a thread, on a channel entry and on a Direct message. On the last two, Quote opens the post's thread first, as Reply does. A new thread has no posts to quote |
| A quoted post | One line above the reply, shown only when the writer chose to quote (console-cards.md, A quoted post) |

### The box

| Item | Rule |
|---|---|
| What it holds | The text, the attach control and Send. No other control |
| Growing | Starts at two lines and grows with its text to eight, then scrolls; under 900px it is a one-line pill until it has focus ("The phone"). The same in Direct. The thread above stays scrolled to where it was as the box grows |
| Sending | Enter sends and Shift+Enter makes a new line, in every box. Enter during text composition (`isComposing`) does nothing, so an input method's own Enter is left alone. On a touch keyboard Enter makes a new line and the Send button sends. This is the one key handler a text box has; dictation and pasted text are untouched |
| It starts empty | Nothing is typed into it for the owner. Typing `@<role>` or `#<slug>` picks |
| Its empty text | Names where the message goes: "New thread in #<slug>" or "New thread in General" in a channel, "Message <Role>" on a role's page, "Reply" in a thread, and "New thread" from home, Recent or System |
| A role's page | Its box starts a new Direct thread with that role, with no role control |
| `@` | Typing `@` opens a panel of roles above the box. Letters typed after the `@` narrow it. A press, Enter on the marked row, or typing a role's whole name and then a space picks one role, writes `@<name>` and a space into the text, and closes the panel. Escape, a space straight after the `@`, or deleting the `@` closes it and picks nothing. A second `@` opens the panel again: it picks one role at a time, and that is how several are named |
| What is a tag | A tag comes from a pick and from nothing else. The box remembers each pick; on Send a picked role is a tag while its `@<name>` is still whole in the text. Editing other text does not lose a pick; deleting or changing the name does. A name typed after Escape, or pasted, is plain text and tags nobody. A draft keeps its picks, roles and a channel alike: each is saved with the draft's text, as what was picked and where its name stands, and restored with it after leaving the thread or reloading the page. The text is never read again for names |
| `#` | In a new thread's box, typing `#` opens a panel of channels that are current, then General. Letters narrow it, and once typed they also match hidden channels, listed after the rest. A pick writes `#<slug>` (`#general` for General) and closes the panel, by the same rules as `@` |
| One channel | A thread is in one channel. Picking a second channel replaces the first `#<slug>` in the text. A `#` in a reply box is plain text: a thread is moved with ⋯, Move |

### Where a new thread goes

The text decides, by its picks, in this order. `POST /api/topics` takes `work`, `to` and `tags`, and the page turns the picks into them.

| Picks | The thread |
|---|---|
| A piece of work | `work` is its slug; tagged roles go in `tags`; no `to`. The first tagged role is the addressee; with none tagged, the triage role is the addressee. The pick, not the text, gives the piece of work. The slug `general` is reserved for General: opening a channel with it is refused, so `in=general` and `#general` always mean General. A store that holds one anyway keeps it readable through `work=general`, and `in=general` marks General. The slug `inbox` is refused the same way, for `in=inbox` (t-1521); a channel that already has it keeps its own Mark all read (Writes, `POST /api/seen?in=inbox`) |
| General, or no channel, and no tagged role | No `work` and no `to`. The triage role is the addressee and places the thread. A thread whose only roles are the owner and the triage role reads as Direct with the triage role |
| General and one tagged role | No `work` and no `to`; the role goes in `tags`. The triage role is the addressee, as for any General thread, and the tagged role is subscribed, so the thread shows in General, where it was started. When the tagged role is the triage role it adds no subscriber, and the root's tag keeps the thread, a triage note, out of Direct. A thread sent `to` a role, with that role also tagged, is still Direct |
| No channel and one tagged role | `to` is that role: a new thread, Direct with it |
| General, or no channel, several tagged roles | The root is addressed to the first role named and the others are tagged, so each is subscribed and no other role gets it; the thread is in its channel and on no role's page. A role named twice counts once |

The triage brief lists all unhidden channels together, roles and the triage instructions, and the owner's other open threads whose newest post by anyone is within 48 hours. The cutoff is fixed, not a setting. A line after the threads counts older open threads omitted and gives `yard search --kind post <words>` to search them; there is no line when none are omitted. If one-line entries still exceed the subject budget, the quietest threads are omitted first and included in that count. Channels, roles and instructions are never omitted; if these cannot fit the brief still fails. This replaces D-125-5's rule that no entry is omitted. No thread is changed, closed or hidden, and app lists and `yard read --open-topics` are unchanged.

### The Direct box

A Direct thread is the owner and one role subscribed. A talk with several roles is a thread in a channel.

| Item | Rule |
|---|---|
| The `@` panel in Direct | In the Direct composer and in the reply box of a Direct thread, the panel lists the thread's own role and no other, and no `all`. Under it is one line of text, not a control: "For another role, start a thread in a channel." Letters that match only another role show that line alone |
| A name typed or pasted | Plain text. It tags nobody |
| A draft | A draft restored into a Direct box drops a pick of another role and keeps its text. The name stays as plain text |
| Bringing a role in | Forward on any post of the thread opens a new thread in a channel or with a role, quoting the post. It is the one route the page offers |
| A role's own tag | A role that tags another role into a Direct thread through `yard post` subscribes it; the thread remains Direct with the first and never shows in General |
| The API | `POST /api/topics` and a reply take `tags`; the page sends no other role's name from a Direct box |

### A send that got no answer

| Item | Rule |
|---|---|
| Refused | A send `yardd` answered with anything but success is certain: the draft stays with the refusal's words |
| No answer | A send with no reply (timeout, connection lost after the request left) is uncertain. The draft stays and Send is not offered at once. As soon as `yardd` answers, the page reads back: a reply reads the thread; a new thread reads its actual destination from the sent request, even if the draft's pick changes or the app restarts. A Direct send reads that role's Direct list; an unaddressed send checks General and, if not found there, the owner's threads, since triage may place it in Direct. If either read needed to settle it fails, Send stays off. Older saved uncertain sends without a destination read the open page as before |
| Read-back | A post by the owner whose text equals the draft's, at or after the moment the send started, means the send happened: the draft is cleared and the page shows that post. Otherwise the draft stays under the line "This may not have sent." with Send again. If the read-back fails, the draft stays under that line, Send stays off, and the next refresh reads back again. Nothing is sent again without the owner pressing Send |

### Text cut short

- A long post shows its first 2,000 bytes and "Show more"; a code excerpt under "The whole change" shows its first lines and "<n> more lines"; an entry shows its first eight lines and "Show more".
- On open, nothing on screen moves and the text grows downwards.
- The control that closes sits at the foot of the opened text. While the text is open nothing is drawn above it; while it is closed, "Show more" or "<n> more lines" sits after the first part.
- It reads "Show less", for posts and code excerpts alike.
- On close, "Show more" (or "<n> more lines") is brought fully into the part of the thread that the sticky header and the composer do not cover, by the least scroll, at once and never smoothly; when it is already fully there nothing scrolls. It then has focus.
- Each control is a button that carries `aria-expanded`: `false` on the one that opens, `true` on "Show less".
- A card from `yardd` keeps "Show the detail" and "Hide the detail": its detail is a fold that holds a command and log names, not text cut short, and this list does not change it.

### Spacing

| Item | Rule |
|---|---|
| Section headings | In the left column, the lists, the channel and the rail: 13px, weight 600, the quiet colour, 14px above and 6px below |
| Day lines | 12px, a hairline each side, 14px above and 4px below |
| A channel entry | 10px above and below. The mark 34px. The root text 15px, cut at eight lines at every width |

## Search

One row per thread, with its best matching line and a count of matches: a thread has a title the owner knows it by, and one busy thread would otherwise fill the list. Three chips narrow it. Threads, tickets and sessions are searched, each a kind, and the client also finds channels and roles by name ("Channels and roles" below). Events are not a kind: they are many and are read by a role's query, not by eye.

### What is searched and how

| Item | Rule |
|---|---|
| Threads | A thread's title, the text of each post in it that is not an `event`, and the names of its posts' files (not their contents). Every thread, those in hidden channels included, the owner subscribed or not. The hidden first post of a role's Direct conversation is not searched, as a post or as a title, like a stand-up's: only a title a rename stored finds the conversation itself (t-1947). Its messages and the threads in it are searched like any other |
| Tickets | A ticket's id, title and body, open or closed |
| Sessions | The events of every run the reader may read ("Sessions" below) |
| Words | Every word of the query must be in the thread or the ticket; the last word matches the start of a word, so results follow typing. Case and accents are ignored. Punctuation separates words; nothing in the query is an operator |
| Bounds | A query is 2 to 200 bytes after trimming. A shorter one returns nothing and is not an error; a longer one is 400 |
| Order | Results whose title holds every word come first, then the rest; each group by latest activity, newest first. 20 to a page |
| The index | A full-text index in the store, written in the same transaction as the post, the title or the ticket it covers, and built from the existing rows when the store is upgraded |

### On screen

| Item | Rule |
|---|---|
| Where | Under 900px, Search in the bottom bar opens search over the whole screen with the box in focus; the field is a capsule, the shape of the other floating controls. From 900px, the search capsule in the left column and the shortcut Command-K (Control-K off the Mac) open a panel 640px wide at the top of the window |
| Chips | Under the box. Kind: All, Conversations, Tickets, Sessions, Channels and roles. In: a channel, General or a role's page. From: a role or the owner. In and From describe posts, so with either set only conversations show. Opened from inside a channel or a role's page, In starts set to it; one press clears a chip. In and From do not apply to a session hit: with Sessions the only kind chosen they are not drawn, and with all kinds they narrow threads and tickets only. With Channels and roles chosen they are not drawn and are ignored, and another Kind brings back what they were set to |
| Channels and roles | A group under that heading, above the other results. It holds each channel, General and hidden ones included, and each role that has a word of its name starting with each word of the query, ignoring case and accents, and every other mark written over or under a letter, such as Arabic's vowel marks; a channel also matches by its slug, a role by its id. A channel's purpose is not searched. A channel or role whose shown name equals the query comes first, not one whose slug or id does, then the rest by latest activity. A row is the name, after the channel's sign or the role's mark, with "Hidden" where that holds. The client matches against the channels and roles it already holds from Home's read, so the group shows as the owner types, waits for no search and needs no route; until that read is in, it is absent. The 2-byte minimum holds. At most five show, then "Show all <n>". It shows with Kind on All and nothing chosen in In or From: an In set by the page search was opened from does not hide it until the owner makes a choice in In or From, and with both on Any it shows again. With Kind on Channels and roles it shows alone, every match, and no search is sent. With another Kind it does not show. A search that fails leaves it above the error |
| A thread's row | The title; its place, with "Hidden" where that holds; the best matching line as "<Sender>: <text>", cut to 140 bytes around the first match; "<n> matches" above one; the time of its latest post. Matching words are bold |
| A ticket's row | Its id and title, its state, and the matching line of the body when the title does not hold the words |
| A session's row | The ticket's id and title, or the role's name for a run with no ticket; the event's kind; when; and the snippet, with the found words bold. It opens the run's page at event `n`, scrolled to it and marked |
| Opening | A thread opens at its first matching post (beside the channel from 900px), with the words marked and a control that steps to the next and the previous match and reads "2 of 4". A ticket opens its page. A channel opens, and stays hidden if it was; a role opens the conversation with it, empty when there is none yet |
| Keys | From 900px, Down from the box to the rows, Up and Down through them, the channels and roles first, Return opens, Escape closes the panel and returns focus to where it was |
| While typing | The page asks 200 ms after the last key and drops an answer to an older query; under 2 bytes it asks nothing |
| Nothing found | "Nothing matches", and which chips are set, only when no channel or role shows either |

### The reads

| Read | Rule |
|---|---|
| `GET /api/search?q=<words>&kind=<topic or ticket>&in=<work slug, "general" or "role:<name>">&from=<role or "owner">&before=<cursor>` | Returns `{"results": [...], "next_before": <cursor or null>}`. 400 `kind`, `in`, `from` or `before` for a value it does not know, and `q` past 200 bytes; the error names the parameter. With `from`, only that sender's posts are searched, not the title; with `in` or `from`, no tickets. A thread's `matches` counts its posts that hold a word of the query, and `line` is its post holding the most words, newest first on a tie, or the root when only the title matched. Its `activity` and `role_machines` are as in the thread list |
| A `topic` result | `{"kind": "topic", "id", "title", "place": {"kind": "work", "general", "role" or "direct", "name", "slug", "hidden"}, "matches": <count>, "line": {"post", "sender", "text", "at"}, "last_at", "in_title": <bool>}`. `direct` is a role's Direct conversation itself: its place is `{"kind": "direct", "name": "Direct", "slug": null, "hidden": false}` and its `title` the role's id, which the app shows as the display name when there is one, with "Direct" under it; `line` holds the renamed title that matched. A message or a thread inside the conversation keeps the kind `role` |
| A `ticket` result | `{"kind": "ticket", "id", "title", "state", "line": <text or null>, "last_at", "in_title"}` |
| `GET /api/topics/{id}?q=<words>` | Adds `"matches": [<post id>, ...]`, oldest first |
| `GET /api/sessions/search` | "Sessions" below |

Search is a read like the others: it needs what they need and no more.

## Files on a post

A role that makes a chart, a mock or a page of its own hands it to the owner as a file on a post, and the owner shows a role a screenshot the same way. A page of HTML opens in the browser, sealed from the console by a header on the response, never inside the console's own page, where its script would act as the owner.

| Item | Rule |
|---|---|
| Who attaches | A role: `yard post ... --file <path>`, repeated. The owner: a control in the reply box and the new-thread box, which takes a file, a photo or a pasted image |
| How many, how large | At most 10 files on a post and `[console] file_max_bytes` each (default 10 MB). A post over either is refused whole, with the reason, and nothing is stored. `files/` holds at most `[console] files_max_total_bytes` (default 5 GB), and an upload is also refused when it would leave the disk under the floor the disk check uses. System and `yard settings` show the total in use |
| What is accepted | The kinds in `[console] file_kinds`. Default: PNG, JPEG, WebP, GIF and PDF, each told by its leading bytes whatever its name; and the text kinds HTML, SVG, Markdown, CSV, JSON and plain text. A text kind must be valid UTF-8 with no NUL byte, and which one it is comes from the end of its name (`.html`, `.htm`, `.svg`, `.md`, `.csv`, `.json`); any other name is plain text. A name never makes a file an image or a PDF, and bytes that are an image are an image under any name. Bytes that start with an image signature but whose header gives no width and height are kept as the kind `other`, which `file_kinds` does not list and which is always taken: it is served as a download, never as an image. The name is kept for show, at most 120 bytes, with any path removed |
| Stored | The bytes as sent, as a file in `files/` beside the database, named by its content hash, and a row holding the post, the name, the kind, the size and the hash. The same bytes attached twice are stored once. A file is never run or unpacked by `yardd`. A copy of the store is the database and `files/` together. The backup keeps one `files/` in `backup_dir` beside its copies of the database, brought level after each copy: a hash it lacks is copied in, and one gone from the live `files/` is removed. There is no move command: a move by hand copies the database and `files/` both, and `yard doctor` shows what a move left behind |
| An image | Drawn in the post under its text, at most 360px tall and the post's width, loaded when it nears the screen, its space reserved from `width` and `height`. A press opens it at full size. Several images sit in a row that wraps. App only: a thread's entry in a channel's list draws each image as a 72 point square with 8 point corners, cropped to fill, in a row that wraps 8 points apart; a press opens it at full size, and one that is loading, failed (the Retry icon, pressed to read again), removed or missing keeps its place in the row (app.md, Files on a post in the app; t-1753). An open thread and a role's Direct page keep the size above |
| Any other file | A row under the text: a sign for its kind, its name and its size. A press opens the viewer in a new tab; for a PDF the viewer starts the download. The app differs for the four text kinds it draws itself (Opened from the app) |
| Served | `GET /api/files/{id}` to any reader but a job's token (Passkey, Every read wants a reader), with the stored kind and never one taken from the upload, `X-Content-Type-Options: nosniff`, `Cache-Control: private, immutable` and a `Content-Disposition` that names the file. An image is `inline`. A PDF is an `attachment`. A text kind is served only into the viewer's frame, which the request shows by `Sec-Fetch-Dest: iframe` and `Sec-Fetch-Site: same-origin`; any other request for it is answered 303 to the viewer. It carries `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' <hosts>; style-src 'unsafe-inline' <hosts>; img-src data:; font-src data: <hosts>; report-uri /api/files/blocked`, where `<hosts>` is each host of `[console] file_script_hosts` as `https://<host>`. The media type is `text/html` for HTML, `image/svg+xml` for SVG and `text/plain; charset=utf-8` for every other text kind; SVG is a text kind, served only into the viewer's frame, since it can hold script. An image or a PDF carries `Content-Security-Policy: default-src 'none'; sandbox`. `other` is `application/octet-stream`, an `attachment`, under the same policy |
| Read as text | `GET /api/files/{id}/text` returns `{"id", "name", "kind", "text"}` as `application/json` with `X-Content-Type-Options: nosniff`, for the kinds `markdown`, `text`, `csv` and `json`, so a client can draw the file itself. It takes the same readers as `GET /api/files/{id}`, and never sends the file under a type a browser would run. Any other kind is 404 `kind`; a removed or missing file is answered as `GET /api/files/{id}` answers it. It changes nothing in how that read or the viewer serves a file |
| The viewer | `GET /files/{id}`, to a signed-in session: a page from `yardd` that holds the file's name and, for a text kind, one frame, `sandbox="allow-scripts"`, showing the file. The viewer's own policy is `default-src 'none'; style-src 'unsafe-inline'; frame-src 'self'`, so the frame can be sent to no other address. The guarantee that a file reaches nothing rests on three rules yard sets, and a browser that changes how it reads one of them is checked against that rule: the viewer's header `frame-src 'self'`, the only rule that keeps the frame from navigating itself, by a link or its own address, to another host (a sandboxed frame may navigate itself, and `navigate-to` never shipped); the file's own header policy, `default-src 'none'` with only the listed hosts, which stops its loads, fetches and connections; and the frame's sandbox, `allow-scripts` alone, with no `allow-top-navigation*`, `allow-popups*`, `allow-forms` or `allow-same-origin`, which stops the top window's address, new windows and forms. The browser test runs in full Chrome and in chrome-headless-shell, and CI fails it if either is missing. For a PDF it holds the name and starts the download. Without a session it shows the passkey sign-in and then does the same |
| What the seal does | The file runs in the frame with an origin of its own. Its script runs. It cannot read the console's cookies or storage, cannot read an answer from the console, and a write it sends carries no console `Origin` and is refused by the rule every write already follows. It cannot fetch or post, open a window, submit a form, or move its frame or the tab to another address. It may load scripts, styles and fonts from the listed hosts and nothing else. A page a role writes therefore holds its own data, and shows what was true when it was made |
| What the seal does not do | A request to a listed host has an address the page chooses, so a page can put what it shows into that address and the listed host receives it. Nothing reaches a host that is not listed. Each host added to the list is one more place a page can send to; an empty list closes this |
| The listed hosts | `[console] file_script_hosts`, a kept setting: a list of bare host names, matched exactly, `https` only. A bare host name is ASCII with two labels or more, each 1 to 63 characters of `a-z`, `0-9` and `-`, not starting or ending with `-`, at most 253 characters, with a last label that is not all digits; uppercase, a trailing dot, a single label, an IP address, non-ASCII, an empty entry, white space, a wildcard, a port, a scheme or a path stops `yardd` at start, with the reason. It ships holding one public library host, `cdnjs.cloudflare.com`; an empty list lets a page load nothing. When a page is stopped from loading something, the browser tells `yardd`, which writes the event `file.blocked` with the host and the file, so the list is grown from what pages were found to need |
| Opened from the app | The app draws a `markdown`, `text`, `csv` or `json` file of at most 1 MB (1,000,000 bytes) on a screen of its own, from Read as text, with "Open in browser" on it (app.md, Files on a post in the app). For a larger one, and for HTML, SVG and PDF, it opens the viewer's address, `<origin>/files/<id>`, in the system's browser. No address carries a permission |
| A role reads one | `yard read` lists a post's files as `{id, name, kind, size}`; `yard file get <id> --out <path>` writes the bytes. A role may get a file of any post it may read |
| How a role's file travels | On the socket a role already uses, in chunks: `file begin` with the name and size, `file chunk` with at most 512 KiB each, in order, and `file end` with the hash, which `yardd` checks. `yard file get` reads by id, offset and length (`file read`). An upload not ended within an hour is dropped: `yardd` sweeps each tick, and a read of one past its hour is refused before the sweep. `file begin` and each `file chunk` check the total and the disk floor, counting what open uploads declared and have not yet written, so an upload never ended cannot fill the disk. Each `file chunk` is one write transaction from the upload's lookup to the append, so two chunks at one offset cannot both be taken. `yard post --file` uploads every file first and posts only when all were taken; on a refusal it prints the reason and posts nothing |
| Removing | The owner may remove a file from any post, and a role from its own: the row stays with `removed: true`, the file is not served, and the post reads "<name> was removed" in its place. The bytes stay on disk |
| Deleting bytes | Only `yard file purge`, run by the owner: it lists the hashes that no row uses, counting neither a removed row nor a dropped one but counting an upload still waiting for its post, each with its own size in the text and in the JSON (`hashes: [{hash, bytes}]`), and deletes them on `--yes`. Nothing deletes bytes on a timer |
| A missing file | When a row's bytes are not on disk, as after a restore of the database alone, the read marks the file `missing`, the post shows "<name> is missing", and `GET /api/files/{id}` is 404. `yard doctor` lists missing hashes and hashes no row uses |
| Search, notifications | A file's name is searched with its post's text; its contents are not. A notification does not mention files |
| Changing | The size and the kinds are operating settings; none of the three needs a release |

Files are stored outside the database because they are larger and many, and would be copied with every backup of the store.

### A reply of files alone, and the draft's files

- In a reply, files alone enable Send: a screenshot needs no words. `yardd` takes a reply, or an answer, with blank text when it carries a file, and still refuses one with neither. A new thread still needs text, because its first line is its headline.
- A kept draft keeps its uploaded files with its text, in `yard.files.<box>` beside `yard.draft.<box>`, as `{id, name, kind, size}`. Leaving the thread, a reload, a refused send and an uncertain send lose nothing; only a send `yardd` accepted clears the files it carried, and emptying the text does not clear them. An upload under way or refused is the page's alone and is not kept.
- `yardd` drops an upload not put on a post within an hour, so the page asks `HEAD /api/files/{id}` for each kept file once a page load, and again after a send refused with `files`: a 404 shows that file as gone, with its remove control, and Send stays enabled and carries the rest.
- The read-back after an uncertain send compares the text and the set of file ids: a post that matches both counts as sent. A send's files are never put on a post apart from the post, so a refused file leaves the question open and the thread unwritten.
- Files picked together are all listed as uploading when picked, so Send waits for each.

### Contract

| Where | Rule |
|---|---|
| Writes | `POST /api/files`, a session write with the bytes as the body and the name, percent-encoded UTF-8, in `X-Yard-File-Name`: returns `{"id", "name", "kind", "size"}`. `?unnamed=1` says the sender gave the file no name and the one in the header is the client's, as for a pasted image; an empty name says the same. The notification's text reads it (app.md, Encrypted notifications). 400 `kind`, 413 `size`. The row of a file not put on a post within an hour is dropped; its bytes wait for a purge |
| Writes | `POST /api/topics`, the reply write and the answer write take `"files": [<id>, ...]`: 400 `files` for more than 10, an unknown id, or one already on a post |
| Writes | `DELETE /api/files/{id}`. `POST /api/files/blocked` takes the browser's report. It needs no session and is outside the `Origin` rule, because the frame that sends it has no origin; it accepts only a report whose blocked address and whose file id parse, of at most 4 KB, stores the host and the file and nothing else from it, and writes at most one event a minute for a file |
| Reads | `posts[].files`: a list of `{"id", "name", "kind", "size", "width", "height", "removed", "missing"}`, with `width` and `height` only on an image, in `GET /api/topics/{id}` and `GET /api/direct/{role}` |
| Reads | `GET /api/files/{id}`; `HEAD /api/files/{id}`; `GET /api/files/{id}/text`; `GET /files/{id}`, the viewer |
| `yard post` | `--file <path>`, repeated; the client uploads each in chunks first |
| `yard file` | `get <id> --out <path>`, `rm <id>`, `purge [--yes]` by the owner; on the socket `file begin`, `file chunk`, `file end` and `file read` |
| `yard doctor` | Lists missing and unused hashes in `files/` |
| Config | `[console] file_max_bytes`, `[console] files_max_total_bytes`, `[console] file_kinds`; `[console] file_script_hosts`, a kept setting |
| Events | `file.added`, `file.removed` (post, name, kind, size); `file.blocked` (file, host) |

## Pictures and marks

### Role marks

A role has a mark: one glyph from a set the console ships and one colour from the console's palette. The mark is what shows for whoever has set no picture, and while a picture loads.

- A role picks its own with `yard role mark --glyph <name> --colour <name>`; `yard role mark --list` prints both sets. Admin may set any role's. It is an operating setting in the sense of settings.md, stored in the database and changed without a release, but it is not a `yard set` key. With one flag, the other part stays as it is.
- No two roles hold the same pair. A pair another role holds, picked or derived, is refused with the holder's name; an unknown name is refused.
- A role that has picked none gets one derived from its name, so every role always has a mark, and reads the same derived mark every time. The derived glyph is a fixed function of the role's name; of two unpicked roles that get the same glyph and colour, the later name takes the next free one. The derived colour is, of the eight colours, the free one farthest in hue from the colours other roles already hold, the earliest in the set on a tie, with the roles taken in order of name.
- The set starts at 24 glyphs and 8 colours, each colour in a light and a dark value. One file under `yard/console/` holds them; `yardd` validates against it and the page reads it. No colour is yellow. A name that has shipped is never renamed or removed.
- The owner's mark is the glyph `owner` and `yardd`'s is `yard`, both in the text colour and outside the set.
- A change writes `role.mark_changed`.

### Pictures

Each role and the owner may set a picture.

| Item | Rule |
|---|---|
| Who has one | Each role and the owner. The store keys a picture by the name that posts carry, so a second person or a person's own agents need no other table later |
| Setting | A role: `yard role picture <file>`, and `--clear`. A role may also set a close-up of its picture, drawn at small sizes: `yard role picture --small <file>`, checked as the picture is, and refused while it has no picture; `--small --clear` clears only the close-up (with none, it says so and writes nothing), `--clear` clears both, and a new picture clears the close-up, which showed the old one, and says so. The owner's picture has no close-up. The owner: Settings, "Your picture", which takes a file or the camera roll; `POST /api/picture` with the bytes as the body, `DELETE /api/picture`. Each sets only its own |
| What is accepted | PNG, JPEG or WebP by its leading bytes, not by its name or a header; at most 512 KB; between 64 and 1024 pixels a side, read from the file's header. Anything else is refused with the reason (400 `type`, `size` or `dimensions`; `size` for a file over the limit), and nothing is stored. A body over the picture route's body cap (1 MiB) gets the same 400 `size` refusal with the same reason, from its declared length and without keeping the rest of the body, not the generic 413 other routes give. SVG is refused: it is a document that can carry script, and the console would have to trust it |
| Stored | The bytes as sent, in the database, with their type, size, a content hash and when they were set. One per name; setting replaces. A close-up is kept the same way, one per name, in its own table (`small_pictures`; P-17806). The server does not resize or re-encode |
| Served | `GET /api/pictures/{name}?v=<hash>`, and `?small=1&v=<hash>` for the close-up, to any reader but a job's token (Passkey, Every read wants a reader), with the stored type, `X-Content-Type-Options: nosniff`, `Content-Disposition: inline` and a year's `Cache-Control: private, immutable`. Without a picture, or without a close-up where one is asked for: 404 |
| Drawn | In a circle, cropped to cover from the centre, wherever a mark is drawn. The app draws a role's close-up there in place of the picture when it has one, and the full-size viewer shows the picture; the web console draws the picture. The console draws the mark when the read gives no picture or the image fails to load. A retired role (nav's `retired`) keeps its picture, drawn without colour, and without one its mark is grayed, wherever the app draws that role's picture or mark, in light and dark. The one exception is the full-size viewer, which shows the stored picture as it is (D-1579-1) |
| Changing | An operating setting, no release. A change writes an event `picture.set` or `picture.cleared`, with `"small": true` in its subject for a close-up, and one for each thing changed; it posts nothing and starts no role |
| In nav | `roles.<name>.picture`: the content hash, or `null`; `retired.<name>.picture` and `owner.picture` the same. `roles.<name>.small` and `retired.<name>.small`: the close-up's hash, or `null` |

A picture is never fetched by URL: the console would fetch from wherever a role names, and the owner's address would go with it.

### Display names

A role may set the name the owner sees in place of its id. The id (roles.d) stays what addresses it.

| Item | Rule |
|---|---|
| Setting | A role: `yard role name <text>`, and `yard role name --clear`. Only its own, checked against its token as `yard role picture` is |
| What is accepted | 1 to 24 characters: ASCII letters, digits, spaces and hyphens, with no space at either end. Compared without case, a name equal to another role's id or display name, or to `owner`, `admin`, `yard`, `yardd`, `you` or `all`, is refused with the reason. A role's own id is its to take. No two roles hold one name: a removed role keeps its name for when it is added again, but another role may take it, and then the removed role has none. A role added under an id that another role shows as its name has the id: `yardd` clears that name at the reload or start that brings the role in |
| Changing | An operating setting, no release. A change writes the audit action `role.name_set` or `role.name_cleared` (its actor `yardd` when `yardd` cleared it); it posts nothing and starts no role |
| In nav | `roles.<id>.name`, or `retired.<id>.name` for a retired role: the display name, or `null` |
| Label | A role's label is its display name, else its id. A name starts a sentence as written; an id is capitalised there |
| Where it shows | What `yardd` writes to the owner: card titles and texts, alerts and their notifications, and push notification titles. A sentence gets the label when it is written and keeps it: nothing is replaced when read, so a later name rewords nothing already stored. An alert that goes to a role first keeps ids until the owner's card of it is written, which has the names of that moment. The line that ends an alert follows the same rule: names on the owner's card, ids in the role's thread |
| Where the id stays | Addressing, `--to`, tokens, routes, stored records' role fields, events, the CLI's output (`yard role name` echoes what it set), lines written to or read by roles, and a text that goes to both the owner and a role, such as the owner's card of an alert a role handed on (the role is a member of its thread). A card's buttons name a role by its id |

The role names list in a role's fixed part (roles.md section 6, part 1a) is the one place a role reads a name: its lines keep the id, and the list gives the name beside it.

The app shows the label too, and reads a name typed after `@` (app.md, Role names).

## Notifications

The installed page's notifications are gone (t-1129): `sw.js` and the manifest are deleted, and `POST /api/push/subscriptions` takes only the app's `apns` form (app.md, Notifications); the Web Push form is refused 400 `kind`. What is sent, and to which device, stands for the app. The key pair and `yard push rotate` stay: an app device is stored under the key's fingerprint and the console's origin, so a new pair or origin ends app devices too, and the sender still serves a Web Push row stored before. The Web Push lines below record what was built.

The console is installed on the owner's phone from the browser, and an installed web page can receive push notifications. What decides what is sent, and to which device, is in `yardd` and serves a later app unchanged.

### What is sent

| Sent | Not sent |
|---|---|
| A thread enters Needs you (a question to the owner, a record to confirm), or a post tags the owner | A post that adds nothing to Needs you |
| | Anything in a thread the owner has unsubscribed from |
| A post of kind `alert` to the owner or to all | An `event` line |
| | A post the owner wrote |
| A stand-up's summary, and a post for the owner in a stand-up (Stand-ups) | A turn message, a stand-up's reports and the roles' discussion |

Each of the two kinds has a switch in the console, under Settings, "Notifications". Both start on. A third, "Every reply in my threads", starts off.

| Item | Rule |
|---|---|
| Words | The title is the role's label (Display names), as when it is sent. The body is the thread's title, cut at 120 bytes: a standing topic's is its role's label, and a post in a thread inside one is sent with that thread's headline and id, the owner reached through the standing topic's subscription; the standing topic's root note is never the body (t-1257). A record to confirm is sent as "Needs you to confirm an answer: <the question asked>", on one line and cut the same way (with no question asked, the words before the colon), whether or not it names a thread. In what the push service can read, the post's text, a card's fields and the owner's words are never in a notification, the question a record asks being the one exception: a lock screen is read by whoever holds the phone. The app is also sealed the start of the message, which its extension shows under the role and the thread's title; the device's "Show Previews" setting decides whether a locked screen shows it (app.md, Encrypted notifications) |
| Opening | A press opens the thread; a press of a record to confirm opens Needs you on its card (app.md, Notifications). A notification has no buttons |
| One per thread | A newer notification for a thread replaces the older one on the device. At most one is sent per thread in 60 seconds |
| Console in view | A device whose installed console has been in view in the last 15 seconds is sent nothing: the page already shows it. Only that device is skipped; a tab open on a laptop does not silence the phone |
| Count on the icon | The installed console sets its icon's badge to the Needs you count (`nav.needs_you`), and clears it at zero |
| After the fact | A notification is not taken back when the owner answers on another device |
| Quiet times | None of yard's own. The phone's focus and schedule settings do this already |
| The payload | The role, the title and the thread's id, and nothing else. The id is an identifier, not content: it is the notification's tag, so a newer one for a thread replaces the older, and its link, so a press opens the thread. An alert to all, which is in no thread, is sent with its headline and no id. So is a record to confirm that names no thread. The app is also given a record's name, and a keyed app device is sealed the thread's title and the start of the message (app.md, Server) |
| A test | "Send a test" sends one notification to every listed device and skips every rule: the switches, subscription, the 60-second rule and the in-view rule. Its role is `yard`, its title "Test notification", and it has no thread id |

### How

- The console has a service worker and a web app manifest. Notifications are offered only in the installed console; in a browser tab the sheet says to add Yard to the Home Screen first.
- "Turn on" is a press, since a device grants permission only to one. It asks the device for permission and registers a push subscription, which the console sends to `yardd` with a label for the device. "Turn off" removes it. A device is listed in the sheet with its label and when it was last sent to, and any can be removed. "Send a test" sends one.
- `yardd` sends by Web Push: an HTTPS request to the subscription's endpoint with the payload encrypted to that device's key, so the push service that carries it cannot read it. No outside notification service carries the thread titles. It signs requests with a key pair it creates on first use. The private half is a file of mode 0600 in `yardd`'s key directory, beside its other keys and not in the database, so a copy of the store for a backup or a move carries no secret of this kind. It is never printed, exported or sent, and appears in no read, log, event or store row. A store moved to another host without the file gets a new pair there, and each device subscribes again.
- `yard push rotate` (admin) makes a new pair and removes every subscription; each device turns notifications on again. It is the answer to a leaked key.
- Sends run on a task of their own with a 10-second limit on each request. A push service that is slow or never answers delays no pass, no post and no read.
- An endpoint is accepted only when it is `https` on port 443 and its host equals, exactly and not by suffix, one in `[console] push_hosts`, default `web.push.apple.com`, `fcm.googleapis.com` and `updates.push.services.mozilla.com`. A send follows no redirect. `yardd` therefore calls no address a page hands it.
- Each send sets `Urgency` `normal` and `TTL` four hours. A 429 is retried after the time its `Retry-After` gives. A 404 or 410 is "gone".
- The encryption and the request signing use an existing implementation of the two standards (RFC 8291 and RFC 8292), not one written here.
- Every push that reaches a device shows a notification. A browser withdraws a subscription whose pushes are handled silently, so everything that holds a notification back happens in `yardd` and the service worker never drops one.
- A subscription belongs to the console's origin and to the key pair it was made with. A change to the console's host name or port, or a new key pair, ends every subscription, and each device turns notifications on again. System shows the public key's fingerprint and when the pair was made, so a change is seen.
- The push service is told a contact for the sender. It is `[console] push_contact`, a kept setting with no default, holding a `mailto:` address or an `https` URL, which need not be personal. It goes to Apple, Google and Mozilla, so setting it is the owner's step: no role fills it in. Notifications cannot be turned on until it is set, and the console's own host name is never sent in its place.
- Notification progress and each device's owed delivery are kept together in the store before sending. A new sender resumes that progress, including posts written while it was down. The first start after this ships begins at the newest post, without replaying existing posts or pending confirmations. Retries keep their failure count and next attempt's wall-clock time across restarts; a removed device's obligations are dropped.
- Recovered deliveries are sent only while their post is under one hour old and unread. Older or read posts are dropped, as are confirmations no longer pending. This also bounds retries while the sender stays up, so an update does not cause a burst of stale alerts.
- Delivery is at least once: if a provider accepts a send but its answer or the local acknowledgement is lost, the notification may arrive twice. The thread id is the Web Push `Topic` and Apple's `apns-collapse-id`, so a provider that still holds the earlier notification replaces it rather than adding another.
- First key creation writes and syncs a temporary file, then renames it into place under a lock shared with rotation, never over an existing key. An empty key file from an interrupted older creation is replaced. Any other unreadable or invalid key is reported, not replaced; a valid key is kept unchanged.
- A push service's "gone" answer removes the subscription. Another failure is retried three times over five minutes. System shows a trouble line while a device's sends are failing.

### The sheet

"Notifications", in Settings. In the console added to the Home Screen: a label field and "Turn on", or "Turn off" for the device this browser turned on; in a browser tab, how to add Yard to the Home Screen in its place. Then where the contact goes (to Apple, Google and Mozilla, whose services carry the notifications), the three switches, each device with Remove, and "Send a test".

The service worker (`/sw.js`) shows a notification for every push: the role's name as its title, the thread's title as its body, the thread's id as its tag, and a press opens `#needs/topic/<id>`; a push it cannot read shows "Something new in Yard" and opens Recent.

### GET /api/push

The notification sheet and System's notifications card. Fixture: `fixtures/push.json`. It wants a reader, as every read (Passkey, Every read wants a reader); the private half of the key is never in it.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `public_key` | string | The public half of the key pair, uncompressed and base64url: the console's `applicationServerKey` | the key file |
| `key_fingerprint` | string | The SHA-256 of the raw public key: its first 16 hex digits in four groups of 4, separated by spaces (`3f9a 0c41 d27e 88b5`), as `yardd` and `yard push rotate` print it. System shows it, so a new pair is seen | the key file |
| `key_made_at` | string | When the pair was made, RFC 3339 in UTC (`2026-12-11T14:20:05Z`) | the key file's time |
| `contact` | boolean | Whether `[console] push_contact` is set: the contact a Web Push send carries. No write is refused for it since the Web Push form went (t-1129) | config |
| `settings.needs_you`, `settings.alerts`, `settings.replies` | boolean | The three switches | `push_switches` |
| `app_off` | string or null | Why nothing goes to the Yard app (app.md, Notifications): "Push to the app is off: set <names> in [console]", naming each unset `apns_key_file`, `apns_key_id`, `apns_team_id` and `apns_topic`, or why the key file was refused. Null while push to the app is set up. Never the key's path or contents | config, the key file's mode |
| `app_key_refused` | boolean | `app_off` is the key file refused, which System shows too | as above |
| `devices[].id` | integer | The device; `DELETE /api/push/subscriptions/{id}` removes it, and a console it belongs to sends it in `X-Yard-Visible` | `push_subscriptions` |
| `devices[].kind` | string | `web` for an installed console, `apns` for the Yard app | `push_subscriptions` |
| `devices[].label` | string | The name the owner gave it when turning notifications on: 1 to 40 characters, filled in from the browser (`iPhone, Safari`, or `This device`) | as above |
| `devices[].added_at` | ms | When it was subscribed | as above |
| `devices[].last_sent_at` | ms or null | When a notification last reached its push service; null before the first | as above |
| `devices[].failing` | boolean | Its sends are failing and being retried | as above |

### Contract

| Where | Rule |
|---|---|
| Writes | `POST /api/push/subscriptions`, `{"kind": "apns", "token", "environment", "label", "key"}` (app.md, Server): the write binds the registration to the session's passkey, read in its transaction; re-registering the same token transfers it to that passkey (D-2602-3). Any other form or kind is 400 `kind`; the Web Push form, `{"endpoint", "keys", "label"}`, is no longer taken (t-1129). `key` is optional, the device's P-256 public key as a raw X9.63 point in standard base64, to which `yardd` encrypts the thread's title, card id, the console's origin and the start of the message (app.md, Encrypted notifications); a malformed one is 400 `key`. `DELETE /api/push/subscriptions/{id}`. `POST /api/push/test`. `POST /api/push/settings`, `{"needs_you", "alerts", "replies"}`; a `permission` field from an older client is ignored (D-1184-1) |
| Requests | A client may send `X-Yard-Visible: <subscription id>` on a poll while it is in view; the deleted page did, and no client sends it now |
| Config | `[console] push_hosts`, `[console] push_contact`: kept settings |
| Store | `push_subscriptions` and the three switches (the old `permission` column is dropped by t-1185). A nullable `credential` references the registering passkey; NULL means a legacy registration of unknown passkey. Revoking a live passkey removes its registrations and every NULL registration, each with `push.removed`, in the revocation transaction; revoking a non-live passkey removes none (D-2602-3). Other passkeys' registrations stay. The key pair is a file, not a row |
| `yard push` | `rotate` |
| Events | `push.subscribed`, `push.removed`, `push.failed` (device, status) |
| `system` | `trouble[].kind` includes `push` |

## System

### The System panel

The "System at a glance" glyph beside Settings opens the System panel without changing the place, thread, scroll position or draft. From 900 points it is a popover anchored to the glyph; under 900 it is a sheet sliding up. Escape, a press outside, the glyph again or a downward swipe on the sheet closes it and returns focus to the glyph. Opening it moves focus into the panel.

In order it holds "System" and the capitalised state word, green for Running, warning for Paused and danger for Stalled; Needs attention rows only when present; Fuel; Machines; and "Open full page", which closes the panel and opens System. Fuel and Machines each have a full-width box with a one-point muted border, 10-point corners and 12-point side padding, even when empty. Their headings and Needs attention use body-medium base ink; System is one step larger. Needs attention shares the page's words, order and targets: a press closes the panel and opens its ticket, thread or tab, focusing what opened; a row without a target is plain text.

Fuel groups limits by service in the server's order, indenting each limit and its second line 12 points under the service heading. Each limit shows its name, percentage left and short time to reset (such as "6d", "3h" or "40m"), empty when unknown. The watch mark follows the name when it runs out before reset. A second line shows the rate as "<r>% a day" in quiet ink and, when it runs out first, ", runs out <day and part>" in watch ink; with no rate there is no second line. A screen reader hears the rate. An older console without service and limit fields shows `name` without groups or indentation. Machines lists each host by its display name, its mark and its lanes and builds in use and limit under "Lanes" and "Builds". A connected host has a good mark, or a watch mark and the screen-reader words "needs watching" when past a guard or serving none. A disconnected host has the bad mark and "Not connected" in place of figures. A zero limit with none in use reads "Off". The percent-left figure is green when it lasts, warning when it runs out above 10%, danger when it runs out at 10% or less or a known runway has 0% left, and base ink when unknown.

The panel shares the page's last successful `GET /api/system` read by origin, and draws it immediately on opening. It reads on opening only if there is no kept read or it is at least 60 seconds old, and while open reads again when the kept read reaches that age; it does not poll while closed. A read already out is allowed to finish after closing, and opening waits for it rather than starting another. Answers for an address no longer in use and answers older than the kept read are discarded. At 60 seconds old, or after a failed read, the figures say "as of <time>" beside the state word. A failed read retains the figures and offers Retry; with no kept read it says "Could not read System" with Retry. Loading appears only with no kept read and a read underway. New figures replace old ones without moving focus or scroll. "Open full page" is always there. It scrolls inside itself when tall or at the largest text size, keeping "Open full page" reachable. The keyboard reaches the glyph and every panel control, and a screen reader hears each line as one sentence, including the full service and limit name and the reset time in words.

### The full page

The look: `mocks/mac/mock-fuel.html`, with Fuel.

System answers three things in order: is anything wrong, what is it doing, what runs out first. Every line of the page starts at one left edge. From 900px it is a card beside the left column, at most 860px wide.

| Part | Rule |
|---|---|
| The head | "System", the state in one word, and a ⋯ menu that holds "Pause Yard…", with the Pause sheet. The word and the status sentence come from the same read |
| The head, block and tabs | Under the head, on every tab: the status block (the status sentence with Resume while paused, the vitals, and while `yardd` is not answering the "Start it on" line), then five tabs, "Overview", "Work", "Machines", "Fuel" and "Reports", drawn as the ticket page's ([The ticket page](#the-ticket-page)) and scrolling with the block as the ticket page's head does |
| The tabs | System opens on Overview when the app starts. The open tab is kept while the app runs: through leaving System and coming back. Work, Machines and Fuel show a count beside the name, the tickets, machines and subscriptions each lists; a zero is left off. Reports shows none. A row of tabs wider than the page scrolls sideways. A link to a section opens the tab that holds it |
| What each tab holds | Overview: Needs attention, then "At a glance" ([At a glance](#at-a-glance)), then "Version", the facts line (or "Version not known"). Work: Work, then "Phases" ([Phases](#phases)), then the "Rounds and waits" fold. Machines: Machines, then the "Check times by repo" fold. Fuel: Fuel. Reports: [Reports](#reports) |
| A tab with nothing | It says so in one line: "Nothing is running.", "Nothing is parked." or "Nothing waits for a lane." in Work, "No machines." in Machines, "Not known" in Fuel |
| The Pause sheet | Title "Pause Yard". The line "Nothing new starts; running jobs finish." One single-line field labelled "Why (optional)", 200 bytes at most; over the limit the line under it reads "At most 200 bytes" and Pause is off. Buttons "Cancel" and "Pause". The reason is optional, as `POST /api/actions/pause` and Resume's rule treat it. The console's Pause sheet and the app's are this one (D-304-1) |
| The status sentence | One sentence led by its status mark. Running with no trouble: "Yard is running." With trouble: "Yard is running, with <n> things to watch", and with one, a colon and that one's sentence. Paused: "Yard is paused: <who> paused it <why>. Nothing new starts; running jobs finish.", with Resume beside it; with no reason, "Yard is paused: <who> paused it. Nothing new starts; running jobs finish." Stalled (`stalled` is not null), with the bad mark, in place of the running sentence: with no tick running, "Yard has stopped starting work. Its last check for work finished <time>."; with one running, "Yard's last full check for work finished <time>. The one running now is at: <step>." `yardd` not answering wins, then paused (D-2603-2) |
| The vitals | One line under it, each a status mark and a few words: how long `yardd` has been up; main, "main green" or "main red in <repo>"; the backup's age, watch past 2 hours and bad past 3 or failed; "<n> machines connected", or "<k> of <n> machines connected" as bad, with "machine" instead of "machines" when <n> is 1; and, only when there is one, "<role> silent <time>" as watch. An item and its mark never part at a wrap |
| A silent role | A role is silent while a post it was sent has waited longer than `[console] silent_minutes` (an operating setting, 10 to 1440, default 120, one limit for every role) and the role has written no post in any topic and run no command over the socket since it was sent. A later post or command clears every owed post older than it, whether or not it answers that post (t-832). Posts are ordered by id; a command is stamped to the millisecond only, so one in the same millisecond as an owed post does not clear it (D-832-2). A role sent nothing is idle and never silent. The time shown is the oldest such post's age |
| The facts line | Quiet: "<version>, deployed <time>, <size>": the version, when it was deployed, and the database's size. It names no one as the deployer |
| Trouble | A red main, by repo. A job running longer than `console.stuck_minutes`, by ticket. A host that is not connected. A host past its disk or memory guard. A backup that failed or is over 3 hours old. A nightly push that failed at a destination, until a push there works, or with no push that worked at any destination in 25 hours (`trouble[]` kinds `backup_push`, `{count, since}`, and `backup_push_stale`, `{since}`). Each `trouble[]` entry the read gives, and only `conditions[]` entries named `main:<repo>`, `host:<name>`, `host:<name>:disk` or `host:<name>:memory`; these join an existing row about the same trouble or make their own. Other conditions, including unknown names, are handled by roles and do not count here or in the status sentence. A trouble sentence links to its ticket or thread when it has one |
| Needs attention | A card of rows, worst first: each trouble and at most one row for why no new work starts. While `draining` is true that row is "Deploying: waiting for <n> jobs to finish" ("1 job"), <n> being `draining.jobs` and not the hosts' `jobs_busy`, which leaves out checks and a review worker's jobs, or "Deploying" alone with none, whatever the limits; it has no second line, and stays until the deploy leaves its drain step. Otherwise, when every connected machine's lane limit is 0, it is "No new work is starting: every machine's lane limit is 0", with "<n> lanes still finishing" ("1 lane") under it while any are in use on them; when only every connected machine's job limit is 0, it says "job limit" and "<n> jobs still finishing". A machine with no job cap has no job limit of 0. It opens the Machines tab. A row holds its mark, what is wrong, and, where there is one, a line of what is being done or what it holds up, and opens its ticket, thread or tab: a row about a machine opens Machines. Full lanes and subscriptions that run out early add no row; Fuel, its panel block and At a glance still show runway. Any place that names a limit outside its service's group names it in full, "<service> <limit>"; a server without `service` and `limit` gives `name`. With none: "Nothing needs attention." Nothing here reaches Inbox |
| Machines | One block per host, in one column: its name and whether it is connected, then a line each for Lanes, Builds, Jobs, Disk, Memory, Worker when it is drawn (D-1542-1), and Roles (app.md, Role machines). Lanes, Builds and Jobs are a filled dot for each one in use, above the limit too, then a ring for each free slot, with no figures: the dots are the count. A limit of 0 with nothing in use reads "Off". The line's accessible name and tooltip give them, "<u> lanes in use, limit <c>, <n> tickets waiting". While `hosts[].lanes_at_merge` is above 0, "<n> waiting to merge" stands under the Lanes dots, in the quiet colour; those tickets hold no dot. Filled dots are the good colour, full or not: full lanes are what a busy yard looks like. They turn the watch colour only while tickets wait for that resource, with "+<n> waiting" after them. Disk and Memory are a status mark and "<n> GB free": bad past the host's floor (`hosts[].past`), watch within twice it. The Worker line is drawn only when the worker's version differs from `yardd`'s or it has trouble: `hosts[].worker_token` is not null (identities.md (A worker's token on its link)), `hosts[].serves_none` is not null, or `worker.refused` is not null. It is then the worker's version and thread count, under them the token's line with the watch mark, or the bad mark once expired, and `serves_none`'s and `refused`'s words with the bad mark. With the line not drawn, neither the version nor the thread count is shown |
| Machines at every width | One column at every width. In a block the label sits in a fixed-width column on the left. The value sits to its right, and its dots wrap within it. "+<n> waiting" sits in a fixed-width column at the row's right, kept empty while nothing waits, so its coming and going moves nothing: no row wraps into another and no row changes height. Nothing scrolls sideways |
| Check times by repo | One fold under the blocks, "Check times by repo". It starts closed when the app starts, and is then kept as the open tab is. Open, it holds one row per entry of `repo_hosts[]`: "<repo> on <host>", then "check <median> / <p90> min" and "slot wait <median> / <p90> min", leaving out a pair that is null. A row opens to every field of its entry as a label and a value, one per line, at both widths: repo, machine, checks per ticket, check, base run, slots busy, slot wait, peak memory, slot directories, job builds, stale-cache passes, worktree builds, test memory and test disk. A pair reads "median / p90" (checks per ticket "mean / p90"; peak memory, worktree builds, test memory and test disk "median / most"), with its unit in the label (min, GB, %). A field with no data shows "–". With no entry the fold shows one line: "No checks in the last 7 days". Nothing scrolls sideways (D-1542-1) |
| A machine not connected | Its block holds one line: the bad mark, its name and "not connected since <time>". Under it, only the Worker line, when the rule above draws it, from the last the worker sent. The vitals count it, and Needs attention has a row for it saying what its lanes hold up |
| Work | A heading with "<n> running, <m> parked, <k> waiting" and a switch between the three lists, Running first. A row is two lines: the ticket's id, its title and a time (for Running the time so far, for Parked the park's age, for Waiting how long it has waited, where the read gives it), then on a second, quieter line, for Running the step and the host; for Parked the cause and the role; for Waiting why it has not started. Parked is newest first. Waiting is every ready ticket that has no lane. Above the lists, when `ready_any_lane` is positive, plain quiet text says "<n> ready and waiting for any lane.", once across all machines, never as Needs attention. A row opens the ticket |
| Fuel | A heading with "<k> of <n> run out before their reset". The rows of one service stand indented 12 points under its name as a heading, without moving the right edge. One row per limit, stacked the same at every width: the limit's name alone and "resets <day>"; under them the runway; under that "<n>% left", the rate "<r>% a day" when known, and the outcome. A row stops at the page's 860px column, so the bar is not stretched across a wide window (D-1542-1). Rows keep the server's order (`quota[]`). A screen reader hears each row under the limit's full name, "<service> <limit>", and its rate when known. A server without `service` and `limit` is drawn with no headings, each row named by `name`. No tooltip or screen reader words hold a raw id or key when the names are there |
| The runway | A bar of how much is left: "<n>% left" fills <n>% of it over the empty track, so 0% has no fill, 100% fills it and 1% still shows. The fill and percent-left figure are green when it lasts, warning when it runs out above 10%, and danger when it runs out at 10% or less or a known runway has 0% left. With an unknown runway the figure stays base ink and the fill stays faint. The outcome reads "lasts, <n>% to spare" when it lasts; when it runs out first it reads "runs out <day and part of day>, <n> days early" in watch ink after the watch mark, so colour is not the only sign. With too few readings the fill is in a neutral colour and the row has no outcome. The row's tooltip gives the burn rate |
| `yardd` not answering | When a read fails, the page keeps its last read without a warning until three consecutive reads fail, including a 503 busy or a pull to refresh. It retries after one second, then two, then on the page's schedule; any read that lands resets the count. Once `yardd` answers again, the page clears the down and last-known marks and draws the new read, including changes made while it was stopped. With no read landed yet, it shows Loading until the third failure, then "Could not read System". After the third failure the sentence is bad: "yardd is not answering since <time of the first failed read>. Nothing is running." The vitals become "Last known at <time>" and the last readings with the last-known mark, in the quiet colour, without the uptime or a silent role: the page does not claim what it cannot know. Under them: "Start it on <host> with `<command>`. The <n> running jobs pick up where they left off.", <n> the job slots in use across the last read's hosts (`hosts[].jobs_busy`), not its `running[]` rows, which are tickets; with none in use the sentence ends after the command; the command from `[console] start_command` (a kept setting; with none the line names no command). The block is drawn so on every tab. Needs attention is not drawn, and "At a glance", dimmed, and "Version" each say "as of <time>". Machines, Work and Fuel keep their last values, dimmed, each summary ending "as of <time>" |
| Not here | Passkeys, backups, recorded answers, settings, restart and stop. They are in Settings. A failed backup is still a trouble sentence |

### At a glance

Overview's one line each for Work, Machines and Fuel, saying how each stands (D-1498-1, D-1543-1). A row is the tab's name over its line, and a press opens the tab. It is drawn whatever Needs attention holds.

| Line | Rule |
|---|---|
| Work | "<n> running, <m> parked, <k> waiting", as Work's heading |
| Machines | The lanes in use, then one thing about the machines: "22 of 22 lanes in use" and "disks and memory fine". With no machine, "No machines." |
| Lanes | Both figures add up connected machines only, since a machine that isn't connected can take no work and its old readings are not used. With none connected the lanes part is left out. The Machines tab keeps its own figures |
| Not connected | Comes before any disk or memory trouble: "<machine> isn't connected", the first by name. Its old readings are not used |
| Disk and memory | Only a machine past a limit, or near one as its block marks it, counts: no other limit is made. The worst is said, "<machine>: <n> GB disk free" or "<machine>: <n> GB memory free": past before near; then disk before memory, since a full disk stops work; then the least left as a share of that limit; then the machine's name |
| More than one | ", and 1 more" or ", and <n> more" counts the other machines in trouble, not connected or past or near a limit. A machine is counted once |
| A missing reading | A connected machine missing either reading is never called fine. If the reading it has is past or near its limit, it is in trouble by that reading. Otherwise, with no trouble elsewhere, the line says "no reading from <machine>": the first by name, then ", and <n> more" for the others missing one |
| Colour | The one the machine's block uses for that state: the bad or watch mark for a disk or memory, the bad mark and the bad ink for not connected, the faint ink for no reading |
| Fuel | A subscription runs out when Fuel's heading counts it: "1 of 4 runs out before its reset" or "2 of 4 run out before their reset", with the watch mark and ink its rows use. One is unknown when it has no projection at reset (`at_reset` null: too few readings, or no reset), and "All" is never said over one. With none running out: "no estimate for 1 of 4" while any is unknown, else "All 4 last until they reset", or with one subscription "Lasts until it resets". With some running out, the unknown ones are not said: the tab shows them. With no subscription, "Not known" |

### Phases

A section of the Work tab headed "Phases", for all repos together: where tickets pile up (t-2911). One line each for "Lane or next job", "Writing and fixing", "Review", "Checks", "GitHub tests" and "Waiting to merge": the tickets in it now and "<m> waiting", followed with any waiting by ", median <time>, longest <time>". Under them "<n> stopped". A server without `phases` draws no section. It reads and shows; it limits nothing.

| Item | Rule |
|---|---|
| Which tickets | Every open ticket the claim step has taken and that has not merged. A ticket never claimed is in no count, and neither is a closed one |
| Stopped | One whose last record is a park or a spend stop. It is counted in `stopped` and in no phase |
| Lane or next job | Its open wait's reason keeps its next job from starting: `lane_cap`, `outranked`, `repo_lanes`, `open_prs`, `job_cap`, `memory`, `disk`, `cpu`, `host`, `no_tools`, `paused`, `sweep`, `spend`, `backoff`, `no_model` or `dispatch_stopped` (worker.md 6b) |
| Waiting on CI | A ticket whose open wait is `ci` or `ci_queued` is in GitHub tests, whatever its derived step: the events alone do not show that CI is still running |
| The other five | Any other ticket is where its step is, derived as the ticket list derives it, with no PR read. Writing and fixing: questions, diagnose, plan, plan verify, build, fix, merge main. Review: review, verify. Checks: check, command, so the build-slot queue of a check is here, and that of a build or fix under writing. GitHub tests: push, open PR, wait CI, rerun CI. Waiting to merge: merge, after merge. Where a pipeline runs checks beside reviews, the ticket is at the first of them with no result |
| Waiting | The ticket has an open `ticket_waits` row. A ticket with a model job running has none |
| The read | The same one pass over the open tickets' histories as `merging`, and the open waits read once for the host counts: no closed ticket's history, and nothing read twice for this |

### Rounds and waits

The rounds report ([GET /api/rounds](#get-apirounds)) is folded under one row at the end of the Work tab, "Rounds and waits" (D-1498-1, D-1541-1). It is drawn whatever Running, Parked or Waiting switch is on, also when that list is empty, and is not in the tab's count.

| Item | Rule |
|---|---|
| Opening | A press opens the report in place, as it is, with its period. The fold starts closed when the app starts, and is then kept as the open tab is. A link to the report opens Work with the fold open |
| Reading | The report is read when the fold is opened, and again with each refresh of the page while the fold is open and Work is the open tab. Closed, or with another tab open, it is not read. Opening it again shows the last report at once and reads anew |
| Loading and failing | With no report yet the fold says "Loading", and after a failed read "Could not read the rounds report" with "Try again". A failed re-read keeps the last report, each section saying "as of <time>" |

### Fuel

Quota is the fuel yard burns to do work; spend is what work cost, in dollars, and the two are reported apart. Yard checks fuel before it starts work; the gauge informs and asks nothing, and nothing about fuel reaches Needs you.

| Item | Rule |
|---|---|
| Readings | `yardd` records a reading per subscription from the quota source (models.md section 2) at most every 15 minutes in `quota_history` (`provider`, `quota_key`, `at`, `percent_left`, `resets_at`), kept 30 days. It is a table of its own because `quota_readings` holds each provider's current reading, which picks read and each feed read replaces. A provider's own reading (its tightest limit) is not recorded: the limit it follows can change between reads |
| The burn rate | Over the readings of the last 24 hours, in order: the sum of each drop from one reading to the next, where a rise (a reset) counts as zero, divided by the hours the readings span and multiplied by 24. Projected at reset: `percent_left` minus the rate times the days to `resets_at`. Below zero, it runs out in `percent_left` divided by the rate, in days |
| Too few readings | With fewer than two readings in the window the row shows its bar and "<n>% left" alone: no rate, no outcome, and the row is not counted as running out |
| What the app derives | The heading's count is the rows whose `runs_out_at` is set. Fuel's warning bar and Overview use this same service projection, not a recalculation from the burn rate rounded for display. "lasts, <n>% to spare" is `at_reset`. "<n> days early" is `resets_at` minus `runs_out_at`, rounded down to whole days, and "less than a day early" below one. The panel and Fuel tab show `rate_per_day` to one decimal with a trailing ".0" dropped, as "<r>% a day"; the tooltip stays. `reset` stays for the frozen page; the app formats `resets_at` itself |

### The read

`GET /api/system` (fields under "Read endpoints") also gives:

| Field | Rule |
|---|---|
| `running[]` | `{ticket, title, group, step, host, since}`, one per ticket with a job running or a lane held and not parked |
| `roles_running[]` | `{role, topic, title, since, machines}` |
| `version` | The running version |
| `up_since` | This run's `started_at` |
| `deployed` | `{at}`, the `started_at` of the earliest run with the running version, which `yardd_runs` (worker.md 6b) records as `version` when a run starts |
| `db_bytes` | The database's size |
| `silent` | `[{role, since}]` |
| `start_command` | Null with none set |
| On each of `hosts[]` | `connected`, `since` (when it connected, or when it went away), `jobs` (its job slots), `jobs_busy`, `waiting: {lanes, builds, jobs}` (distinct tickets whose open `ticket_waits` row names the host with reason `lane_cap`, `build_slot` or `job_cap`; a row with no host counts on none) and `worker: {version, build, protocol, refused, threads}` (for a host not connected, the last it sent, null if never) |
| `ready_any_lane` | Additive integer: distinct unplaced tickets with an open capacity wait (`lane_cap`, `job_cap` or `outranked`) and no host, ready for any lane. Old closed rows are not rewritten. A new unplaced capacity wait names a host only for a host-marked ticket or when exactly one configured host passes `serves()`, the repo's kind rule and `mark_bars()`; full lanes do not restrict eligibility. Placed waits are unchanged. Older servers omit it, read as zero. |
| On each of `waiting[]` | `why`: the ticket's open `ticket_waits` row, `{reason, host, cause, detail, since}`, which the page words from worker.md 6b's reasons, null before its first tick ("Not looked at yet") |

`waiting[]`, `passkeys[]`, `backup` and `recorded_answers[]` stay in the read. There is no `merged_today` and no `quota_warn_pct`.

A ticket's group, as `running[].group` and the ticket read's `work_group` give it: the words of its title before its number, when the title reads `<words> <n>: <rest>`; otherwise its repo.

## Settings

Settings holds what is administration: passkeys, backups, recorded answers, settings and the stopping controls. From 900px it is reached from the gear at the foot of the left column; under 900px from a gear at the top right of home, named "Settings". The route is `#settings`. The page binds no key for it: a browser keeps Command-comma for itself. The app's menu holds "Settings…" on Command-comma (app.md).

In the app each row but "Theme" and "Text size" opens a screen of its own. Models and Limits and timeouts show each operating setting as a row: a setting whose `input` is `int`, `bytes`, `model`, or `role` without `many` is edited on that row (see "Changing an operating setting"), and every other setting's row opens a screen of its own. Model values use the choices' display names in order, joined by ", then "; an unknown model keeps its name. Roles use display names, kinds a comma-separated list, bytes their size and numbers their unit. A default line appears only when the value differs from the default or was set, with the setter and reason when present. Models names steps by their word, groups tiers under the step, and names roles by their display names. Limits groups keys by the part before their last dot, using the last part as the row name; keys without a dot go last under "Other". Each row's accessibility label is its full key. The groups stand in the order of the table.

In the app each group is a section at every width: its heading in the base text colour at medium weight, above one rounded, bordered box of its rows with a hairline between rows. From 900 points the content of Settings, and of every screen opened from it, is one column centred in its pane, at most 680 points wide at 100% text; the maximum grows with the text size. A narrower card fills it. The scroll bar stays at the pane's edge, the header row is unchanged and the foot lines up with the column. While the reads are out, "What you see" is already in place at the top and "Reading" stands below it; a failed read keeps its line inside its own section.

| Group | Rows |
|---|---|
| What you see | In the app, "Theme": "System", "Light" or "Dark", chosen on the row (app.md, Theme). "Text size": changed on the row (app.md, Text size). "Notifications": the notification sheet. "Hidden channels": the list of hidden channels by latest post, each opening its channel, or "No hidden channels" (a list still being read says "Loading", and one that cannot be read says "Could not read it", never "No hidden channels"); it also stays reachable at the foot of Channels. "Your picture": the picture sheet |
| How Yard runs | "Models", "Limits and timeouts": the operating settings (settings.md), each with its value, its default, who set it and why. "Files": space used of `files_max_total_bytes`, read as "<used> of <limit> used", the kinds and the script hosts. |
| The record | "Answers recorded for you": the list, with "Not what I said". A keep-list answer only its recorder acts on holds at once and is here, never on a confirm card. "Backups": the last one, the nightly one, and where they go. The nightly line reads "Nightly push <time>" when the latest push worked, "Nightly push failed, last worked <time>" when it failed (`<time>` is `nightly_at`), "Nightly push failed, none has worked" when it failed and `nightly_at` is null, and "No nightly push yet" when `nightly_ok` is null; a failed push is drawn as bad. The Backups row on the list reads "Last <time>" of the newest copy ("None yet" with none), and "Last <time> · nightly push failed", drawn as bad, while the latest push failed. A stale or missing copy is not marked here: home raises it as trouble |
| Your devices (the app's name for this group) | One row per passkey: its label and when it was last used. "Add a device", the "Add another passkey" flow in the app: it opens the "Enrol with a code" sheet (`app.md`, Sign-in), and the list is read again once the passkey is added. Designed and not built: it asks for the passkey and shows a QR code for the new device instead (`app.md`, Add a device). A passkey's screen renames it and removes it; the last one cannot be removed. A kind that is `unknown` is not drawn |
| Stopping things | "Restart a role", "Stop a lane", "Restart the workers", each with its sheet. The last two are drawn in red |
| Foot | The version of `yardd` and the console's address |

| Item | Rule |
|---|---|
| Changing an operating setting | The owner may set any operating setting from its row, or from the screen its row opens, within the bound settings.md gives, with a reason. It is `yard set` by `owner`, and the value is held as one admin set: a role cannot change it. "Use the default" clears it, and a role may set it again. The rules that let a role move a value one way only do not bind the owner, as they do not bind admin. A role's refused `yard set` names who holds the value and since when ("set by owner at <time>"), and `yard settings` and the row show the same. In the app, a row that is edited in place sends nothing when its value changes: it opens to show the bound's words, the required "why" field, Set, Cancel and, when the setting is set, "Use the default". A press on the name opens it with no change, and it still needs a reason. Set sends the write; Cancel puts the value back. One row is open at a time: changing another while one has an unsent change leaves the first as it is and says "Set or cancel the change above first" ("below" when it is below). A refusal shows on the row in the console's words and keeps what was typed, a read that lands does not overwrite an unsent change, and leaving the page drops it. The screens list rows open have no Cancel: Back drops the change |
| How a value is edited | Each operating setting is edited, on its row or on its screen, with the control its `input` names (`GET /api/settings`), never a free text field. `int`: a number with its unit beside it and a stepper, held within `min` and `max`; the keyboard on iPhone is the number pad. With `off`, 0 is also held and the stepper goes from `min` down to 0 (off) and from 0 up to `min`. `bytes`: a number and a unit menu (KB, MB, GB), held within `min` and `max`. `models`: the list in order, each row a model's `display` with a handle to move it and a control to remove it, and "Add a model" opening a menu of `choices` not already in the list; with `family`, a removal or an addition that would leave the config without a reviewer family outside the authors' is not offered (under `[models] review_family = "prefer_different"` no input has `family`, so every edit config load accepts is offered). `model`: a menu of `choices` with "None" first; a value the menu cannot show (a fallback list of several, or tiers) is kept as it is until the owner picks a model or None. `role`: a menu of `choices`; with `many`, each choice is a switch, in the order picked, the first takes the alert and the rest get copies, and at least one stays on; a list read from the file is kept as it is until the owner changes it. `kinds`: one switch per kind in `choices`, at least one on. A tiered step has no row of its own: each tier (`models.<step>.small`, `.normal`, `.deep`) is a row, grouped under the step's name. On a row the control is at the row's side, or wraps under the name where it does not fit. The bound's words are under the control, on a row once it is opened. A value the control cannot reach is not offered, so a refusal for the bound never happens from the app |
| A kept setting | Shown with its value and the line "Changed in the config file". Never a secret: a key file's path and a token are not in the read |
| An empty group | A row with nothing to show says so on the row ("None in 30 days") and still opens |

| Where | Rule |
|---|---|
| `GET /api/settings` | `operating[]`: `{key, value, default, bound, input, set_by, why, at, ignored}`, where `input` is how the value is edited: `{"kind": "int", "min", "max", "unit"}` with `unit` one of `count`, `seconds`, `minutes`, `hours`, `days` or `percent` and `max` null when unbounded, and `"off": true` when 0 is also allowed, to turn the setting off; `{"kind": "bytes", "min", "max"}`, where for `console.file_max_bytes` `max` is the lower of 100 MiB and `files_max_total_bytes` in force, and for `console.files_max_total_bytes` `min` is the larger of 1 KiB and `file_max_bytes` in force; `{"kind": "models", "choices": [{name, display, family}], "family"}`, the file's pool, with `family` for `models.build`, `.fix`, `.review`, `.behaviour` and `.verify`, left out under `[models] review_family = "prefer_different"` (models.md section 1): `{"as": "author", "authors": [family], "reviews": [[family]]}` for a build or fix list, the families of the author lists the key leaves as they are and of each review, behaviour and verify list, each of which needs a family outside the authors' once the edit is in; `{"as": "reviewer", "authors": [family]}` for a review, behaviour or verify list, the families of every author list, of which it needs one outside; `{"kind": "model", "choices": [{name, display, family}]}`, one model from the pool or none, for `roles.<name>.model`; `{"kind": "role", "choices": [name]}`, the configured roles, for `console.yardd_replies_to`, and for `alerts.*` with `"many": true`, where the value may be a list of roles; `{"kind": "kinds", "choices": [kind]}`; `input` is null for `repos.<name>.share_milestones`, a list of milestone names, and for `repos.<name>.pr_title` and `repos.<name>.commit_message`, subject templates, which `yard set` alone changes; `kept[]`: `{key, value}` for the kept settings the rows name, exactly `console.file_script_hosts`, `console.push_hosts` and `service.backup_dir` as `{host, directory}`; `files`: `{used_bytes}`, the bytes `files/` holds now, by the same count the upload check uses. With no `[console]` table, `operating[]` still lists `console.file_max_bytes`, `console.files_max_total_bytes` and `console.file_kinds` with their built-in defaults as both `value` and `default`, the ones the upload check uses (D-583-1); `yard set` refuses them until the table is there. No secret is in it |
| `POST /api/settings` | A session write: `{"key", "value", "why"}`, or `{"key", "clear": true, "why"}`. `why` is required in both, as `yard set` requires it. Refused as `yard set` refuses, with the same words |
| `POST /api/passkeys/{id}` | A session write: `{"label"}` renames; `{"remove": true}` removes, refused for the last one |
| `POST /api/passkeys/codes` | Not built. Issues a one-time code for a new device; always with a fresh passkey assertion (Passkey, A code for another device) |

### A role's sheet

Opened from the name atop the role's Direct page (D-1426-1) or a role's row in a thread's subscriber list, and from nowhere else. It shows what `GET /api/roles/{name}` returns, and nothing on it is editable: the owner changes a lesson or a commitment only by a note to the role (roles.md, "What the owner sees"). A head, Now, "Waiting on" and four tabs, in this order (D-584-1, t-1425):

| Opening and closing | Rule |
|---|---|
| The button | The pill at the top of the Direct page, holding the role's name and its thread count, is one button. It carries no picture: the sheet shows that |
| From 900px | The sheet opens in the right pane, where a thread goes, under an "About" bar with a close button. The conversation stays in view and usable, and the name shows pressed. Unlike a thread, the sheet never covers the conversation here: where a thread would not fit beside it ([A narrow window](#the-macs-shell)), the conversation keeps 320px, the sheet takes what is left, less than a thread's 460px, and the boundary between them does not drag. The name again, Escape or the close button shuts it |
| A thread | A thread whose home is this Direct page goes over the sheet, and closing it brings the sheet back. A thread that lives in a channel opens in that channel |
| From a thread | From 900px the sheet takes the thread's place and size in the right pane, under its About bar, without changing the main column. Close, Escape and Back return to the thread with its scroll and draft. Below 900px it is a screen over the thread, with Back to the thread. A sheet already under that thread does not leave a second copy on the stack. Moving to another place closes a sheet opened from a thread; the place keeps its thread, not the sheet |
| Leaving the page | The page keeps its open sheet for the session, on the same tab, as a place keeps its thread (app.md, On the Mac) |
| Under 900px | The sheet is a screen of its own, with Back to the conversation where it was left. A thread opened from it is pushed over it, and going back shows the sheet |

| Part | What it shows |
|---|---|
| Head | The role's picture or mark, its name, and its state in words. `working`: "Working for <time>" from the earliest `started_at` in `running` ("Working" with none). `idle`: "Idle since <time>" from `idle_since`, or "Idle" when it is null. `stuck`, by `cause`: "Stuck: its last job failed" (`failed`), "Stuck: its last job ran out of time" (`timeout`), "Stuck: a job has waited over 10 minutes" (`waited`), and "Stuck" for any other. No `state`: no words |
| Now | One line per entry of `running`, its `subject`, the oldest first. With none running, `doing` and "since <how long ago>", or "Nothing running" when the role set no line. Then "<n> queued" when `queued` is over 0 |
| Waiting on | One line per entry of `waiting`; the part is left out when there is none |
| Tabs | Today, Threads, To do and Lessons, each with its count; the sheet opens on Today |

| Tab | What it shows | Count | A closed row's mark | With nothing |
|---|---|---|---|---|
| Today | Today's decision and alert posts, newest first. Opening a decision adds its id, and "ratified by <role>" when ratified | the posts | the time and "Alert" or "Decision" | "No decisions or alerts today" |
| Threads | `GET /api/topics?state=any&role=<name>`, newest last post first, each with that post's time and opening its thread. "Show older" reads the next page (`before=next_before`) while there is one. Refresh reads the first page and then the pages already opened from the new cursors, removing threads no longer on the list and using the last new cursor for "Show older"; if a read fails, the last list stays | `total` | (a row is its title and time) | "No threads with you" |
| To do | The commitments, as trigger and text, then the repo decisions. Opening a repeating commitment adds its fire count and tokens, and a repo decision its repo and doc | both together | "fired <how long ago>" for a fired commitment, "lapsed" for a lapsed decision | "Nothing to do" |
| Lessons | "<n> changed this week" (`lessons_changed_7d`), then the lessons, newest first. Opening one adds its scopes | the lessons | the kind | "No lessons yet" |

| Item | Rule |
|---|---|
| A closed row | In Today, To do and Lessons, the first line of its words and its one mark. A press opens the whole text and what the tab adds; a second press closes it |
| The head's time | One unit, rounded down: "under a minute", "4 min", "2 h", "3 d" (D-1425-1). A screen reader says the words in full ("2 hours") |
| Idle since | The time of day when it is today, else the day and time |
| A time | "since" under Now and "fired" read as how long ago, never as a date: "just now" under a minute, then whole minutes, hours and days ("2 hours ago", "1 day ago") (D-584-1). A time of today's post is the time of day; a thread's is as "Times" says |
| The tabs | On one line at any width, count and text size, scrolling sideways when they do not fit |
| A read that fails | The sheet: "Could not read it". The threads alone: Threads has no count and reads "Could not read it", and the rest shows. An older page: "Could not read older threads", and "Show older" stays |

## Reports

The look: `mocks/mac/mock-reports.html`.

Reports is System's fifth tab, under System's head and status block, with no page or row of its own in the left column or on Home (t-1759). A last place kept as Reports opens System on this tab. The tab reads only while it is the open one, and a read that fails leaves the head and the other tabs as they are.

The tab holds "The week". While at least one standing report is written, they are listed above it under "Standing", one row per repo, and "The week" is then headed by name. A row opens its report: pushed on iPhone, beside System where the window is wide enough. A report is at most 760px wide.

### The week

| Item | Rule |
|---|---|
| Range | This week, 30 days, 90 days |
| The sentences | Up to four, as System opens: merged against filed and what that did to the open list; the median and one-in-ten time from filed to merged; parks, parks per merge and the two largest causes; spend in dollars, saying how many jobs have no cost recorded when any lack one |
| Charts | Labels use the chart's actual card width, including after the sidebar is resized with no standing report open. One per question, a bar per day: merged and filed side by side; parks stacked by cause, the four largest named and the rest as Other; spend in dollars. Each has a legend when it has two or more series, This week: a value on each bar's total, always. With 30 and 90 days: a value on the highest bar and on the latest day only, and every day's numbers in the hover (on iPhone, press and hold), and as one VoiceOver element per day (app.md, Reports in the app) |
| Findings | Review findings by cause over the range, as one line of counts |
| Spend | Dollars from the recorded cost of jobs and of activations, which are absolute. Quota is not here; it is fuel, in System. An activation whose cost is its session's running total (`cost_per_session`), resumed from an earlier run, adds what the total grew by since the last earlier run that recorded one |
| Repository choice | At the top, when at least two repos are configured, a switch offers All repos followed by each configured repo; it opens on All repos and is not remembered. Choosing a repo reads the current range again; changing range keeps the choice and stale answers are dropped. An open report of another repo closes. An answer without `repos`, or with fewer than two, draws no switch |
| Spend chart | Stacked by day from bottom to top in kind order, with a legend and six theme colours. Each bar's value is its total; the hover or hold box and VoiceOver name every nonzero kind with its dollars. Under the chart, nonzero kinds have a swatch, name, dollars and whole-percent share, largest first, ties in kind order. On All repos only, a nonzero amount not tied to a repo is a separate line. An answer without `spend_by_kind` draws the original one-series chart without kind lines; an absent `not_tied_usd` draws no line |
| Kinds of work | Five, in this order: Build (`build`), Fix (`fix`), Review (`review`, `review-behaviour`, `verify`), Prepare (`questions`, `diagnose`, `plan`, `plan-verify`), Roles (activations and `helper` jobs). A kind none of them takes is Other, so the parts add up to the total |
| Spend's repo | A job's is its ticket's. A `helper` job, which has no ticket, takes the repo its row names (`slot_repo`, or `repo` in its `edit` JSON), else its `parent` activation's repo, else none, as one a `caller` started (D-1756-1); it is in Roles in every case. An activation's is its ticket's, else the one repo whose `[repos.<name>] role` is its role, else none when the role runs none or several. A repo the config no longer names counts as none. Spend with no repo is in all repos only, and is given as `not_tied_usd`, shown as "Not tied to a repo", so the repos and that amount add up to the total |
| Written reports with one repo | With one repo chosen, the page lists only that repo's written report, and nothing when it has none. The app filters the list: `GET /api/reports/standing` does not change (D-1756-1) |
| The read | `GET /api/reports?range=week|30d|90d` gives `{range, repos: [<owner/name>], days: [{day, merged, filed, parks: {<cause>: n}, spend_usd, spend_by_kind: {build, fix, review, prepare, roles, other}}], lead_time: {median_hours, p90_hours}, findings: {<cause>: n}, jobs_without_cost, not_tied_usd}`, days in the owner's time zone. `repos` lists all configured repositories in name order, unchanged by the choice. `not_tied_usd` is over the whole range, and 0 with a repo. An optional `repo=<owner>/<name>` narrows every figure to that repo. Another range, or none, or a repo the config does not name, is a 400 |
| The days | `week` is the last 7 calendar days in the owner's time zone, today included; `30d` and `90d` are 30 and 90 days the same way (D-1591-1). Every day has an entry, oldest first, with zeros and an empty `parks` when nothing happened. A day runs midnight to midnight, so a day the clocks change is 23 or 25 hours |
| What is counted | Every repo yard serves, or the one `repo` names. A ticket counts in `filed` the day it was filed and in `merged` the day of its first `merge.done`. A park counts the day it began, under its reason. `spend_usd` and `jobs_without_cost` take a job or an activation the day it ended; a check, which runs no model, and a job or activation that never started are not ones without a cost. `findings` counts every finding of a review in the range, whatever became of it |
| Lead time | Hours from filed to merged over the tickets merged in the range, the median and 90th percentile by nearest rank; both null when none merged |

### Standing reports

Yard can count; it cannot say which count matters this week or what is being done about it. So a repo's health is reported by the role that owns it.

| Item | Rule |
|---|---|
| Who writes it | The role that owns the repo's health: `[repos."<owner>/<name>".report] owner = "<role>"` and `title = "<name on the page>"`, kept settings; a role that is not configured is refused at load. Yard does not write it. A figure may come from `yard query`, and the judgement is the role's |
| Its form | A byline, "Written by <role>, <time>". A verdict: the status mark with "On track", "At risk" or "Off track", and one sentence. Optionally the path: the stages toward the goal, the current one marked. Then findings, then folded detail |
| A finding | One line that can be read without opening it: its status mark; the claim; at the right a figure, with a small line of its history when one is given; and under the claim "Doing: <what>", with the tickets linked, or "Nothing to change." Opened, it holds the reasoning in Markdown, ending with what would change the judgement, and its evidence |
| Folded detail | Named sections, each a row with its name and a one-line summary, that open to Markdown: tables of every number the findings rest on |
| An old report | A standing report written more than 24 hours ago carries the watch mark in the list and "written <n> days ago" in its byline |
| The write | `yard report write --repo <owner>/<name> --file <json> --from <role>`, from that repo's report owner or admin; anyone else is refused, "only <role> writes <title>'s report". The file is `{verdict: {state, line}, path: [{name, note, here}], findings: [{state, claim, doing, figure: {value, unit, series}, body}], detail: [{name, summary, body}]}` with `state` one of `good`, `watch`, `bad`; `path`, `figure` and `detail` are optional, and a file that breaks the shape is refused naming the field. Required, and refused by name when missing, null or of the wrong type: `verdict.state`, `verdict.line`, `findings` (may be `[]`); in each finding `state` and `claim`; `figure.value` when `figure` is given; `name` in each stage; `name`, `summary` and `body` in each detail section. Required text that is empty or only spaces is refused too. Optional: `path`, `detail`, a stage's `note` and `here`, a finding's `doing`, `figure` and `body`, a figure's `unit` and `series`; left out and null mean the same. An unknown field at any level is refused, naming it with its place, such as `findings[1].dong`, and the other refusals name the place the same way. A `doing` that is empty or only spaces is refused: leave it out when there is nothing to change. Each write is a new row in `reports` (`repo`, `by`, `at`, `body`), so two writes at once both stay, and the page shows the latest. A refused write stores nothing |
| The reads | `GET /api/reports/standing` gives `[{repo, title, by, at, state, line}]`, and with `?repo=` the latest report whole, `{repo, title, by, at, verdict, path, findings, detail}`, in the write's shape, with what the write left out filled in, since the app's shapes don't take null everywhere: `path`, `detail` and `series` are `[]`, `here` is false, `unit` and `body` are `""`, and `note`, `doing` and `figure` are null. `?repo=` is a 404 for a repo that names no report owner or has no report yet. `title` is the config's; `by` is who wrote that report, so after the owner setting changes the old report stays listed under the role that wrote it until the new owner writes |
| No report | The list leaves out a repo with no report, and the tab says nothing of standing reports for an empty list; a failed read is "Could not read it". A repo that names a report owner and has no report yet is one of those left out |
| Not here | What a report measures and when its owner writes it. Those are the owning role's, by its charter |

## Sessions

The session log (harness.md, section 3) keeps what each run of a session was told, what it wrote and the commands it ran. The console shows a ticket's runs on its page, one run on a page of its own, and a search over every run as a kind in the search panel. A run is reached from its ticket's page, and any run through search; a run found by search opens the same run page. A role's runs are not listed on its page: its activations already are, and search finds a role's run by its words.

These three reads want a reader, as every console read does (Passkey, Every read wants a reader): the owner's console session, a role's token, or a job's bearer token, which the readers of harness.md section 3 then apply. They are the only console reads a job's token reaches. Without one the answer is 401 `sign_in`, and the page offers Sign in in that place, never "Could not reach yardd". On a run page already drawn, a read that fails later (the session ended while the run was open) puts that notice above the events, which stay, and a good read clears it.

### GET /api/tickets/{id}/sessions

A ticket's runs, newest first. Fixture: `fixtures/tickets/*/sessions.json`. 401 with no reader; 403 for a reader the store refuses, such as a job of another ticket.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `ticket` | string | `t-<n>` | |
| `runs[].id` | integer | The run's number; its page is `#<view>/s/<id>` | session_runs.id |
| `runs[].job` | string | The job's key | session_runs.job |
| `runs[].session_id` | string or null | The harness's session id | session_runs.session_id |
| `runs[].ticket` | string or null | `t-<n>` | session_runs.ticket |
| `runs[].role` | string or null | The role, for an activation | session_runs.role |
| `runs[].kind` | string | The job's kind: `build`, `fix`, `review`, `activation`, `helper` and the rest | session_runs.kind |
| `runs[].side` | string or null | `author` or `review`, for a ticket's job | session_runs.side |
| `runs[].outside` | bool | Whether the ticket holds outside text | session_runs.outside |
| `runs[].harness`, `runs[].model` | string or null | Which harness ran it, on which model | session_runs |
| `runs[].started_at` | ms | When its first event was written | session_runs.started_at |
| `runs[].ended_at` | ms or null | When its `end` event was written; `null` while it runs | session_runs.ended_at |
| `runs[].removed` | integer | Secrets removed from its events | session_runs.removed |
| `runs[].events` | integer | Events stored | session_runs.events |
| `runs[].pruned_at` | ms or null | When its events were deleted by age (`[session_log] keep_days`); the row stays | session_runs.pruned_at |
| `runs[].host` | string or null | The host its job ran on; `null` for an activation or a helper with no host, and to a job's token | jobs.slot_host, jobs.host, else runs.host |
| `runs[].machines` | object | Selected/actual route, delivery and blocking state, as specified above; all machine metadata is null to a job's token, with empty deliveries | role placement reads, session reader |
| `runs[].machines.selected_host`, `runs[].machines.actual_host` | string or null | Selected and actual execution machines; both null to a job's token | immutable routes, session reader |
| `runs[].cost_usd` | number or null | What its job cost in USD, estimated or not; `null` until the job gives a cost, for an activation, and to a job's token | jobs.cost_usd |
| `runs[].outcome` | `done`, `failed`, `stopped` or null | How its job ended; `null` while the job runs and for an activation. A job that ended with a question or with findings is `done`: both are normal ends | jobs.state, jobs.reason |

On the ticket page, the Runs tab lists them, newest first, two lines each (D-1501-1). The first line is the kind, with "review" for a review-side run, and at its right end how long it took, or "Running" with the time so far. The second, quiet, is the host, the model, the cost and when it started, and says "Failed" or "Stopped" first when the job ended so. A value yard does not have is left out, never "unknown" or $0.00, and the second line wraps rather than drops anything. A row opens the run's page, which has the end time and the count of events. With no run the tab says "No sessions yet."

### GET /api/sessions/{run}/events

One run and its events, oldest first. Fixture: `fixtures/sessions/*/events.json`. `after=<n>` gives the events numbered above `n` only; the run is always given whole. 404 for no such run; 403 for a run the reader may not read.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `run` | object | The run, with the fields of `runs[]` above | session_runs |
| `run.machines` | object | As `runs[].machines`, including job-reader redaction | role placement reads, session reader |
| `run.machines.selected_host`, `run.machines.actual_host` | string or null | Route labels, both null to a job's token | immutable routes, session reader |
| `run.id`, `run.kind`, `run.started_at`, `run.events` | integer, string, ms, integer | As above | session_runs |
| `run.repo` | string or null | `<owner>/<name>` of the run's ticket, which a bare `PR #<n>` in its messages is of; `null` for a run with no ticket. A job's token gets it too: a job knows its ticket's repo (D-1570-1) | tickets.repo |
| `run.ended_at` | ms or null | `null` while it runs: the page reads again with `after` on each refresh | session_runs.ended_at |
| `events[].run` | integer | The run's number | session_events.run |
| `events[].n` | integer | Its number in the run, from 0 | session_events.n |
| `events[].at` | ms | When it was written | session_events.at |
| `events[].kind` | `told`, `said`, `tool`, `compacted`, `usage`, `call1_usage`, `permission`, `reviewer_usage`, `end` | harness.md section 3 | session_events.kind |
| `events[].text` | string | What the session was told, what it said, a tool's input, the reason of a `permission`, or the harness's own error or limit message at the end | session_events.text |
| `events[].meta` | object | The rest of the event: for a tool its `name`, `result` (its first lines), `failed` and `left_out` (bytes cut), and on Fiber its `action`; for `permission`, `action`, `decision`, `decided_by`, and `reviewer_model` and `stage` when the reviewer decided; for `reviewer_usage`, `generation`, `purpose`, `action`, `model`, the four token counts, `cost` and `subscription`; for `compacted`, `before` and `after`; for `usage`, the four token counts; for `call1_usage`, nullable `input`, `cache_read` and `cache_write`; for `end`, `status`, `ended`, `limit` and `retries`; and `removed`, the secrets removed from it, when any were. A job reading its own ticket's run gets a tool's `name` alone | session_events.meta |

The run's page has a header "Session <id>", then the totals, then one quiet line: its ticket's id as a link to the ticket at its Runs tab, or the role's name; its kind; its model and harness; when it started; "running" or when it ended; the count of events; and the count of secrets removed, when any were.

The totals come from the run and the events the page holds. A total that isn't known is left out, never shown as 0:

- How it ended and how long it took: `run.outcome` as "Done", "Failed" or "Stopped", the Runs tab's words, or "Running" and the time so far, brought up to date by each refresh. A run that ended with no outcome (an activation) has its time alone. The end event's status and limit are on its own line, not here (D-1570-1).
- Its cost, from `run.cost_usd`.
- The commands and how many failed: "24 commands, 2 failed", or "none failed". When any command does not say whether it failed, the number of commands is alone.
- The tokens, all four kinds of every `usage` event added up, and the share read from cache: cache read over input, cache read and cache write. With no input side there is no share. A kind that any `usage` event leaves out is not known, so a total or share that needs it is left out. `call1_usage` is the first call's part of `usage`, so it is not added, and `reviewer_usage` is the reviewer's part of it, so it is not added either.

Then its events in order, each with its time. `usage`, `call1_usage`, `permission` and `reviewer_usage` are not listed.

- Told: folded to one line, "Instructions" and their first words, for the first instructions and later ones alike. The line is a button, named by those words, with an open or closed state, and works from the keyboard. Open, the text whole is under it, drawn as a message is.
- Said: the message whole, with no name.
- Tool: a command, folded to one line that says what it did, and opening to what went in and then what came out. Commands with no other listed event between them are one group, folded to one line together (both below).
- Compacted: one quiet line, "Context compacted", with the sizes before and after when the harness gave them.
- End: "Ended", the status, the limit when one stopped it, the retries when there were any, and the harness's text, as plain text, when it isn't the last message again.

**Group.** Two or more consecutive commands make a group, folded at first to one line: the count, "<n> failed" in the danger colour when any did, and how long they took, as "3 commands", "1 failed", "4 min". Only a listed event ends a group: `usage`, `call1_usage`, `permission` and `reviewer_usage` between or after commands are inside it. A failed command is folded like the rest. A command with no other beside it is shown as the command itself, with no group line. Events keep the order of their numbers, whatever their times.

- Its time runs from its first command to the next listed event after it. With none after it, a running run shows the time so far, brought up to date by each refresh, and an ended run the time up to `ended_at`, usage events after its last command or not (D-1572-1). A time that isn't known is left out: a job that ended while its run has no `ended_at` gives none.
- The line is a button named by its words ("3 commands, 1 failed, 4 min"), with an open or closed state, and works from the keyboard. Open, a line for each command is under it, each folding and opening by itself.
- While the run goes on, a new command joins the last group, or starts the next one after a message. When a second command joins a lone one, the group is folded, unless the reader had the lone command open: then the group is open with that command still open, so what was being read stays in view and doesn't move (D-1572-1). Once formed, the group folds and opens like any other.

**Command.** The line is "Ran" and the command, "Read" and the path, "Edited" or "Wrote" and the path, otherwise the tool's name and its input as stored, and "Failed" in the danger colour when it failed. It is one line, cut with "…", and at larger text sizes wraps as other cut lines do; it says the first line that isn't blank, and no more than 120 characters of it. It is a button with an open or closed state that works from the keyboard, and its name is the words the line draws at its width, up to the "…" where it is cut, and ", Failed" when it failed; never the words the cut hides. Open, it shows in the fixed-width face, as plain text, in this order:

1. What went in: the command, the path or the input, whole.
2. The input's other fields, one to a line as `<name>: <value>`: the lines a read asked for, an edit's `replace_all`, a shell's time limit. The search reads the whole input, so a hit in any field has to be there to see. None adds nothing.
3. For an edit whose input holds both, its old lines, each after "−", then its new lines, each after "+", in the danger and success colours. An edit that holds only its new text (Cursor's) and a write show that text with no marks: the page doesn't know what was there before, and does not read the diff in Cursor's result, which is cut.
4. The first lines of its output, whether it passed or failed. Empty output adds nothing.
5. "<n> more bytes were not kept" when the cut left any, of its input and output together.

The line is read from the input by the tool's name and fields: a shell is `Bash`, `bash` or `shell` with `command`; `read`, `edit` and `write`, in any case, name a path as `file_path` or `path`; an edit holds `old_string` and `new_string`, or its new text as `streamContent` or `content`, as a write does. UNVERIFIED: what Fiber names the text of its edits and writes; if it is none of these, they show as stored. Input that was cut short, isn't JSON or has any other shape is shown as stored, under the tool's name, so nothing of it is lost. A call the reader gets the name of alone is that name, with nothing to open.

A message and opened instructions are drawn exactly as a post on the board is, by the same code: Markdown, with links, and `#<n>`, `t-<n>` and the rest going where they go in a post of the run's ticket; HTML shows as text and no picture is loaded. The same agents write the posts, so a run's messages need no stricter rule. A command's input and output stay plain, because they are not Markdown. A run whose events were deleted by age says so in place of its events.

While `ended_at` is `null` the page asks `after=<the last n it holds>` on each refresh and appends what comes, as the ticket page reads its current phase. What was opened stays open. When the end of the events was in view before the append it is in view after it; otherwise the reader's place does not move; the run's last events are no exception. Opening or folding instructions, a command or a group leaves its line where it is. A search hit in folded instructions or a folded command, in what went in or what came out, opens it, and the group it is in, scrolls to its line and marks it. Once `ended_at` is set the page stops asking. There is no Refresh control.

### GET /api/sessions/search

Events whose text holds every word, newest first, in the runs the reader may read. Fixture: `fixtures/sessions/search.json`. `q`, the words, is required: 400 without it. `limit` caps the hits, 50 by default. No other parameter: the place and sender chips do not narrow session hits.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `hits[].run` | integer | The run; the hit opens its page | session_events.run |
| `hits[].n` | integer | The event's number; the page opens at it | session_events.n |
| `hits[].kind` | string | The event's kind | session_events.kind |
| `hits[].ticket` | string or null | The run's ticket | session_runs.ticket |
| `hits[].title` | string or null | That ticket's title; `null` for a run with no ticket | tickets.title |
| `hits[].role` | string or null | The run's role, for an activation | session_runs.role |
| `hits[].at` | ms | When the event was written | session_events.at |
| `hits[].snippet` | string | The matching text, each word found between `[` and `]` | session_events_fts |

Until the panel's other kinds are built, the panel holds Sessions alone: "Search" in the left column, or Command-K (Control-K off the Mac), opens it in the list column, with the kind chip reading Sessions and no place or sender chip.

## Old topic fixtures

`console/check.sh` still checks `fixtures/topics/*.json` and `fixtures/topics.json` against the two tables below, and its self-test edits those files. They are the contract before threads replaced topics. The page reads the thread fixtures of Read endpoints. This section goes when the code and the self-test move to the thread fixtures.

### GET /api/topics/{id}, as the old topic fixtures hold it

One topic: its root, every post after it, and who owes the next. Fixture: `fixtures/topics/*.json`. `{id}` may be any post in the topic, as with `yard read --topic`; the reply names the root. A post in no topic: 404. Any topic is readable, the owner a member or not.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `kind`, `at`, `last_at`, `from`, `to`, `ticket`, `label`, `keep_list`, `title`, `state`, `owes`, `closed_at`, `closed_by` | | As in a topic summary | As in a topic summary |
| `resolution` | string or null | The text of the event that settled the thread without an answer: "Withdrawn: t-<n> closed: <reason>", "Withdrawn by <role>: <why>", "Dismissed by the owner", "Closed by the owner with a note", or an alert's clearing line; null while it is open or when an answer settled it | the settling card-resolved event |
| `question` | object or null | The structured body of a question's root; `null` for a note | the root's body |
| `question.context` | string[] | Facts the owner needs | question body |
| `question.options[].key` | string | `A`, `B`, … | question body |
| `question.options[].label` | string | The option in a few words | question body |
| `question.options[].recommended` | bool | The asking role recommends it | question body |
| `question.options[].for` | string[] | Arguments for | question body |
| `question.options[].against` | string[] | Arguments against | question body |
| `question.recommendation` | string | The recommendation and why | question body |
| `posts[].id` | integer | Post id | posts.id |
| `posts[].at` | ms | When | posts.at |
| `posts[].sender` | string | Who wrote it | posts.sender |
| `posts[].kind` | `question`, `note`, `reply`, `answer`, `closed` | Kind | posts.kind |
| `posts[].text` | string | The post. For a question's root, its title; for a `closed` post, the closing text, which may be empty | posts.body |

`posts` is the root and then every post in the topic, oldest first. The question body's `topic`, `keep_list` and `title` are the summary's `label`, `keep_list` and `title`.

### GET /api/topics, as the old topic fixtures hold it

Lists of topic summaries for the Roles and Tickets tabs and the archive. Fixture: `fixtures/topics.json` (every topic; in fixtures mode the app applies the query itself). So that it can page by the closing post's id, as `yardd` does, each fixture summary also has a `closed_post`: that id for a closed topic, `null` for an open one. The API does not return it.

Query: `state=open|closed` (default `open`), `role=<name>` (topics between the owner and that role), `ticket=t-<n>` (topics about that ticket), `before=<id>` (closed only: the next page). Filters combine. An unknown role or ticket gives an empty list, not 404.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `topics[].id`, `topics[].kind`, `topics[].at`, `topics[].last_at`, `topics[].from`, `topics[].to`, `topics[].ticket`, `topics[].label`, `topics[].keep_list`, `topics[].title`, `topics[].state`, `topics[].owes`, `topics[].replies`, `topics[].last`, `topics[].closed_at`, `topics[].closed_by` | | A topic summary, as in needs-you | As in needs-you |
| `next_before` | integer or null | Pass as `before` for the next page of closed topics; `null` on the last page and for open lists | the id of the post that closed the page's last topic |

Each summary has the fields of the thread list below, with `owes` a string array. Open topics come oldest first by `last_at`, unpaged: the owner has few open at a time. Closed topics are the archive: newest first by the post that closed them, 20 to a page; `before=<id>` returns those closed by a post with a smaller id.

By default the console lists only topics the owner takes part in: the owner wrote the root, is its addressee, or wrote in a topic for `all`. Topics between roles are listed only under `all=1` (and a channel's under `work=<slug>`); the roles' own posts reach the console through activity.

## Old amendment numbers

Each old amendment now lives in the sections named here.

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-03 | Read endpoints (`GET /api/activity`, `GET /api/tickets/{id}` review and decisions); What `yardd` posts (CI alerts); Tickets, The ticket page |
| Amendment 2026-12-03 (2) | Console API; Words on the page; Read endpoints (`GET /api/nav`, `GET /api/topics`, `GET /api/topics/{id}`, `GET /api/direct/{role}`); Write endpoints; The board (Threads and posts, Kinds, Headlines, Tags, Who gets a post, Channels, Alerts to the owner, The owner as a participant); Screens |
| Amendment 2026-12-05 (channels) | Words on the page; The board (Needs you, Unread, Channels, Direct); Layout and keys |
| Amendment 2026-12-05 (2) | The board (Whether the role has it, Whether anything is being done); Read endpoints; Screens, The thread |
| Amendment 2026-12-05 (3) | Superseded: threads never close (The board, Threads and posts) |
| Amendment 2026-12-05 (4) | The board, Rename; Write endpoints; Screens, The phone |
| Amendment 2026-12-05 (5) | Read endpoints (`GET /api/nav`, `GET /api/topics`, `GET /api/direct/{role}`); The board, Unread; Pictures and marks; Screens |
| Amendment 2026-12-05 (6) | Pictures and marks |
| Amendment 2026-12-05 (7) | Screens, The thread |
| Amendment 2026-12-05 (8) | Screens, Other cards |
| Amendment 2026-12-05 (9) | Notifications |
| Amendment 2026-12-06 (10) | The board, Channels (Hide); Read endpoints (`GET /api/nav`); Write endpoints; Screens, The thread beside its channel |
| Amendment 2026-12-06 (11) | Search |
| Amendment 2026-12-06 (12) | Files on a post |
| Amendment 2026-12-06 (13) | System; Settings; Tickets, The ticket page |
| Amendment 2026-12-06 (14) | What `yardd` posts; Read endpoints (`posts[].detail`, `posts[].card`) |
| Amendment 2026-12-07 (15) | What `yardd` posts, Alerts a role acts on |
| Amendment 2026-12-07 (16) | Screens (The thread's bar, The thread, A post's actions); Read endpoints (`GET /api/topics`, `between=roles`) |
| Amendment 2026-12-07 (17) | Screens (The box, Where a new thread goes, A send that got no answer, Quoting a part of a post) |
| Amendment 2026-12-07 (18) | Screens, The thread |
| Amendment 2026-12-07 (19) | Screens, The thread's bar |
| Amendment 2026-12-07 (20) | Screens (The thread beside its channel, The thread's rail, The question card, A post's actions, Spacing); Read endpoints (`question.options[].body`, `refs[]`) |
| Amendment 2026-12-08 (21) | Screens, The phone |
| Amendment 2026-12-08 (22) | Words on the page; The board, Channels; Tickets; Screens (Reactions, A post's actions, The box); System; Reports |
| Amendment 2026-12-09 (23) | Screens (Inbox, One set of status marks, The Mac's shell, The phone); Read endpoints (`GET /api/inbox`); Tickets; Reports; System |
| Amendment 2026-12-09 (24) | The board, Direct; Screens, The Direct box |
| Amendment 2026-12-09 (25) | Tickets, Milestones |
| Amendment 2026-12-10 (26) | Sessions |
| Amendment 2026-12-13 (27) | What `yardd` posts, A stop's notice |
| Amendment 2026-12-13 (28) | The board; Read endpoints; Write endpoints; What `yardd` posts; Tickets |
