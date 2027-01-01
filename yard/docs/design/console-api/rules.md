## The page's end

The page in `yard/console/` is deleted (t-1128): its script, stylesheet, markup and tests are gone.
Its service worker, manifest, icon, typeface, vendored Markdown parser and the `/marks.json` route went next (t-1129), with the Web Push form of `POST /api/push/subscriptions`.
The sections on screens stay as the layout the app follows.

The page is deleted, with its tests and its notifications (`sw.js`, the manifest), once both hold:

- the app enrols a passkey from a one-time code and adds one from Settings ("Add a device");
- every screen this document describes is reachable in the app, and its posts and threads are acted on there as on the page (reply, quote, forward, rename, move, subscribe or unsubscribe).

The page's notifications are not a condition: the owner receives none from it today.

Three break-glass pages stay, served by `yardd` from plain HTML with no framework.
Each is for when the app cannot be used, the action cannot wait, and a phone has no other way to do it:

| Page | What it does |
|---|---|
| `/enrol` | Trades a one-time code for a passkey on this device. Designed and not built: it takes the code from a scanned QR code and then signs this browser in (Passkey, Enrol by QR code) |
| `/pause` | Passkey sign-in (the page itself, without a session), then launching's state in one line ("Running", or "Paused by <who> since <time>: <reason>"), then the outage line under it when `GET /api/status` gives an `outage` (read on load and once a minute; hidden when it is null or the read fails; the line's source is identities.md, "Sleep and restarts"), Pause with an optional reason (`POST /api/actions/pause`) and Resume (`POST /api/actions/resume`, with its confirm step) |
| `/files/{id}` | The file viewer (Files on a post), which the app opens in the browser for the files it does not draw itself |

`/` serves one small static page with no script (D-1128-1): one line says the page moved to the Yard app, then links to `/enrol` and `/pause` and a line naming the viewer's address, `/files/<id>`.
The viewer has no index page, so the address is printed and not linked (D-1128-3).
It needs no session, as the pages it names sign in for themselves.
A 404 at `/` would read as a broken `yardd` to an owner who opens the old address in a crisis.
Each break-glass page carries its own style inline; none loads a shared stylesheet, a font, an icon or a script from another page, so nothing the old page served is kept for them.

`/approve`, where the owner lets an app in from their browser, is no break-glass page: it will be the same page file as `/enrol` at a second address (Passkey, Approve an app; not built).

The API, the fixtures and `contract.sh` stay: the app's tests read the fixtures.

## Rules

- `yardd` serves the console's static files and this API on the tailnet, under one origin: `/` for the files, `/api/` for the endpoints.
- `yardd` answers only a request whose `Host` names the console: the listen address, `localhost` on its port, or the host of `[console] origin`.
  Anything else gets 421, so a page on another name that rebinds its DNS to the console's address reads nothing; to the browser such a request is same-origin, so CORS and the content-type rule below do not stop it.
  One path is the exception: `GET` and `HEAD` of `/.well-known/apple-app-site-association` are also answered when `Host` is the `[console] rp_id` host, bare or on port 443.
  A device fetches that file from the `rp_id` host on port 443, since an associated domain cannot name a port, so when `origin` names another port the owner forwards that one path from 443 and it arrives with that `Host` (`app.md`, Sign-in).
  The file is public and read-only, so the rebinding guard protects nothing on it; every other path, and any other method on this one, keeps the check.
  A write also needs `Origin` to be one of those origins, or it gets 403.
  A client has 5 seconds to send its whole request and 5 more to read the answer, so slow clients cannot hold connections for long.
  At most 128 are open at once, and one over that is closed unanswered.
  A request counts against its kind's cap only once it is read whole: 64 commands (`/v1/command`), 16 large reads and 16 of everything else (Connections, below).
- Every read under `/api/` needs a reader, the owner's session or a bearer token, whose scope decides what it reads: 401 `sign_in` without one, 403 `forbidden` for a token that does not reach the read (Passkey, Every read wants a reader).
  The tailnet alone is no reader.
- Every response is one JSON object.
  Every field in the tables below is always present; an empty value is `null` or `[]`, never a missing key.
  `yard/console/contract.sh` (run by `console/check.sh`, and alone by PR CI and the lane check when this page, `app.md` or the fixtures change) holds the fixtures to this.
- A table row whose Meaning or Source says "not built (t-<n>)" names a field ahead of its code: `contract.sh` skips it, so neither the fixture nor the response has it yet, and ticket t-<n> removes the mark and adds the field to the fixture.
- Times are Unix milliseconds, as in the store (`Timestamp`).
  The page shows them as "Times" under "Screens" says.
- The app's separate invented showcase reads in `app/showcase/` are checked against the screen types and linked reads in tests (t-2553).
  They are not console responses and do not change this API; the current web build still answers from the console fixtures.
- A ticket id is the string `t-<tickets.id>`.
  A topic id is the post id of its root (an integer).
  A decision id is `D-<ticket number>-<n>` from the `decisions` table.
- `repo` in a response is the name part of `tickets.repo` (`owner/name` → `name`).
- "Today" means since 00:00 on `yardd`'s clock.
- Lists come newest first, except where a table says otherwise.
- Refresh: the app polls every 10 seconds, and every 5 seconds while a thread is open on screen (in the native app, only the thread on top of the screens: a thread another screen covers reads nothing, and reads at once when it is on top again, t-1095; so does a thread a place kept, when the place is gone back to, t-1741; a channel likewise reads nothing while hidden and reads at once when drawn again; a channel in the rail beside a thread remains drawn and keeps refreshing; a channel or Direct page gone back to in the native app draws what it kept and reads at once, app.md, A place keeps its thread), so a role's post shows without a reload.
  Visible reports, role sheets and Direct shelves follow this schedule too; a failed initial report read is tried again on it, with no overlapping read.
  Covered screens do not refresh.
  A failed refresh keeps the last report, sheet or shelf already drawn.
  It fetches the endpoints behind what is on screen and what the left column's counts need.
  It stops while the page is hidden or a confirm sheet is open, and fetches at once when the page shows again or the owner changes place.
  It redraws only when a response changed, and never over text the owner is typing: in a thread it redraws the posts and leaves the box alone.
  Polling a handful of small reads is cheap, where server-sent events or a websocket need a second code path in `yardd`.
- Memory (t-1495, D-1495-1): `yardd` holds under 150 MB of its own after an hour, with a peak under 300 MB; compressing a backup, which takes about 200 MB, runs in a child process and is not counted (contracts.md, the store).
  `GET /api/tickets`, `/api/system`, `/api/inbox`, `/api/topics` and `/api/recent` each take about 30 MB while their answer is built, so three at most are built at once and the rest wait their turn.
  These reads have a cap of their own, counted from when their reader is known until their answer is written, so a burst of them leaves every other read and write its room; at most 16 are open at once, waiting ones included, and one more is answered 503 `busy` with `Retry-After: 1` at once.
  A turn ends before the answer is written, and ending it gives the pages of freed memory back to the kernel (`malloc_trim`, with glibc).
  Ticket lists (open or closed) and System's merge counts render one ticket's history at a time, retaining only the small list rows and sort keys, not every ticket's decoded history.
  Each dispatcher tick also trims after it drops its cached histories and other temporary work (t-2752), so worker-only load does not depend on the app making a large read to return freed pages.
  An over-limit tick boundary logs resident and allocator accounting before and after trimming; other threads may allocate between those readings.
  With glibc, `yardd` also fixes the allocator's mmap and trim thresholds at 128 KiB as it starts, since left to move it kept hundreds of MB it had freed.
  `yard doctor` prints `yardd`'s memory now and its peak since start, `warn` over a limit, and exits 0 for it: on Linux now is `RssAnon` and the peak `VmHWM`, which counts file pages too (about 33 MB on the live service); on a Mac both are the footprint.
- Held connections (t-3302): what holds the added memory is store connections, about 1.1 MB each from opening, kept by everything that runs or waits: dispatcher passes, `wait`s and slot takes.
  A pass held two, its own and the one its GitHub adapter logged calls through.
  The adapter now opens the database only to write a call and closes it again, and every connection's page cache is capped at 512 KiB, not SQLite's 2,000 KiB.
  The memory test holds 22 passes (the live host's lanes), 14 slot takes and 8 `wait`s at once: before, the fixture's `yardd` held 151 and 161 MiB in two runs (median of 20 readings), and after, 125 and 130 MiB.
  With 28 slot takes, more than the live job cap lets wait, it held 151 to 165 MiB with the fix and an allocator pool cap that was dropped, so a load above the configured caps is **not shown** to fit.
  The live service is **not yet measured** with the fix.
  Twenty connections that had each read 1,499 tickets of the fixture's store held 60 MB in use before the page cap and 29 MB with it.
- Allocator diagnosis (t-2752): on Linux with glibc, `yard status --history` also prints each sample's allocator in-use bytes (including mmap allocations and thread caches), free bytes and arena count; its JSON adds `allocator: {in_use_bytes, free_bytes, arenas}`.
  Other platforms and samples taken before this instrumentation have `allocator: null`; a failed arena-count read has `arenas: null`.
  `yard status --json` gives the current accounting at `memory.allocator`.
  This is glibc accounting, not resident memory: free pages may already have been returned by `malloc_trim`, in-use bytes may be swapped out, and stacks and other non-malloc mappings are not included.
  These reads do not trim or change allocator policy.
  The scaled local reproduction now meets the limits ([measurement](../../research/yardd-memory-t-2752.md)); an hour of the live workload is **not yet verified**.
  After deploy, read `yard status --history` through an hour of normal work: the readings at and after one hour must stay below 150 MB, and every peak below 300 MB.
  Compare allocator in-use and free bytes and arenas alongside any excess; the counters alone do not identify its live owner or establish how many free bytes are resident.
- Connections (t-1848): the app and the commands sent over the network share the listener, and a lane waiting for a build slot holds its connection for up to 30 seconds, so each kind has its own cap and cannot use up the other's room.
  Every open connection counts against 128, checked as it is accepted; one over is closed unanswered, since no request has been read.
  Once a request is read whole, `/v1/command` counts against 64, a large read against its 16 (Memory, above), and everything else (the app's other reads and its writes, sign-in, files, pages) against 16, each until its answer is written.
  28 lanes each waiting for a slot and the 8 `wait`s allowed at once leave 28 places for short commands.
  A command over its cap is answered 503 with `Retry-After: 1` and an empty body: nothing has run, and the client asks again on a 503 that carries no yard answer, where a yard error would end a lane's build.
  Any other request over its cap is answered 503 `busy` with `Retry-After: 1`.
  Each refusal is logged naming the cap that was full (contracts.md, Dropped connections).
- Request CPU (t-2779): `yard status --history` shows completed console-request threads since this service run started, their counts, total user and system processor time and longest request by processor time.
  Open connections are excluded until they finish; the Unix socket and dispatcher are not counted.
  Kinds use a fixed route pattern or write action, never a path parameter, query, argument or token; commands use their command words only after the token is accepted, and otherwise `command refused`.
  Unknown and refused connections are `other`.
  Time is null where the thread clock is unavailable.
  The in-memory totals reset on restart; the history JSON adds `requests: {since, kinds: [{kind, count, cpu_ms, max_cpu_ms}]}` and keeps `samples` unchanged.
- Slow reads: `yardd` logs a read of `/api/` that takes longer than a second, with how long each part took (the request, the session check, the read's store open, its queries and, for System, the state lock, the hosts and the totals, then serialising the reply, then the write to the socket), so the part that is slow is measured on the live store rather than guessed (t-1178, `console/timing.rs`).
- Text entry: every place the owner writes is a plain `<textarea>`, with no autocorrect overrides or custom input of any kind, so the system's dictation and dictation tools that paste text work in it.
  A half-written post is kept in `localStorage` under `yard.draft.<topic id>` (a new thread's under `yard.draft.note.<role>`) on every `input` event, restored when the thread opens again, and cleared when yardd accepts the write.
  So switching to another thread and back keeps it.
- Source words used below: "tickets", "events", "claims", "jobs", "runs", "slots", "reviews", "decisions" are the store tables of those names.
  "posts" is the board's table (`id`, `at`, `sender`, `addressee`, `kind`, `ticket`, `reply_to`, `body`, `detail`).
  "memory" is state `yardd` holds only in memory (see contracts.md, Service).
  "not stored yet" means nothing holds it today.

## Layout and keys

One page, one code path for data and rendering; the width picks the layout in CSS.
No framework and no build step.
Under 900px is the phone layout and from 900px the Mac's; "Screens" says what each shows.
Hit targets stay at least 44px.

- Width: the Yard screens (Tickets, a ticket, System) put their content in one column centred in the pane, at most 1000px for a list and 720px for reading; the title bar stays the pane's full width.
  A full-width list puts a row's state far from its title on a wide screen.
- Routing: every change of place or open item goes through the URL hash, at both widths, so a reload or a pasted link restores the view and Back steps through what was opened.
  A hash naming no known place shows Recent.
- Keys, read by one `keydown` handler on the document: `j` or Down and `k` or Up move focus through the list's rows (on the phone, only while no detail covers the list); `Enter` opens the focused row; `Esc` closes a sheet, or clears the open item; `g` then `n` opens Recent on Needs you and `g` then `s` opens System; `g` then `t` opens a box that takes a ticket number and opens its page; `r` focuses the open thread's box; `?`
  lists the keys.
  While a text field has focus only `Esc` and Enter, which sends, do anything, so typing and dictation reach the field unchanged.

## Words on the page

The page says what a thing is, in plain words.
Railway words name the product and the machines (yard, roundhouse), and each role's chosen name names it (roles.md section 1, Naming); none names a state or an action.
Every word the page shows, and the store's word under it:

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

The page's places are Chat (Recent, channels, Direct), Tickets and System.
They are yard's, as an app; they are not what every app on Fiber has.
Routes, slugs, endpoints, fields and commands keep `work` and `topic`: the on-screen word is the page's.
