## On the Mac

The menu bar is Rune's `native_menu`, with the standard items and these commands (D-307-1).
The menu shows each key.
A command that cannot run on the screen drawn is disabled.

| Command | Key | What it does |
|---|---|---|
| New thread | Command-N | In a channel or a role's page, focuses its new-thread box. On Home, Recent and System, opens General with its box focused; that box reads "New thread" (console-api.md, the composer) and sends to General. Home's "+" under 900 points instead asks for the place first (D-1097-1): a menu of the channels the box's `#` panel lists before letters are typed, in its order, then General, hidden channels left out. Picking one opens that channel with its box focused, and since the place is chosen the box reads "New thread in #<slug>" or "New thread in General", as a channel's own box does. "No other screen offers it" is about controls on the screen; a menu command is not one. |
| Next thread, Previous thread | Option-Down, Option-Up | Walks the list the open thread was reached from (a channel, a role's page or Recent on the filter shown), the list Back returns to. With no thread open, opens the first thread of the list on screen. Neither wraps. Disabled on Home and System, which hold no list of threads. |
| Next thread that needs you | Option-Shift-Down | Opens the next Needs you entry that opens a thread, in Needs you order, from the open thread's place, wrapping at the end. Ticket pages are skipped. With none left it does nothing, and VoiceOver hears "Nothing needs you". |
| Reply | Command-R | Focuses the open thread's reply box, with the selected post quoted above it, else the last post that is not an event: the reply carries `reply_to`, and Clear on the quote drops it. A thread's root is not quoted (console-api.md, "The root"), so a thread of one post is answered whole. The app has no post selection yet, so the last post is the one quoted. |
| Find in thread | Command-F | Opens the find bar with a field. Return finds what it holds by console-api.md (What is searched and how), over the thread's posts and title, with search's marks, "2 of 4", Previous, Next and Close; Return again goes to the next match. A query over 200 bytes is not sent: the count reads "Find is limited to 200 bytes". With the bar open, Command-F focuses the field and selects its text. A thread opened from search opens the bar with the search's words in the field. A failed search shows "Couldn't search" with a "Try again" button beside the count (D-1516-1 (b)). Return, the iPhone keyboard's search key and Try again all send the same words again. The posts stay on screen, marks from an earlier search are cleared, and Previous and Next are disabled until a search succeeds. Changing the words searches as usual and clears the error. An answer or failure for words no longer in the field is ignored, and Close drops both. While a search is on its way the bar shows neither "No matches" nor the error; a search that succeeds with no matches still says "No matches". VoiceOver announces the error through the count's live region. |
| Back | Command-[ | Goes back one screen. On a wide window, from a place reached from another place, it goes back to that place, which opens with the thread it kept (A place keeps its thread, below). |
| Search | Command-K | Opens search. |
| Settings | Command-comma | Opens Settings. |
| Larger text, Smaller text | Command-=, Command-minus | Moves the text size one step up or down (Text size). Command-Shift-= (Command-+) is Larger text too. At the top or bottom step the command is disabled. |
| Actual size | Command-0 | Puts the text size back to its default. |

- The window remembers its size and place between launches.
- The window has three boundaries that drag (D-735-1, t-1492): the left column's edge, from 180 to 340 points; the line between a channel and its thread, with the channel at least 320 points and the thread at least 460; and the line between the Tickets list and the ticket open beside it, with the list at least 320 and the ticket at least 460.
  The thread's width and the ticket's are kept apart.
  The app has no inner rail, so console-api.md's 240 to 520 point rail rule is not built here.
  A thread card starts at 560 points when that fits (console-api.md, Two cards; t-1016).
- The thread sits beside its channel while the left column's current width plus 320 plus 460 plus the 16 points of the cards' gaps fits the window (1096 points at the default left column); otherwise the thread covers the channel and the left column stays (console-api.md, A narrow window).
  A kept width that no longer fits is narrowed for drawing and kept as stored, so widening the window brings it back.
  A role's sheet does not cover its Direct page from 900 points: its card narrows to what the channel's 320 leaves (console-api.md, A role's sheet).
- From 900 points each content pane (a channel, a thread, Tickets, a ticket, System, a report, Settings, Recent) is a card (console-api.md, A card; t-1016): an 8-point gap to the window and to the next card, a hairline border, corners of 14, and a 52-point header row with the title at 17, one quiet line and the controls at the right.
  The line under the header is drawn only while the pane's content is scrolled off its top; a pane with no scrolling content has none.
  Every pane's header holds a quiet line: a channel its counts, a thread its place, Tickets how many rows it shows, a ticket its title, a report its kind (and repo), Settings what it covers (t-1035).
  Recent's head has no quiet line.
  System keeps its own head, over its status block and its five tabs (console-api.md, System).
  Settings' sub-pages keep their own 48-point heads inside the card.
  Inside the card, what Settings and its sub-pages scroll is one centred column (console-api.md, Settings).
  Under 900 points and on iPhone no pane is a card and nothing changes.
  The left column stays flat.
- A thread's rail (console-api.md, The thread's rail) is never a pane beside the thread, so the window gains no third pane and no boundary (D-795-1).
  On the Mac the rail is a 360 point panel that drops under the thread's bar from its own glyph there, a panel with the amber count of "Waiting on you", at most 72% of the window's height and scrolling inside.
  The glyph, Escape or a press outside it closes it, and it does not resize.
  Under 900 points the first line of the thread's ⋯ sheet, "Thread details" with the count, opens the rail as a full sheet.
  On the shelf lists the thread's own items from its read's `shelf`, a pinned one marked Pinned and a ticket with its id, each opening its file, link or ticket; questions come from the thread's posts and tickets from `refs[]`.
- General draws what `GET /api/topics?general=1` gives and counts what `nav.general` gives: neither holds a `yardd` notice that needs nothing, such as a resolved or dismissed alert nobody but `yardd` posted in (console-api.md, The board, Channels; t-1194).
  Such a thread still opens from search, its ticket, a link or a notification.
- Shelf and thread-rail image rows open the full-size image screen; closing returns to the shelf or thread at its scroll position.
  From 900 points the image takes the window and the panes are not drawn under it, so the app keeps that position as the image opens and scrolls the pane back once it is drawn again.
  Removed or missing files say so and do nothing on press.
  Yard links open in the app as in posts, web links in the browser.
  Markdown, text, CSV and JSON files open on the app's own screen and other non-image files in the browser (Files on a post in the app).
  An older server without `file` keeps the browser behavior for files (console-api.md, The channel's shelf; t-1364).
- The shelf (console-api.md, The channel's shelf; t-1042) is drawn.
  The channel's Shelf glyph, a pile of cards, sits at the top of every channel at every width, before ⋯, and General and a hidden channel get it too.
  From 900 points it opens the shelf as the right pane's card, where a thread goes, and shows pressed while it is on top; under 900 it pushes the shelf as a screen of its own, and Back returns to the channel.
  More holds Settings ("A channel's Settings") and, on a channel that shows in the sidebar, Hide, so More never lists Shelf.
  General and a role's page have nothing for More and show no ⋯.
  The header's name and its counts line wrap to two lines at most and end with "…" at every text size and width (D-1506-1); the icons keep their size and place, the name gives way to them, and at large sizes they may sit on a row of their own.
  The full name stays whole for VoiceOver, and on the Mac the cut name shows whole in a tooltip.
  A name with no spaces breaks inside the word.
  The unread pill keeps 8 points under the header, and it is never placed lower than the point where it fits whole above the foot.
  It reads `GET /api/works/<slug>/shelf` (`/api/general/shelf` for General) and draws Pinned, Tickets and "From threads, newest first", leaving out an empty section, and a line saying nothing is on the shelf when all three are empty.
  A row opens its file, link or ticket; a thread opened from the shelf goes over it, and Back returns to it.
  Each row's ⋯ holds Pin or Unpin and "Remove from shelf", which send their writes and read the shelf again.
  "Put on shelf" is a glyph in a ticket page's header and a line in a post's ⋯ when the post holds a link (its first link, with a Markdown link's text as the title, else the address); it asks for a channel or a Direct conversation, the current one first (console-api.md; D-1566-1), and puts the ticket or the link there.
  A role's page has the same glyph at its top for its Direct shelf (`GET /api/direct/<role>/shelf`), with the same sections, rows and menus (t-1566); a retired role's is there too, though no picker offers the role.
  A ticket page's "Direct · <role>" row opens the role's page, and a retired role's row has no press.
- A place keeps its thread (D-1004-1).
  A place is a channel, a role's page or Direct conversation, Needs you, System, Tickets or a page not built yet.
  Each keeps its own open thread for the session.
  - Every move to another place closes the open thread: another channel, a role's page or Direct conversation, Recent, Needs you, Home, System, Tickets, a ticket page, and Search when a result is picked.
    The new place opens with no thread, unless the move opens a thread.
  - Choosing the place already on screen keeps the thread.
    What opens over the window without changing place keeps it too: the Settings sheet, the System panel, the Command-K panel while it is open, menus and popovers.
    The System panel is a popover from 900 points and a sheet under 900; its contents are in console-api.md, System.
  - Going back to a place, by Back or by choosing it again, reopens the thread it had open, scrolled where it was, as Slack does.
    It reads again at once (t-1741), as does a thread carried to a new place: one left at its foot opens at the newest reply, and one scrolled up stays there and says there are "New messages".
  - A press on the notification of a record to confirm opens Recent on Needs you, scrolled to its card, with no thread, even when Recent is already on screen on any filter, with a thread or a kept one: the press asks for the card, and under the width that fits both a thread would cover it.
    The thread stays kept, and going Back to it reopens it (t-1450).
  - A thread belongs to its own home: its channel, or the role's page or Direct conversation for a thread with no channel.
    Opening it by any route (a link to a thread or a post, a notification, search, a card's "Ask <role>", or Next thread that needs you) goes to its home with the thread open beside it, and that is the thread kept for that place.
    Going to the open thread's own home, such as by the place in its bar, keeps it open beside it.
    A result picked in search leaves the main column to the thread's home; Command-K then shows the panel again as it was, with its words and results.
  - A role's Direct page keeps its open sheet for the session in the same way (console-api.md, A role's sheet; D-1426-1).
    A sheet opened from a thread is not kept by a place.
    From 900 points the sheet is in the right pane, and a thread whose home is that page goes over it; closing the thread brings the sheet back.
    A thread that lives in a channel opens in that channel, and Back (Command-[) from there returns to the Direct page with the sheet open, on the same tab.
    Under 900 points nothing changes: a thread is pushed over the sheet and going back shows the sheet.
  - The one exception is Next and Previous thread (Option-Down, Option-Up), which walk the list on screen: they keep the current place and swap only the thread.
  - A channel, a role's page and a Direct conversation also keep their content for the session, on the Mac, iPad and iPhone, within the budget below (t-2634): the loaded rows and messages, where to read older ones from, what is unread, and the scroll place.
    Opened again, the page draws them in its first frame, with no "Loading", and reads its newest page at once; a failed read leaves them and is tried again on the usual schedule, and a page not on screen reads nothing.
    Left at its foot, it opens at the newest; scrolled up, it stays at the same thread or message; a link to a post goes to the post.
    Older rows that the newest page no longer meets, more than a page having arrived, are dropped and read again by scrolling up, and if the reader's place went with them the page opens at its foot.
    What the server says is read wins over what was kept: after a return, the older pages are read again as far back as the oldest thread the server says is unread, since only a thread's own row says whether it is read.
    Content read in a session that has ended is neither kept nor joined to what the next one reads.
    Drafts, attached files and unsure sends come from where they are stored, never from the kept content.
    A page whose content was dropped opens as on a first visit.
  - On iPhone, screens stack and one shows at a time: another place shows with no thread over it, and Back from it goes to Home, not to the thread left.
    Kept threads and Back between places are the wide window's.
- The app keeps running with its window closed, and shows the Needs you count on its Dock icon (`rune::taskbar::set_app_badge`): `nav.needs_you`, which counts each pending record once.
  While the window is closed the app reads nav on Home's interval, so the count stays current; it stops when the app quits.

### Theme

The app draws light or dark as the person chooses, on iPhone and the Mac, set in Settings, What you see, "Theme".

| Item | Rule |
|---|---|
| The choices | "System", "Light" and "Dark". "System" is the choice until one is made, and follows the device's setting, a change while the app is open included |
| The Settings row | "Theme", first in What you see and above "Text size", with a three-part control on the row itself: one tap changes it, and it opens no other screen. When the text is too large for the label and the control side by side, the control wraps under the label; when a word would be cut in a third of the line, the three choices stand one over the other. The keyboard reaches it and moves the choice with the arrows, and VoiceOver reads the label, the three choices and which is chosen |
| What it changes | At once, every screen, sheet, menu and popover, the role pictures and code colours with them, and what the system draws for the app where Rune can set it: the Mac's title bar and the menus over the window, and the iPhone's status bar |
| A switch that is off | Its track stands out from the page and from its thumb in light and dark. Light is Rune's neutral kit but for this track, which takes the kit's grey for a control that is off (`layer_03`): the neutral kit's own is white on the white page |
| What still follows the device on iPhone | The keyboard, the system's sheets, pickers, alerts and menus, and the launch screen. The pinned Rune has no per-window interface style (`overrideUserInterfaceStyle`) or keyboard appearance (`keyboardAppearance`), and its iOS host applies a color scheme only at launch, holding it for the app's life, which would stop "System" following the device |
| Where it is kept | On the device, as the text size is, and kept between launches. It is not sent to `yardd`, so the phone and the Mac each keep their own. A stored value that does not read is "System" |
| At launch | The app opens in the chosen theme: no frame is drawn in the other one first |

### Text size

The app has its own text size, on iPhone and the Mac, set in Settings, What you see, "Text size", and on the Mac by the menu's Larger text, Smaller text and Actual size.

| Item | Rule |
|---|---|
| The steps | 85%, 100%, 115%, 130%, 150%, 175% and 200% of the kit's sizes. The default is 115% on the Mac, which draws the kit's 13 pt rows at 15 pt, and 100% on iPhone |
| With the device's size | It multiplies the device's own text size (`Kit::with_text_scale`), so a larger system setting still makes text larger. The kit's range of 0.5 to 3.0 holds the device's size as set, not its product with the step: past 3.0 the type grows by the rest, so the system's largest at the Mac's 115% draws at 3.45 |
| What it scales | Every text: rows, labels, headers, tables and posts. Spacing follows the kit's text-scaled metrics. Icons and the window's chrome do not change. The bottom bar's labels stop growing at 3.0 times the theme's size, so at the app's steps on top of the system's largest the bar leaves the screen its room |
| Where it is kept | On the device, as the window's size is, and kept between launches. It is not sent to `yardd`, so the phone and the Mac each keep their own |
| The Settings row | "Text size", changed on the row itself: a minus button, the size, a plus button. It opens no screen. The size is that of the app's row text at the step, in points, with the device's own size left out, rounded: 11, 13, 15, 17, 20, 23 and 26. Each press applies at once. Minus is disabled at the smallest step and plus at the largest. Pressing the size is "Actual size". The buttons have 44-point targets on touch, are reached by keyboard and are named "Smaller text" and "Larger text"; the size is read as "Text size, <n> points". When the text is too large for one line, the control wraps under the label. Settings' foot takes at most a third of the window's height and scrolls past that, so at the largest text the rows above it keep their room |
| Layouts | A layout that changes with text size, such as a wide table that gives way to cards, decides by whether its content fits at the size drawn, never by a fixed scale |

### Tables

A table drawn from Markdown, wherever one is drawn (a thread, a channel entry, a Direct message and its Select text, a ticket, a session, a Markdown file, a question card, an answer, the standing report), fits its columns to the text's width at every window width.
A table whose content already fits keeps its natural width and its short cells stay on one line (D-1709-1, t-2247).

| Step | Rule |
|---|---|
| First | Each column shrinks no further than the library's floor, 120 points or its longest word if that is shorter, so ordinary words stay whole. A short column keeps its words whole while a long one takes the room left, and a row grows to hold its tallest cell |
| Only if that does not fit | Columns go down towards 80 points, or their longest word if shorter. A longer word, such as a link, a hash or a path, breaks inside its cell |
| Only if 80 does not fit | The table scrolls sideways, to its last column. Nothing is clipped |
| Text size | The 80 points are at the default text size and grow with it, so larger text scrolls sooner. A column is measured as the library measures its floor, without the cell's padding |

This changes tables only.
A code block that scrolls sideways, with its lines whole, still does, beside a table too.

### Code blocks

Every fenced or indented code block and every diff block drawn from Markdown, wherever a table is (above), has a Copy button.
Inline code, tables and drawn diagrams have none, and so does an empty block and a `mermaid` fence.

| | Rule |
|---|---|
| Where | Beside the block's top right corner, inside its frame, so it covers no code and stays put while the block scrolls sideways. Always shown |
| The button | An icon named "Copy code", with that tooltip on the Mac, reached by the keyboard. Its target is 44 points on iPhone and iPad and 28 on the Mac |
| What it copies | The block's source as written: every line with its indentation, no fence, no language name, no link marks, and no line break at its end, so a pasted command does not run by itself |
| After a press | The icon is a check for 2 seconds, then Copy again, and a screen reader hears "Copied". Only the pressed block changes |
| Nothing else | It opens no thread, answers no card, marks nothing and keeps any draft. Swipe right, long press and text selection on the rest of the block work as before |
| A block cut short | A press never copies part of a block. In a channel entry whose root is cut it reads the whole post first, as Copy text does, and copies the whole block; if that read fails, nothing is copied and "Could not read the whole post" shows. A long post folded in a thread copies the whole block from the post |

## Accessibility

- Every control has a name and a role in the accessibility tree.
  A test walks the tree of each screen and fails on an unnamed control.
- Text follows the device's text size at each step up to the largest, with no clipped control.
  The app builds its kit with `Kit::with_text_scale` from the system's setting, and rendered tests at three sizes use the headless `--text-scale` flag.
- Every pane that scrolls shows a scroll bar as the device's own do, following its setting.
  On the Mac that is System Settings, Appearance, "Show scroll bars": when it is "Automatically" or "When scrolling", a thin bar shows over the content while it scrolls and fades after; when it is "Always", the bar is always drawn and the content keeps clear of it.
  On the iPhone, the thin indicator shows while the content scrolls.
  The bar shows where the view is in the content and how much is left; on the Mac it can be dragged.
  No pane hides it.
- One pass with VoiceOver on each device is an owner step.

## Where the code lives

- `app/` at the root of the repository, a Cargo workspace of its own, so building `yardd` never builds Rune.
- `app/src/platform/` holds every call to an Apple API the app makes itself (the passkey and the Mac's character palette) and the calls to Rune's pickers.
  The rest of the app is plain Rust and builds on Linux and on the Mac, so an app ticket runs on any lane host.
- The app speaks JSON to `yardd` and shares no crate with it.
  The contract is the document.
- The app is one crate today.
  The layers it is to become, the crates that follow from them and the order of the steps are in `app-crates.md`.
- Nothing that names a person, a team, a device or a host is committed.
  The console's address is typed at first launch (Setting up the address).
  Signing settings are a file outside the repository (Install).

## How it is checked

- The real-daemon message journeys (`app/src/live_tests/message_journeys.rs`, t-2646 including t-2647) edit a post, attach and open unchanged text, keep a refused send unsent, find a thread behind newer conversations, and open a post's delivered notification.
  The app's live build alone enables yard's `app-live-tests` feature: the daemon's push Transport captures Apple's payload instead of sending it, and the existing platform stand-in delivers its click.
  No shipping setting, trust root or endpoint check changes; `journey-tests.md` owns the coverage list.

- Every screen has a test that renders it with no window from the console's fixtures and compares the result.
  A test that presses, types or scrolls replays that input with no window too.
  These run on any lane host, Mac or Linux, and in CI, and they are the whole of what a lane must pass.
- No done-when line needs a real window from a lane: a lane's shell may have no screen to open one on.
  A real window is looked at in an owner step, or by a role in its own session.
- The repository's check command covers `app/` as well as `yard/`, so a lane's gate compiles and tests the app.
  The CI job for `app/` runs on every pull request and is a required check; it ends early only when nothing under `app/`, `yard/`, or its workflow changed, since its tests build the server from `yard/`.
- App CI caches the dependencies of both workspaces, with a separate target-only cache for the live tests' `app/target/yard-live` target; it never cleans the app's Cargo downloads.
  Only main saves the caches.
  Before saving the live target, CI removes the workspace's own build products and keeps third-party dependencies.
  Each CI app suite builds the live-test programs before nextest, with the build's duration outside the tests' 300-second limit.
  Without that step local tests build them themselves.
  Every live test checks the server's freshness under the live target's lock before taking its own copy; a cache hit does not skip that check.
  Nextest schedules the live and QA-driver tests one at a time so lock waiters do not occupy all test slots; the Mac's real icon-compilation tests share that slot to avoid contention with a local live build.
  CI reports the nextest duration and live target size so its cost can be compared with the 10 GB cache limit.
  The System fixture drawings run as separate phone and Mac cases in each color mode, so nextest can schedule them in parallel without omitting any drawing or layout check.
- Nothing can press a control on an iPhone or in its simulator from a script.
  Each ticket that needs a hand on the phone names an owner step, and parks for it.

## Platforms

Sizes: S, one small change; M, a ticket with new platform code; L, a design first or several tickets.

### Linux desktop

Linux needs the libraries `app/README.md` lists and fonts for the scripts it draws.
Compared with the current code, all six gaps below remain; the trial observations are not a new desktop test.

| Gap | Cause | Size |
|---|---|---|
| Sign-in: "this device cannot use a passkey" | Still open: `platform.rs` uses `NoPasskey` off Apple platforms. The browser approval is designed, not built (Sign-in, On Linux) | L |
| No notifications and no badge | Still open: `platform/notify.rs` supports Apple devices, `platform.rs` sets badges only there, and the server pushes to APNs only | L |
| Ctrl+K does nothing, and labels show ⌘ | Still open: `ui.rs` matches a command-modified text key; Linux Ctrl+letter arrives as a command key | S |
| Formatting shortcuts and plain paste are dead (read in code, not pressed) | Still open: `ui/rich.rs` and `ui/mac_box.rs` refuse a press with Ctrl held, Linux's command key | S |
| The emoji button does nothing | Still open: `platform.rs` calls `character_palette` only on the Mac | S |
| No package or installer | Still open: `install.py` installs the Mac and iPhone builds, not Linux | M |

Untested on a real Linux desktop: opening a file or picture, saving a picture, dragging and dropping files, and opening links.
Also untested: the kept session token (Rune uses the Secret Service over D-Bus, and the trial had neither), input methods and dead keys, a device time zone other than UTC, a console certificate from a private authority (`ureq` trusts only the public roots it ships).
OS threads, and calls over `http` on localhost, worked.

### The web

**Today (t-2554).**
The web app opens straight on Home with the invented garden-journal showcase in `app/showcase/`, without an address or sign-in screen or a connection to Yard.
Its fixed epoch times shift together once at startup so the newest is two minutes before then.
Console fixtures are test-only and are not included in the web build.
An unavailable read is refused with 501 and "This isn't part of the demo."; writes, uploads and sign-in calls are refused with 501 and "This is a demo, so nothing is sent."
Controls remain visible and typed text stays after a refusal.
Settings do not persist across reloads.
By default, `app/build-web.sh` makes the release bundle with Rune's `jspi` off.
CI builds a quick bundle on pull requests; PRs changing the build script, app Cargo manifest or lockfile, or app workflow build the release bundle instead, as do pushes to main.
Main also builds a quick bundle to warm its dependency cache.
On a push to main, the release bundle that passed `web-test.mjs` is kept 30 days as the workflow artifact `yard-web` (t-2538); pull requests upload nothing.
CI opens whichever bundle it selected in headless Chrome, waits for the showcase Home and checks that a console fixture sentence is absent (`app/web-test.mjs`).
Release-only faults in other changes can therefore reach main.
Safari, Firefox and a real GPU have not run this bundle.

The planned web-only factory timeline, public-figure exporter, exact field allowlist, owner approvals and withdrawal rules are in [Showcase](../showcase.md).
The invented day remains the default; that design adds no connection to Yard and changes no native app behaviour.

Measured on 2026-12-28 from main at `b618f37c`, in headless Chrome 158 on Linux, with no GPU (CPU drawing) and other work running on the machine:

| What | Result |
|---|---|
| Download, gzip | 8.56 MB |
| Start to a drawn Home, local server, 3 runs | 739 to 782 ms |
| The same at an emulated 20 Mbit/s and 40 ms delay, 1 run | 4.5 s |
| Memory of the page's process | about 270 MB, against 103 to 127 MB for a blank page |

Not measured: a real GPU, Safari, a real phone, and scrolling a long list.
These supplied measurements describe that bundle, not the planned timeline.

The rest of this section is the trial.
The unchanged app did not build for `wasm32-unknown-unknown`: `getrandom` 0.2 and 0.4 have no browser backend selected, and `aws-lc-sys`, which `ureq` brings in, is C that does not compile there.
The app's own code was never reached.

With the stubs below it builds and draws the sample data in headless Chromium 161 and Firefox 162.
Both drew with Rune's CPU fallback by default.
Chromium also drew with WebGPU on a software adapter (SwiftShader), only with the fallback forced off and flags for a software Vulkan.
Firefox offered no adapter.
Safari and every real GPU are untried.

The stubs, none committed, and why each was needed:

- Build: `ureq` left out of the web build, the `getrandom` browser features, a library target and a web entry point.
- Network: synchronous `XMLHttpRequest` behind `client.rs`'s `Fetch`.
  It freezes the page, and has no timeout, upload or redirect rule.
- Crashes: the browser's clock for `SystemTime::now`, no temporary-directory sweep, and no clock-refresh threads, so times on screen go stale.
- Sign-in: a session token and the console's address put in the browser's storage (the address screen refuses `http`).
- Serving: a throwaway proxy served the bundle and forwarded `/api`, `/auth` and `/files` to `yardd`.

So stubbed, threads opened, a typed message sent, Ctrl+V pasted, Settings drew, and the draft and place survived a reload.

Files, from a post and from the shelf, tried in Chromium: pictures and text open in the app.
A PDF opens `yardd`'s viewer in a new tab, which asks for the passkey again (not pressed).
A picture's Share, the app's only way to save a file, stops the whole app (Chromium and Firefox).

| Gap in the trial | Status on main | Cause | Size |
|---|---|---|---|
| No network calls | **Not built.** The web bundle uses showcase data and refuses real reads and writes | `ureq` needs sockets, and the app's calls block; the browser's `fetch` does not | L |
| Times do not refresh | **Not built.** Showcase times shift at startup, not afterwards | No threads; the refresh timers need another source | S |
| Sign-in: "this device cannot use a passkey" | **Not built.** The showcase refuses sign-in | No web passkey code | M |
| The session is lost on reload | **Not built.** The web version has no sign-in; it is to use the console's session cookie (`identities.md` section 4, The web version's session) | Rune has no credential store on the web; the console's session cookie is unused by the app | M |
| `yardd` cannot serve it | **Not built.** The bundle is built in CI but is not served by `yardd` | It serves only its own page's files, and its content policy blocks the inline start script and WebAssembly (needs `'wasm-unsafe-eval'` too) | M |
| No notifications | **Not built.** Web Push is missing | Apple only; the server would need Web Push | L |
| Attach fails: "native file dialogs are unsupported on web", and picture code uses files | **Not built.** The showcase refuses uploads | No picker or in-memory path in the app | M |
| A picture's Share crashes the app; no file can be saved | **Not built.** Startup skips the temporary-directory sweep on web, but sharing still needs a browser download path | `app/src/ui/image/share.rs` writes under `std::env::temp_dir()`, which panics in a browser; Rune has no share sheet or download there | M |
| CJK and emoji draw as boxes (Firefox drew one emoji) | **Not built.** The trial's font gap remains | Rune embeds Latin fonts and finds no system fonts | M |
| Ctrl+K, the emoji button, ⌘ labels and the Ctrl shortcuts | **Not built.** The web-specific keyboard work remains | As on Linux; the same change closes both | S |
| The sign-in sheet stayed over a loaded app | **Not built.** The showcase has no restored session; the trial's race still needs a connected web client to address it | Rune reports window focus before `on_ready`, so Home reads before the kept session is restored; the refused read opens the sheet and the restore does not close it (traced with the stubbed token) | S |
| The address field needs a click before typing | **Not built.** The showcase opens Home rather than the address screen | The screen never focuses it (`app/src/ui/field.rs`, read in code, so every platform) | S |

Also not measured or tried: input methods, time zones.
The release bundle is about 22 MB, 9.0 MB under gzip.
Rune's `WEB.md` says browsers without JSPI, Safari among them, need its `jspi` feature off; Firefox drew with it on.
A follow-up check in Safari and on a real GPU is size S.

A web app needs no build per person if the user's own `yardd` serves it: its page is then at the console's address, which the passkey already belongs to, and the app can take the address from the page.
It must be that origin, as `yardd` allows no cross-origin calls.
UNVERIFIED: read in code; no browser signed in with a passkey.

### Android and Windows

Read in code only; neither was built or run.
Android: Rune's host loads a `cdylib` that exports `rune::android_main!`, and the app's library is neither; it has no passkey or notification code for Android (M for the entry point; passkey and notifications L each).
Windows: the Apple parts are gated out, but the tests would not compile, as `live_tests.rs` imports `std::os::unix` (S); it has no passkey, notifications or installer (L, L, M).

## Budget

A session-only store for channel and Direct page content has one shared 16 MiB budget on every device.
It counts the heap of kept rows and messages, including their text and lists, but not pictures; the page on screen is not counted.
It evicts the least recently visited whole page first, and trims the oldest rows of a page too large to fit, retaining a cursor from which older rows can be read without a gap.
It is cleared on sign-out, session end or an address change, and writes nothing to disk.
The app has no sign-out control, so sign-out and session end are both a 401 `sign_in`; nothing left after one is kept until a sign-in.
A page is put in the store as it leaves the screen and taken out as it is opened again ("A place keeps its thread").

The Mac app's memory and idle CPU, measured as `app-footprint.md` says, stay within these.
A screen or change that crosses a line is fixed, or the line is raised here with the reason, in the same PR.
The numbers come from the first measurement (`app-footprint.md`, 2026-12-13): 121 MB at rest, three quarters of it the window's drawing surfaces.

| State | Physical footprint | CPU, averaged over a minute |
|---|---|---|
| At rest, window open, a window filling a 16-inch Retina screen | 140 MB | 1% |
| After an hour of normal use, the same window | 200 MB (OPEN: provisional until t-1014 measures it) | 1% |
| Hidden by Command-H (`--measure-state hidden`, a whole-app hide) | 80 MB: 67 MB was measured as a window hide before t-1108, one drawing surface kept; whole-app hide measured on 2026-12-23 at 66 to 68 MB at 60 s (`--measure-state`); OPEN: a Command-H key press on the Mac, which t-826's next run takes (`app-footprint.md`, Hidden and minimised). Lowered to 40 MB once Rune releases it (t-3308) | 0.5%: 0.02% was measured as a window hide; whole-app hide 0.13 to 0.15% (2026-12-23); OPEN: a Command-H key press not measured |
| Minimised | 120 MB: measured 99 MB, two drawing surfaces kept. Lowered to 40 MB once Rune releases them (t-3308) | 0.5%: measured 0.02% |

The footprint is `footprint -p`, the number Activity Monitor shows; resident size is not the measure, since most of the footprint sits compressed.
Rejected: a budget on resident size, which moves with the system's memory pressure and not with the app.
Rejected: a budget on `Physical footprint (peak)`, which counts driver-side GPU memory the app does not allocate and the driver releases within seconds (`app-footprint.md`, Peak over the hour).
