# The Yard app: Mac and iPhone

`console-api.md` is the console's contract and stands. This page adds a client of it: a native app for the Mac and the iPhone, in one Rust codebase. The page in the browser takes no new work and is deleted once the app covers it, except three break-glass pages (console-api.md, The page's end).

This replaces two lines of `console-cards.md`: that the app waits until the screens are settled, and that its toolkit is not chosen.

## Decisions

| Decision | Rejected, and why |
|---|---|
| One codebase for both platforms, on the Rune toolkit (`anomalyco/rune`) | SwiftUI: every build and check needs a Mac, and an agent cannot drive it to check its own work. Two front ends, one per platform: each screen is built and kept twice |
| The platform code is Rust too. A Swift shell around the app is the fallback for a platform call that cannot be reached from Rust | A Swift shell from the start: a second language and an Xcode project to keep in step with a toolkit that changes daily. A prototype reached the push address, the badge and the passkey call from Rust alone |
| The app is built screen by screen, the conversation core first. The owner starts using it once Home, a channel, a thread and a card draw what the running `yardd` holds | Building everything before any use: weeks on screens opened rarely, with no use to steer them |
| Installed directly from the Mac, signed for development. No store, no TestFlight | TestFlight: an upload for each build, and a store-signed build cannot use a passkey for a console that only the tailnet reaches (Sign-in) |
| Signs in with the console's passkey | A pairing scheme with a key per device: more to build, and needed only if the app is ever handed to someone through a store |
| A native notification names the role and nothing else, and has no buttons, unless it is encrypted (Notifications) | The thread's title in it: the push service reads what a native notification says. Encrypting it to the device brings the title and the buttons |
| App tickets are normal priority and never queue ahead of other work | |

The Mac is the owner's main device: several threads in view, the keyboard, long replies. The iPhone is for what needs the owner, short replies and notifications. Both are built from the same parts, and each ticket covers both unless it says otherwise.

## What is fixed and what is not

The app draws what `console-api.md` describes. A screen's layout is decided in that document and in the phone mock (`mocks/phone/index.html` and its `INVENTORY.md`); this one never restates it. Where the document and the mock disagree, the document decides. Where the app cannot do what the page does, the ticket says so and the difference is recorded here.

A change to what a screen shows is made in `console-api.md` and reaches both clients. The app adds no endpoint of its own except the three under Server.

Nothing the app draws sits under the window's own controls. On the Mac every screen starts below the band at the top of the window that holds its close, minimise and zoom buttons (the larger of the safe area's top and the room Rune reports for the controls, `Cx::chrome_insets` and `Cx::titlebar_inset`); the band is empty and drags the window. The one exception is the full-size image screen, which covers the whole window with the window's controls over the image, as an image viewer does; its own controls and text sit below the band, clear of the controls' area (D-430-1, D-430-3). On the iPhone the safe area alone decides.

## The toolkit

Rune has no release. The app pins one commit of its `dev` branch, with the patch entries Rune's README lists at the same commit. A bump of the pin is its own pull request. It carries the changes the bump forces, such as a call Rune renamed, and no other change to the app.

What Rune gives: windows, drawing, layout, text entry through the system keyboard, Markdown with code highlighting, a virtualised list, a split view and sidebar, a stack of screens with the back swipe from the screen's edge on iPhone (`NavigationStack`), menus, dialogs, notifications with their permission, presses and the icon's badge (`rune-notify`), the push address on iPhone (`App::on_remote_notification_token`), Keychain storage, incoming links, and a way to render a screen with no window and to replay input in a real one. Once the pin reaches Rune's `7f79b8aab` (#627) it also gives a bottom sheet and swipe actions on a row (`Sheet`, `SwipeRow`), kit components that follow the device's text size (`Kit::with_text_scale`, fed by the system's setting on iPhone and the Mac), a picker for the photo library (`Tx::pick_photos`), and a count on the Dock icon that stays after the last window closes (`rune::taskbar::set_app_badge`). Dates and times in the device's zone are Rune's (`rune_core::time::LocalTime`).

What it does not, and the app builds:

| Gap | Where it is built |
|---|---|
| The push address on the Mac | `platform` |
| Passkeys | `platform` |
| An HTTP client, and pictures loaded from the console (Rune's `ImageCache::url` fetches only on the web; the app fetches the bytes and calls `ImageCache::load`) | The client |
| Pull to refresh on iPhone | Home |
| A conversation view that stays at the newest post | The thread |

A gap Rune should own is raised with Rune as an issue; Rune takes no pull requests. An issue is public and goes out under the owner's name, so its text is shown to the owner first. A ticket that the gap blocks waits 48 hours from the issue's filing, held, since Rune most often ships a fix within a day; when the hold ends with no fix shipped, the ticket builds the app's own way around the gap. When Rune ships what an issue asked for, the app takes Rune's and removes its own: the stack of screens was the first: the app built its own before Rune hadThe pin moves forward every day, and at once when a Rune issue the app raised is closed as shipped. Design files each move as a small ticket, run with the pin-bump script `app/bump-rune.py`, that changes nothing but the pin and what the move breaks; a move that breaks more than the build parks with what broke instead of growing. Each move goes first in the app merge train, so the app tickets in it take the move, not the other way round. Rune merges hundreds of commits a day, so a move a week spans over a thousand, and its PR kept colliding with the app tickets merging around it: the 12-14 move was closed after 9 repairs. Rejected: a move every week, which held each shipped Rune fix for up to a week and made each move large; and moving only when a feature is needed, which is how the pin fell 1,671 commits behind by 2026-12-12 while three of its gaps had shipped.osts a Mac build a day mostly to learn nothing; and moving only when a feature is needed, which is how the pin fell 1,671 commits behind by 2026-12-12 while three of its gaps had shipped.

On iPhone the app takes its push address through Rune's hook and changes nothing of Rune's. Rune has no such hook on the Mac, and the Mac delivers the address only to the application's delegate, which is Rune's: there the app adds the two methods to that class, the one place it changes Rune from outside. It breaks if Rune renames the class or implements either method. On the Mac the app checks for both at start and says so in its log and on its Notifications sheet, and the bump of a pin runs the check. The check is `yard-app --start-check`, which exits 0 when Rune's delegate can take both methods and 1 when it cannot; `app/bump-rune.py` runs it once any file under `app/src/` names the flag, and only after a host build of that bump passed. A bump is complete only when run on a Mac, since the two iPhone builds and this check need one; elsewhere the script exits 3. Rejected: keeping the app's own methods on iPhone beside Rune's hook, which Rune's delegate now implements itself.

The app's own flags sit beside `--start-check` and Rune's `--text-scale`; `app/src/flags.rs` reads them and leaves every other argument to Rune. Arguments are read as OS strings, so a directory whose name is not UTF-8 is kept as it is. `yard-app --data-dir <dir>` keeps the prefs, pictures and attached files under `<dir>` and never opens the default directory. An empty `<dir>` (an unset shell variable) exits 2 with "--data-dir needs a directory" before anything is read or written; a relative `<dir>` is made absolute against the current directory once, at start. It may read the signed-in session from the Keychain but writes no credential: a sign-in in such a copy lasts until it quits. A copy started this way runs beside the owner's copy without touching it. `yard-app --measure-state <hidden|minimised|scrolling>` starts as usual, waits for Home's first read, then puts its own window in that state and stays there. It prints `yard-app: measuring <state>` to stderr only once the state is seen, so a script that starts measuring on that line does not sample early: `hidden` after Rune's visibility callback reports the window gone, `minimised` once `AppHandle::is_minimized` answers true (polled every 0.1 s), `scrolling` after the first glide is queued. An unknown state, or either flag with no value, exits 2. They exist so a job can measure the app (`app-footprint.md`, How to measure) with no key press and no Accessibility permission.

`hidden` is a window hide: `AppHandle::hide` orders out the one window. It is not Command-H (`NSApplication hide:`), which hides every window of the app and makes the app inactive; Rune has no call for that. For a one-window app the two leave the same window ordered out, UNVERIFIED that they cost the same, so the hidden row of `app-footprint.md` stays OPEN until the whole-app hide exists and is measured. UNVERIFIED: whether Rune's timer wake-ups keep firing while the window is hidden or minimised; the hidden line does not depend on them, the minimised line does, and t-826 checks both on the Mac.

`scrolling` opens the listed channel with the most open threads, waits for its list to be laid out and its threads read, and glides it from its foot to its top and back every 5 seconds; a trip turns round only once every older page is read and the list is at its top. When that list is no taller than its view, it tries the next channel, longest first. When none is taller than its view, so no channel scrolls, it prints `yard-app: measuring scrolling: unavailable, no list scrolls` and exits 3 without measuring (D-763-2). The live step-4 run is t-826's (D-763-1).

Rune issue for the owner to read before it goes out (not filed; the coordinator shows it to the owner and files it, and t-763 links it). Title: "Expose a whole-app hide (`NSApplication hide:`)". Body: "`AppHandle::hide` orders out one window. There is no call for `NSApplication hide:`, which is what Command-H runs: it hides every window of the app at once, makes the app inactive, and shows it again when the Dock icon is clicked. An app cannot put itself in the state a user's Command-H puts it in, so a job that measures the app hidden has to measure a window hide, which may cost differently (swap chains, timers, activation policy). Ask: `AppHandle::hide_app()` (and a way to unhide), applied on the main thread after the handler as `hide` is, and, for a headless runtime, a latched record that it was asked, as `Tx::minimize` is latched, so an app's test can see the request. A window hide is not enough because the question is what the app costs in the state a person puts it in." OPEN until filed.

## Thread and post controls

What each control does is `console-api.md`'s: The thread's bar, A post's actions and Quoting a part of a post. This section says how the app reaches them on each platform. The sheet is Rune's `Sheet`, the swipe's tray Rune's `SwipeRow` and the long press and right click its context menu. The app builds only the swipe's gesture, below, since Rune's commits only past a share of the row's width.

- A thread's actions are Rename, Move, Summarise and Unsubscribe, in ⋯: a sheet of rows on iPhone and a menu on the Mac. Rename changes the title only after the console takes it; a refused write leaves the title as it was. Summarise, with a summary that already covers the newest post, shows it under the bar without asking and the row reads "Hide summary"; with none, or one behind the newest post, it asks for a new one and shows that. Threads never close and are never muted, so the app has no Done, Reopen or Mute, and no swipe on a row.
- A row in a list opens that thread's ⋯ actions on a long press, and on the Mac on a right click too (`on_secondary_press`, as the post's own).
- On iPhone a post has no visible Reply control. A swipe right on it replies, on a thread's post, a channel entry's root and a Direct message alike (t-1017, D-1017-1). It commits at 64 points of travel: the haptic fires there, and a release past it replies. A release moving right at 600 points a second or more replies at any travel from 16 points, a flick, with the haptic at the release. The gesture counts only while horizontal, its travel at least twice as wide as tall; a swipe left and a mostly vertical drag do nothing, so a list's scroll stays a scroll. The three numbers are named constants side by side in `app/src/ui/post_actions.rs` (`SWIPE_COMMIT`, `SWIPE_FLICK_SPEED`, `SWIPE_FLICK_MIN`), to be tuned once the owner has tried them. While the finger moves right the row slides by as much over the Reply of Rune's tray. Rejected: Rune's full swipe, which arms at the larger of a quarter of the row's width and the tray's width plus 24 points (about 100 points on a phone) and on a flick only opens the tray. A long press opens a sheet: the reaction row above the rows that `console-api.md` gives, Reply and Copy text among them. On a thread's root in an ordinary thread the swipe does nothing, but the row keeps its long press: Rune attaches the context menu only to a row with an action, so the root carries a disabled Reply 0.01 points wide.
- On the Mac, Reply shows on a post while the pointer is over it or it has focus. A right click or the menu key opens the post's menu, Reply and Copy text among its rows.
- Rune issue for the owner to read before it goes out (not filed; the owner files it, and t-1017 links it). Title: "SwipeRow: a full-swipe commit distance in points, and a flick that commits". Body: "`SwipeConfig::full_swipe_fraction` is clamped to at least 0.25 of the row's width, and `SwipeRowBounds::full_swipe_distance` adds a floor of the tray's width plus 24 points, so on a 390-point phone row a full swipe arms at about 100 points at best. Messaging apps commit a swipe-to-reply at about 64 points, and on a quick flick of any length; `flick_velocity` only snaps the tray open. Ask: a `full_swipe_distance` in points on `SwipeConfig` that, when set, replaces the fraction and the tray floor, and a flick option that commits the first action on a release at or above a velocity once the travel passes a minimum, with the haptic at the commit." When it ships, the app can drop its own gesture for Rune's. OPEN until filed.
- Reply quotes the post, and the reply carries `reply_to`. A thread's root has no Reply in the swipe, sheet, hover bar or menu, except in a Direct conversation (`console-api.md`, "The root").
- Selecting text in one post offers Quote beside the selected lines (`Cx::selection_rects`), not the post: on iPhone just below the last line, on the Mac just above the first, and in the right-click menu. Quote on a thread's root makes the reply answer the root. Share sends the selected text or the whole post however long, as a quote: the 2,000 byte cut is of what is written into the reply box. A channel entry's root is cut at 600 bytes by the read, so Copy text, Share and Forward fetch the whole post first. Two taps on a reaction chip are written one after the other, in the order tapped. Add reaction offers every emoji of Unicode's list, skin tones included when searched.
- Each write and each platform's way in has a test.

## Links in a post

What a post's text links to. `console-api.md` gives `#<post id>` and `t-<n>` (The owner as a participant); this section is the app's whole list. Nothing inside a code span, a code block or a link's own text is linked. A reference opens where the thing lives, not in the screen the press came from: a post of a ticket's thread opens in that thread even from a Direct conversation.

| In the text | Opens |
|---|---|
| `#<n>`, digits only, not after a letter, digit, `/`, `#`, `@`, `.` or `-` | The thread holding post `<n>`, scrolled to it, with the post marked for 2 seconds. `GET /api/topics/{id}` takes any post of a thread and names the root. A 404 opens a page reading "No post #<n>" with Back |
| `PR #<n>`, `pull request #<n>`, `issue #<n>`, `<owner>/<repo>#<n>` | GitHub in the system browser, not a post: `https://github.com/<repo>/pull/<n>`, or `/issues/<n>` for an issue. `<repo>` is the one written, else the thread's ticket's repo, else the post's `repo`. With none of those the text stays text |
| `t-<n>` | That ticket's page, as `console-api.md` gives, with its "No ticket t-<n>" page for a 404 |
| `D-<t>-<n>` | Ticket `t-<t>`'s page, scrolled to that decision. A decision the page does not list opens the ticket's page at the top |
| `#<slug>`, a letter first | That channel, when the channel list the app has loaded holds the slug, hidden channels included; otherwise text, never a not-found screen |
| `@<role>` | Direct with that role, when the role is in the roles the app has loaded; otherwise text |
| A URL, `https://` or `http://` | The system browser, sending no referrer |

Left as text, because the app has nothing to open for them: commit hashes, file paths and `path:line`, `DECISION-<x>-<n>` names, and the web page's own addresses.

Copy link on a post copies `#<post id>`, which links again wherever it is pasted into a post. `console-api.md`'s Copy link row, which copies an address, is the web page's; the app has no address of its own to copy.

Each row has a test of its match and of where a press goes, including `PR #<n>` not opening post `<n>`, a reference in a code span staying text, and a post of another thread opening in its own thread.

## Glyphs and words on buttons

A button whose action every phone user knows is a glyph, on iPhone and on the Mac. A button that answers, confirms or changes something keeps its words.

| Action | Glyph |
|---|---|
| Send | an arrow pointing up |
| Back | a chevron pointing left |
| Attach, and Photo and File behind it | + opening its menu (The box on iPhone); the menu's rows keep their words |
| Previous and Next, in search's bar | chevrons pointing up and down |
| Close | × |
| Retry, on a file or image that failed | a circular arrow |
| Search and Settings | a magnifier and a gear |

- Words stay on a card's answers and options, on Answer, and on Sign in and Cancel. A glyph there would hide what is being agreed to or sent.
- Every glyph is drawn in the mock's style: a 24-unit outline with a stroke of 2 and round ends, at 20 to 22px in the text's colour, from the same folder as the tab icons. A glyph is never a text character such as ⚙, ×, ⋯ or ›: those draw at the text's size, too small to see or hit. The same holds for marks that are not buttons, such as a row's › and a ✓.
- Every glyph keeps its action's name as its VoiceOver label, shows it as a tooltip on the Mac while the pointer rests on it, and has a target of at least 44 by 44 points.

## On the Mac

The menu bar is Rune's `native_menu`, with the standard items and these commands (D-307-1). The menu shows each key. A command that cannot run on the screen drawn is disabled.

| Command | Key | What it does |
|---|---|---|
| New thread | Command-N | In a channel or a role's page, focuses its new-thread box. On Home, Inbox and System, opens General with its box focused; that box reads "New thread" (console-api.md, the composer) and sends to General. Home's "+" under 900 points instead asks for the place first (D-1097-1): a menu of the channels the box's `#` panel lists before letters are typed, in its order, then General, hidden channels left out. Picking one opens that channel with its box focused, and since the place is chosen the box reads "New thread in #<slug>" or "New thread in General", as a channel's own box does. "No other screen offers it" is about controls on the screen; a menu command is not one. |
| Next thread, Previous thread | Option-Down, Option-Up | Walks the list the open thread was reached from (a channel, a role's page or Inbox), the list Back returns to. With no thread open, opens the first thread of the list on screen. Neither wraps. Disabled on Home and System, which hold no list of threads. |
| Next thread that needs you | Option-Shift-Down | Opens the next Needs you entry that opens a thread, in Needs you order, from the open thread's place, wrapping at the end. Ticket pages are skipped. With none left it does nothing, and VoiceOver hears "Nothing needs you". |
| Reply | Command-R | Focuses the open thread's reply box, with the selected post quoted above it, else the last post that is not an event: the reply carries `reply_to`, and Clear on the quote drops it. A thread's root is not quoted (console-api.md, "The root"), so a thread of one post is answered whole. The app has no post selection yet, so the last post is the one quoted. |
| Find in thread | Command-F | Opens the find bar with a field. Return finds what it holds by console-api.md (What is searched and how), over the thread's posts and title, with search's marks, "2 of 4", Previous, Next and Close; Return again goes to the next match. A query over 200 bytes is not sent: the count reads "Find is limited to 200 bytes". With the bar open, Command-F focuses the field and selects its text. A thread opened from search opens the bar with the search's words in the field. |
| Back | Command-[ | Goes back one screen. On a wide window, from a place reached from another place, it goes back to that place, which opens with the thread it kept (A place keeps its thread, below). |
| Search | Command-K | Opens search. |
| Settings | Command-comma | Opens Settings. |
| Larger text, Smaller text | Command-=, Command-minus | Moves the text size one step up or down (Text size). Command-Shift-= (Command-+) is Larger text too. At the top or bottom step the command is disabled. |
| Actual size | Command-0 | Puts the text size back to its default. |

- The window remembers its size and place between launches.
- The window has two boundaries that drag (D-735-1): the left column's edge, from 180 to 340 points, and the line between a channel and its thread, with the channel at least 320 points and the thread at least 460. The app has no inner rail, so console-api.md's 240 to 520 point rail rule is not built here. A thread card starts at 560 points when that fits (console-api.md, Two cards; t-1016).
- The thread sits beside its channel while the left column's current width plus 320 plus 460 plus the 16 points of the cards' gaps fits the window (1096 points at the default left column); otherwise the thread covers the channel and the left column stays (console-api.md, A narrow window). A kept width that no longer fits is narrowed for drawing and kept as stored, so widening the window brings it back.
- From 900 points each content pane (a channel, a thread, Tickets, a ticket, System, Reports, Settings, Inbox) is a card (console-api.md, A card; t-1016): an 8-point gap to the window and to the next card, a hairline border, corners of 14, and a 52-point header row with the title at 17, one quiet line and the controls at the right. The line under the header is drawn only while the pane's content is scrolled off its top; a pane with no scrolling content has none. Every pane's header holds a quiet line: a channel its counts, a thread its place, Tickets how many rows it shows, a ticket its title, Reports how many reports it lists, a report its kind (and repo), Settings what it covers, Inbox "<n> need you, <m> unread", as the main pane and as the column drawn before a place is picked (t-1035). System keeps its own head. A pane with two scrolling areas, as a ticket's page and its facts, shows the line while either is scrolled. Settings' sub-pages keep their own 48-point heads inside the card. Under 900 points and on iPhone no pane is a card and nothing changes. The left column stays flat.
- A thread's rail (console-api.md, The thread's rail) is never a pane beside the thread, so the window gains no third pane and no boundary (D-795-1). On the Mac the rail is a 360 point panel that drops under the thread's bar from its own glyph there, a panel with the amber count of "Waiting on you", at most 72% of the window's height and scrolling inside. The glyph, Escape or a press outside it closes it, and it does not resize. Under 900 points the first line of the thread's ⋯ sheet, "Thread details" with the count, opens the rail as a full sheet; Summary is drawn under the thread's bar when Summarise shows it (Thread and post controls), not in the rail. On the shelf lists the thread's own items from its read's `shelf`, a pinned one marked Pinned and a ticket with its id, each opening its file, link or ticket; questions come from the thread's posts and tickets from `refs[]`.
- The shelf (console-api.md, The channel's shelf; t-1042) is drawn. From 900 points the channel's Shelf glyph opens it as the right pane's card, where a thread goes, and shows pressed while it is on top; under 900 the channel's More holds Shelf, which pushes it as a screen of its own, so a hidden channel on the phone keeps More. It reads `GET /api/works/<slug>/shelf` (`/api/general/shelf` for General) and draws Pinned, Tickets and "From threads, newest first", leaving out an empty section, and a line saying nothing is on the shelf when all three are empty. A row opens its file, link or ticket; a thread opened from the shelf goes over it, and Back returns to it. Each row's ⋯ holds Pin or Unpin and "Remove from shelf", which send their writes and read the shelf again. "Put on shelf" is a glyph in a ticket page's header and a line in a post's ⋯ when the post holds a link (its first link, with a Markdown link's text as the title, else the address); it asks for a channel, the current one first, and puts the ticket or the link there.
- A place keeps its thread (D-1004-1). A place is a channel, a role's page or Direct conversation, Needs you, System, Tickets or a page not built yet. Each keeps its own open thread for the session.
  - Every move to another place closes the open thread: another channel, a role's page or Direct conversation, Inbox, Needs you, Home, System, Tickets, a ticket page, and Search when a result is picked. The new place opens with no thread, unless the move opens a thread.
  - Choosing the place already on screen keeps the thread. What opens over the window without changing place keeps it too: the Settings sheet, the Command-K panel while it is open, menus and popovers.
  - Going back to a place, by Back or by choosing it again, reopens the thread it had open, scrolled where it was, as Slack does.
  - A thread belongs to its own home: its channel, or the role's page or Direct conversation for a thread with no channel. Opening it by any route (a link to a thread or a post, a notification, search, a card's "Ask <role>", or Next thread that needs you) goes to its home with the thread open beside it, and that is the thread kept for that place. Going to the open thread's own home, such as by the place in its bar, keeps it open beside it. A result picked in search leaves the main column to the thread's home; Command-K then shows the panel again as it was, with its words and results.
  - The one exception is Next and Previous thread (Option-Down, Option-Up), which walk the list on screen: they keep the current place and swap only the thread.
  - On iPhone, screens stack and one shows at a time: another place shows with no thread over it, and Back from it goes to Home, not to the thread left. Kept threads and Back between places are the wide window's.
- The app keeps running with its window closed, and shows the Needs you count on its Dock icon (`rune::taskbar::set_app_badge`): `nav.needs_you` with `pending_answers`. While the window is closed the app reads nav on Home's interval, so the count stays current; it stops when the app quits.

### Text size

The app has its own text size, on iPhone and the Mac, set in Settings, What you see, "Text size", and on the Mac by the menu's Larger text, Smaller text and Actual size.

| Item | Rule |
|---|---|
| The steps | 85%, 100%, 115%, 130%, 150%, 175% and 200% of the kit's sizes. The default is 115% on the Mac, which draws the kit's 13 pt rows at 15 pt, and 100% on iPhone |
| With the device's size | It multiplies the device's own text size (`Kit::with_text_scale`), so a larger system setting still makes text larger. The kit's range of 0.5 to 3.0 holds the device's size as set, not its product with the step: past 3.0 the type grows by the rest, so the system's largest at the Mac's 115% draws at 3.45 |
| What it scales | Every text: rows, labels, headers, tables and posts. Spacing follows the kit's text-scaled metrics. Icons and the window's chrome do not change |
| Where it is kept | On the device, as the window's size is, and kept between launches. It is not sent to `yardd`, so the phone and the Mac each keep their own |
| The Settings row | "Text size", its value as a percentage, opening a screen with the seven steps as a list, the current one checked, and a line of sample text drawn at the step under the pointer or the selection. "Actual size" resets it |
| Layouts | A layout that changes with text size, such as a wide table that gives way to cards, decides by whether its content fits at the size drawn, never by a fixed scale |

## Accessibility

- Every control has a name and a role in the accessibility tree. A test walks the tree of each screen and fails on an unnamed control.
- Text follows the device's text size at each step up to the largest, with no clipped control. The app builds its kit with `Kit::with_text_scale` from the system's setting, and rendered tests at three sizes use the headless `--text-scale` flag.
- Every pane that scrolls shows a scroll bar as the device's own do, following its setting. On the Mac that is System Settings, Appearance, "Show scroll bars": when it is "Automatically" or "When scrolling", a thin bar shows over the content while it scrolls and fades after; when it is "Always", the bar is always drawn and the content keeps clear of it. On the iPhone, the thin indicator shows while the content scrolls. The bar shows where the view is in the content and how much is left; on the Mac it can be dragged. No pane hides it.
- One pass with VoiceOver on each device is an owner step.

## Where the code lives

- `app/` at the root of the repository, a Cargo workspace of its own, so building `yardd` never builds Rune.
- `app/src/platform/` holds every call to an Apple API. The rest of the app is plain Rust and builds on Linux and on the Mac, so an app ticket runs on any lane host.
- The app speaks JSON to `yardd` and shares no crate with it. The contract is the document.
- Nothing that names a person, a team, a device or a host is committed. The console's address is typed at first launch (Setting up the address). Signing settings are a file outside the repository (Install).

## How it is checked

- Every screen has a test that renders it with no window from the console's fixtures and compares the result. A test that presses, types or scrolls replays that input with no window too. These run on any lane host, Mac or Linux, and in CI, and they are the whole of what a lane must pass.
- No done-when line needs a real window from a lane: a lane's shell may have no screen to open one on. A real window is looked at in an owner step, or by a role in its own session.
- The repository's check command covers `app/` as well as `yard/`, so a lane's gate compiles and tests the app. The CI job for `app/` runs on every pull request, ends early when nothing under `app/` changed, and is a required check.
- Nothing can press a control on an iPhone or in its simulator from a script. Each ticket that needs a hand on the phone names an owner step, and parks for it.

## Budget

The Mac app's memory and idle CPU, measured as `app-footprint.md` says, stay within these. A screen or change that crosses a line is fixed, or the line is raised here with the reason, in the same PR. The numbers come from the first measurement (`app-footprint.md`, 2026-12-13): 121 MB at rest, three quarters of it the window's drawing surfaces.

| State | Physical footprint | CPU, averaged over a minute |
|---|---|---|
| At rest, window open, a window filling a 16-inch Retina screen | 140 MB | 1% |
| After an hour of normal use, the same window | 200 MB (OPEN: provisional until t-1014 measures it) | 1% |
| Hidden, a window hide (`--measure-state hidden`) | 80 MB: measured 67 MB, one drawing surface kept (`app-footprint.md`, Hidden and minimised). Lowered to 40 MB once Rune releases it (t-924) | 0.5%: measured 0.02% |
| Minimised | 120 MB: measured 99 MB, two drawing surfaces kept. Lowered to 40 MB once Rune releases them (t-924) | 0.5%: measured 0.02% |
| Hidden by Command-H | OPEN: Rune has no whole-app hide yet (The toolkit); measured once it ships | OPEN |

The footprint is `footprint -p`, the number Activity Monitor shows; resident size is not the measure, since most of the footprint sits compressed. Rejected: a budget on resident size, which moves with the system's memory pressure and not with the app. Rejected: a budget on `Physical footprint (peak)`, which counts driver-side GPU memory the app does not allocate and the driver releases within seconds (`app-footprint.md`, Peak over the hour).

## Setting up the address

At first launch the app shows one field: the console's address.

- A bare host is read as `https://`, and only the origin is kept.
- An address the field cannot use stays in the field with one line: "Type the console's address" when it is empty, "The address must start with https" for `http://` or any other scheme, and "That is not an address" when no host is left.
- The address is kept once `GET <origin>/api/nav` answers 200 with the nav read within 10 seconds. Otherwise the field stays, with "Could not reach Yard at <origin>" or "That address did not answer as Yard".
- When the address passes but cannot be saved, the field stays with "Could not save the address", and the address kept before, if any, is kept.
- When a write to the app's settings fails (a full or read-only disk), a send still goes out and its read-back still works for this run: what the settings keep is held in memory until the app quits. A thread's reply box shows one line above it, "Could not save to this device: drafts are not kept if the app quits.", until a write succeeds (D-605-1).
- The typed address: the field shows these lines and no others: "Type the console's address", "The address must start with https", "That is not an address", "Could not reach Yard at <origin>", "That address did not answer as Yard" and "Could not save the address".
- On a later launch Home opens at once. When its read fails it shows "Try again" and "Change address". A kept address is replaced only by one that passes. "Change address" is also at the foot of Settings.

## Sign-in

The app signs in with the passkey the console already holds. Reads need no sign-in, as on the page.

- The app asks `POST /auth/login/options`, has the device produce the assertion, and posts it as the page does. A signed write uses `POST /auth/challenge` the same way.
- `yardd` answers a sign-in from the app with a session token. The app keeps it in the Keychain and sends it as `Authorization: Bearer`. A request that carries one is not held to the `Origin` rule, which exists for browsers; every other rule on a write stands.
- A device lets an app use a passkey for a site only when the site names the app. `yardd` serves `/.well-known/apple-app-site-association`, listing the identifiers in `[console] app_ids`, a kept setting with no default.
- That file is normally fetched through the platform maker's servers, which cannot reach a console on a tailnet. The app's entitlement names the console's host with `?mode=developer`, which makes the device fetch it directly. Apple's documentation: "only apps that you sign with a development profile can use developer mode, and users must opt-in on any device they use." This is why the app is installed signed for development.
- The device must be on the tailnet to fetch that file and to sign in. A notification still arrives off it, since the push service is not on the tailnet.
- Both capabilities the app needs, push and associated domains, need a paid Apple developer membership; a free team has neither.
- Every write the app sends carries `Origin` set to the console's origin (the address the app was given), and the two sign-in requests carry no token, so they are held to the `Origin` rule: without it, a write with no session is answered 403 before `yardd` can say `sign_in`, and the sheet would never open. A write that carries a live session's token is not held to the rule. The app drops the token it holds for the console before signing in, since a token that is no longer a live session is refused on every request.
- A token is bound to the origin it was given by: the app sends it only on requests to that origin, so a console's token is never sent to another, whatever order a restore and an address change come in.
- The token is kept in the Keychain, which holds one credential per service, so each console has a service of its own, `dev.yard.app.session:<origin>`, with the origin as its account. Signing in to a second console leaves the first's token where it was. At launch, and when the address changes, the app sends the token kept for that origin, and none when there is none. If the Keychain refuses the token, sign-in has not worked: the sheet stays and says so, and the app holds no token that the Keychain does not.
- A write is sent through the sheet only on 401 `sign_in`. A 401 `assertion_required` or `challenge_required` is the console's refusal of that write, and shows as "Not sent: <the console's words>"; signing in again would not answer it.

### What each device does

Written from Apple's documentation, then rewritten from the owner's sign-in on each device on 2026-12-11, run against `main` at 73433a72 (t-522).

- iPhone: developer mode for associated domains works for an app signed with a development profile, once switched on under Settings, Developer, Associated Domains Development. Seen on an iPhone: the app installed with `install.py iphone` signed in with its passkey, and `yardd` accepted the assertion.
- Mac: developer mode works the same way, and is switched on with `sudo swcutil developer-mode -e true`. That needs an administrator, so it is the owner's own act. Seen on a Mac: with developer mode switched on, the app installed with `install.py mac` signed in with its passkey, and `yardd` accepted the assertion.
- Port: the entry names a host and no port, so the console is served on port 443 of its host (`tailscale serve`); the install script refuses a `console_host` with a port. Seen on an iPhone and a Mac: both signed in against that entry.
- Origin in the assertion: the device writes `https://<rp_id>`, the console's origin on port 443, into the assertion's client data, which is what `yardd` checks. Seen on an iPhone and a Mac: `yardd` logged `(its origin: "https://<rp_id>")` for each, the bare `rp_id` with no port (the next bullet).
- The origin in the app's assertion is `https://<rp_id>`, with no port: Apple's platform ties the app to the domain, not to a page, so it never writes `[console] origin`'s port. Seen on a device on 2026-12-11: the app's sign-in on an iPhone was accepted, and `yardd` logged `console passkey: assertion accepted (its origin: "https://<rp_id>")`, the bare `rp_id`. (An earlier run on an iPhone was refused as not `[console] origin`; the log line did not then name the origin.) `yardd` logs the origin of every assertion it checks, accepted or refused, as `(its origin: ...)`. `yardd` allows `https://<rp_id>` only when finishing a sign-in that asks for a token (`"token": true`) or an enrolment (`POST /auth/enrol`, whose client data holds the origin; its options request carries none), and only while `[console] app_ids` is set (D-790-1). Enrolment from that origin widens nothing that matters: it still needs a one-time code that only `yard owner enroll` on the host makes, and the app's link to `rp_id` is already checked through its associated domain. While `app_ids` is empty an enrolment from `https://<rp_id>` is refused as before. A cookie sign-in, registration from the console's page and the step-up check stay held to `[console] origin` alone, and the sign-in's begin request stays under the `Origin` rule, so a page at `https://<rp_id>` gets no challenge to sign.

The owner signed in once on each device; on the Mac, the owner first ran `sudo swcutil developer-mode -e true`. Had the Mac not signed in, the iPhone's part would have merged alone and the Mac's sheet would read "Sign-in on this Mac is not ready yet. Use the console in a browser to write.", with one button, "Close". The Mac signed in, so its sheet is the same as the iPhone's.

### The sign-in sheet

- It opens when a write is answered 401 `sign_in`. Title "Sign in to Yard", the line "Use your passkey to continue.", and the buttons "Sign in" and "Cancel", with "Enrol with a code" under them. That button is always offered: a device cannot know whether another device's passkey syncs to it, so one rule covers a device with no passkey and a device whose passkey is not among the others.
- "Sign in" asks `POST /auth/login/options` and then the device: the sign-in route above, which `console-api.md` (Sign in) gives. `POST /auth/challenge` is not used here: it is the signed write's route (Each signed write) and answers 401 `sign_in` to a request with no live session (`console-api.md`), so it cannot start one.
- The owner cancels the device's prompt: the sheet stays, with "Sign-in was cancelled."
- 409: "No passkey is registered for Yard yet.", and "Sign in" is not offered; "Enrol with a code" is.
- 503: "Yard cannot sign you in right now. Try again in a moment."
- No answer: "Cannot reach Yard. Check that this device is on the tailnet."
- Success: the sheet closes and the write that was refused is sent once more, by itself, once. If that is also refused, nothing is sent again and "Not sent: sign in to Yard first" shows.
- "Cancel": the sheet closes, the draft is kept, and "Not sent: sign in to Yard first" shows. That line shows in no other case. A sign-in still waiting on the device's prompt when the owner cancels is ended with the sheet: its answer, when it comes, changes nothing, and a sheet opened since is not closed by it.
- Each failure line is announced to VoiceOver when it appears. The sheet's buttons are reached by the keyboard on the Mac.

### Enrol with a code

The app makes passkeys itself, so the console's enrol page is not needed to add one (D-790-1). The sheet opens from the sign-in sheet's "Enrol with a code" and from Settings' "Add a device"; the owner runs `yard owner enroll` on the host first, and the sheet says so.

- Title "Enrol with a code", the line "On the yard host, run `yard owner enroll --label <name>`, then type the code it prints.", one field, "Code", and the buttons "Enrol" and "Cancel". There is no label field: the label comes from `--label` on the host.
- "Enrol" does what the enrol page (`yard/console/enrol.js`) does: `POST /auth/enrol/options` with the code, the device's create call with the answer's `publicKey`, then `POST /auth/enrol` with the code and the new credential (`console-api.md`, Enrol). Both carry `Origin` set to the console's origin; the device writes `https://<rp_id>` into the credential's client data, which `yardd` takes while `[console] app_ids` is set (above). "Enrol" does nothing while the field is empty.
- A failure shows on one line under the field, is announced to VoiceOver, and the field keeps its text:
  - 401, the code is unknown, used or expired (`yardd` does not say which): "That code is wrong, used or expired. Run yard owner enroll for a new one."
  - 400, the credential did not verify: "This device's passkey wasn't accepted. Try again." The code stays good.
  - The owner cancels the device's prompt: no line; the sheet stays as it was.
  - 503: "Yard can't enrol right now. Try again in a minute."
  - No answer: "Can't reach yard. Check this device is on the tailnet."
  - Any other refusal: "Not enrolled: <the console's words>".
- The lines name `yard owner enroll` without code marks: the sheet draws plain text.
- After a passkey is added, from the sign-in sheet: the enrol sheet closes and the sign-in sheet, hidden under it meanwhile, shows again with the line "Passkey added. Sign in with it." and "Sign in" offered. Enrolling does not sign in, so no second device prompt comes unasked: the owner presses "Sign in", and the refused write is then sent once, as after any sign-in.
- After a passkey is added, from Settings: the sheet closes and the passkey list is read again, so the new row shows at once.
- "Cancel" closes the sheet and returns to where it was opened, as it was. An enrolment still waiting on the device when the owner cancels changes nothing when it lands.

Rejected: opening the console's sign-in page inside the app. A passkey prompt in an embedded page is the same check, with a web view added.

## Install

- A script builds the app, signs it and installs it: on the Mac into Applications, on the iPhone over the cable or the network. It reads one settings file outside the repository, `~/.config/yard/app/signing.toml` unless a flag or the environment names another: `team`, `bundle_id` and `console_host`, a `profile` path under `[mac]` and under `[iphone]` (read from the file's directory when not absolute), and optionally `identity` and `[iphone] device`. Before it builds it checks that each profile's identifier and team are the file's, and says which differs.
- Signing uses the owner's certificate and may stop on a Keychain prompt, so running the script is the owner's step until the owner says a role may. No lane signs.
- The script's first act is a preflight: the Rust targets for iOS and the simulator, the toolchain's version, and the settings file. It says what is missing and how to add it.
- The iPhone needs Developer Mode on and, under Developer in Settings, Associated Domains Development; the Mac needs its own developer mode for associated domains. The profile lasts a year. The app reads the profile inside its own bundle and shows the day it ends on its About sheet, and from 14 days before on Home as one line above the Needs you card that cannot be dismissed: "Profile ends in N days", then "Profile ended on" and the day. A build with no profile shows neither. About opens from "About Yard" in the Mac's menu and from the app's version at the foot of Settings. Rejected: the script writing the day into the build, a second source that goes stale; a warning that can be dismissed, for a day after which the app does not start.
- The first install on each device is an owner step: registering the device, the app identifier with push and associated domains, and the profile.

## Notifications

`console-api.md` (Notifications) decides what is sent and when. The app is one more kind of device under it.

The table is the unencrypted notification. An encrypted one adds the title and the buttons (Encrypted notifications, below).

| Item | In the app |
|---|---|
| Words | The role's name, and one of three fixed lines: "wants to run a command" for a permission card, "Test notification" for "Send a test" (whose role is `yard`), and "needs you" for every other, a thread-less alert to all and a record naming no thread included. Unencrypted, never the thread's title, never an alert's headline. Never the post's text or the command (D-301-1) |
| Opening | A press opens the thread. A notification with no thread (the test, an alert to all, a record naming no thread) opens the app at home |
| Buttons | Unencrypted, none: Allow and Deny are pressed on the card, in the app |
| Badge | The Needs you count, on the icon |
| On the Mac | The same, through the Mac's notification centre |

### Encrypted notifications

- They need a notification extension for the app, in Rust or as the Swift fallback. Until one is built, every notification is the unencrypted one.
- `yardd` encrypts the thread's title to a key the device registered, and the extension shows it. Where it cannot, the role-only line shows.
- A permission card's notification has "Allow once" and "Deny". Each needs the device unlocked, and each writes the answer as the card does.

`yardd` sends to Apple's push service with a key the owner places in its key directory: `[console] apns_key_file`, `apns_key_id`, `apns_team_id` and `apns_topic`, kept settings with no default. Apple's two push hosts join `[console] push_hosts`.

A device registered at development signing has an address only Apple's sandbox push host accepts, so a subscription records its `environment` and `yardd` picks the host by it.

The key is a credential. `yardd` does not load a key file that its group or others can read, and says so on System; the key and the tokens signed with it appear in no log, read or event; a signed token is renewed between 20 and 60 minutes after it was made (40).

While any of the four is unset, or the key file is refused, nothing is sent to an app device. The Notifications sheet reads "Push to the app is off: set <names> in [console]", naming each unset setting, in place of the app's device list, or the line System shows for a refused key file (`GET /api/push`, `app_off`). The key's path, its contents and any token never show.

A device that holds both the installed page and the app would be sent each notification twice, and `yardd` cannot tell that two subscriptions are one device. When notifications are turned on in the app, its sheet lists the devices and says to remove the page's entry for this one.

## Server

| Where | Change |
|---|---|
| `/auth/login` | A body with `"token": true` is answered with `"token"` and `"expires_at"` (Unix ms) and no cookie: a new session of the cookie's kind, ended by `session_days`, `POST /auth/logout` sent with it, and `yard owner revoke`. `Authorization: Bearer` is accepted wherever the session cookie is: a request with it is authenticated by it alone, the cookie unread; a live session's token is not held to the `Origin` rule, and any other value is 401 even with a good cookie. A role's or a worker's token is no console session, and a console session's token is unknown to `/v1/command` |
| `GET /.well-known/apple-app-site-association` | The `webcredentials` list from `[console] app_ids`, as `application/json` with no redirect; 404 while it is unset. Besides the hosts every path takes, `Host` may be the `rp_id` host bare or on port 443, so the file can be forwarded from port 443 when `origin` names another port (`console-api.md`, #115) |
| `POST /api/push/subscriptions` | Takes `{"kind": "apns", "token", "environment", "label"}` beside the Web Push form; `environment` is `sandbox` or `production` |
| Config | `[console] app_ids`, `apns_key_file`, `apns_key_id`, `apns_team_id`, `apns_topic`: kept settings |

## Direct

A role's page is one conversation (console-api.md, Direct). How the app draws it (t-844):

- The posts of the standing topic that `GET /api/direct/{role}` names in `standing` are the conversation's own messages, read from `GET /api/topics/{id}` and drawn in time order: the sender's mark and name, the time, the text and its files. A post with `thread` set is in a message's thread and is not drawn in the conversation (D-998-1). The standing topic's root, `yardd`'s opening note, is not drawn, and the standing topic is not drawn as an entry.
- A thread split out of the standing topic is an entry, with its root, its fold and its own thread screen, as on a channel. Its entry sits at its root's start time (`at`), the order the read gives, and does not move when the thread gets replies; a new reply shows as the fold's unread count, and Needs you or the role's own post in the conversation brings it to the owner's attention (D-844-1). A conversation whose old parts jumped about would be harder to read than a chat list.
- Every message has the same Reply as a post in a channel. Reply opens the message's thread screen (`GET /api/topics/{message}`), and the reply sent there carries `reply_to` and lands in that message's thread. Reply, from the swipe or the sheet, opens the thread with its box focused and empty: nothing of the message is pasted into it (t-1017). A standing message gets a fold once its thread has a reply, and pressing the fold opens the thread: a message whose thread has a post (the read's `threads`) is drawn as an entry, with its fold and its own thread screen, at the message's own place in time; later replies through the fold go to that thread. The composer at the foot still writes to the standing topic (D-998-1).
- A thread in a Direct conversation (its read has `direct_in`) has Move in its bar: a menu of General and the channels. Move sends `POST /api/topics/{message}/place`, which splits the thread out of the standing topic and places it; a failure shows in the bar as "Not moved" and why.
- A message's thread menu, on the Mac and the iPhone sheet, holds Move and Details. Rename, Summarise and Unsubscribe are left out, since they would act on the whole conversation (console-api.md, Direct). A message with a thread is drawn as an entry with its text in Markdown, as a message without one is, so its links work.
- The unread pill counts message threads and steps to the oldest root among them; Mark all read is unchanged.
- The page reads the standing topic with each read of its newest page, so a reply that lands there, and a message sent from the box (stored as a reply in the standing topic), shows at the foot of the conversation. A read that shows a post newer than the last one marked sends `POST /api/topics/{id}/seen` for it, since the conversation on screen shows it. On screen means visible to the owner (D-999-1): the list is at its foot, so the post is drawn within it, and the window is visible with the app in front. On the Mac the window is not minimised or hidden and the app is active; on iPhone the app is in the foreground. A post that arrives while the owner reads further up stays unread until they scroll to it; one that arrives while the window is hidden or the app is behind another stays unread until the window shows again with the list at its foot, and then the newest post drawn is marked seen. A post drawn at the foot while an earlier `seen` is out is told when that one answers. The standing topic is read on Home's 10 s clock together with the nav, so the nav can land first with that post counted unread: while the conversation is on screen at its foot and a post of it is drawn or about to be, the app keeps the role's count at what Home last drew, and it never goes up for that post. Once `seen` answers, the app reads the nav again, so the count and the bold in the sidebar and on Home drop at once and do not wait for Home's next read (t-999).
- The header's count is of the split threads; the standing topic and its message threads are not counted.
- A message of the conversation carries a post's actions as a thread's post does (Thread and post controls): on iPhone the swipe right and the long press's sheet with its reaction row, on the Mac the hover bar and the right-click menu, and reaction chips under it (t-1007). Reply on a message opens its thread, as above (D-998-1); Quote on selected text puts the quote into the box, which sends no `reply_to`, and focuses it, opening the box on iPhone.
- On iPhone a message's text is not selectable in the conversation, so selecting never competes with the swipe or the long press (D-1007-1): a long press anywhere on a message, text included, opens the reaction row and the sheet, and a swipe right anywhere on it replies. The sheet has Copy text, which copies the message's Markdown, and Select text, which shows the text selectable in a dialog with the system's selection handles, a Done button above it and the Quote control under it once some text is selected (console-api.md, Quoting a part of a post). Quote writes the box as above and returns to the conversation; Done and a tap outside return to it with nothing written. There is no double tap to select: it would fight with the tap that opens a link. On the Mac the text stays directly selectable and a right click opens the menu. Threads and channels are unchanged.

## A reply that is sent

- A reply that is sent belongs to the thread until it is known to have arrived. It is written to the app's saved state, beside the draft, before the request goes out, so it outlives the screen and the process: a screen of that thread opened again, or after a restart, starts with Send held and reads back, and a double post after a restart is the same fault as one after a reopen (console-api.md (A send that got no answer)).
- Nothing runs while no screen of the thread is open, with one exception: on the Mac, with the window closed, Home's read of nav goes on for the Dock count (On the Mac). A send with no answer only leaves the saved reply in place; the next screen of that thread sees it, holds Send and reads back at once, whether or not an answer ever arrived. An answer that does arrive with no screen open settles the saved reply by thread.

## How the app draws cards

- The form card of `console-cards.md` version 1, its six field kinds, buttons, starting values and 24 KB bound, under the options question card of console-api.md (The question card). A card above version 1, or with a field kind the app does not know, shows its `card_text` and "This card needs a newer Yard to draw it. Answer it in a reply." A `date` field is a text box that takes `YYYY-MM-DD`, or `YYYY-MM-DDTHH:MM` with `time`, until Rune's date picker can be drawn inside a card.
- A question has no expiry. Answered, it folds to one row: a tick (the answer's receipt tick), the question, the option chosen and Show.
- The cards `yardd` writes to the owner (console-api.md, One rule for every card to the owner) are drawn with their controls, as the page draws them: "Ask <role>", a park's "Let it continue" and "Hand to a role", each with its line on its effect, and an alert's "Dismiss", a text control at the right end of the card's header line, after the sender and time, with no border and no line on its effect (t-843). A card's text form stays under "Show the detail". How the app does it (t-761): "Ask <role>" opens the role's page with the card's first line quoted in its box, closing a thread that covers the main column, so the owner's next message starts the thread. "Let it continue" and "Hand to a role" open the ticket sheet's Unpark and Move to a role over the thread, and what the write said shows as a line under the card. A park that cannot simply continue (`park_offer`) draws Hand to a role and the line on why. Dismiss sends `POST /api/needs-you/dismiss` with the topic, reads "Dismissing…" while the write is out and does nothing if tapped again, then "Dismissed" once yardd answers ok. A refusal or failure reads "Not sent: <reason>" in its place, and the next tap reads "Dismiss" again (D-843-1 (3)).
- Needs you dismisses alerts by a swipe or by Select (console-api.md, Needs you, Dismiss; t-843, D-843-1). A row carries no Dismiss word. A row that can be dismissed, an alert, swipes left to show a Dismiss action, with Rune's list-row swipe actions; on the Mac a trackpad's two-finger swipe left over the row shows it, and a swipe right closes it. A question or a park has no swipe. "Select" in the heading puts an empty circle at the left of every alert's row, and a tap on a row fills or clears its circle; "Done" takes its place and leaves the mode. Every other row is inert while selecting, drawn in the secondary text colour. A bar with "Select all" on the left and "Dismiss <n>" on the right replaces the tab bar on iPhone; on the Mac it runs along the foot of the Needs you column, its full width. With none chosen it reads "Dismiss" and is disabled. A swipe's Dismiss or the bar's sends one write naming every topic, so all go or none do. While it is out the control reads "Dismissing…" and does nothing again. Each row yardd took shows "Dismissed" in its place for one second, then leaves the list, and Select's mode ends. On a refusal or failure a swiped row closes and shows "Not sent: <reason>" under its title until the next action on it; Select's bar shows "Not sent: <reason>" above its buttons, and the mode stays on with the same rows chosen, so "Dismiss <n>" again retries.
- The confirm card is one component, drawn in Settings under "The record", "Answers recorded for you" (console-api.md, Settings), and not on System; Needs you opens it there. The thread shows the recorded answer's event as the page does, with no card. A confirm card that is not pending stays drawn, with its state as a status tag (a filled label, not grey words that read as a button): `holds` "Holds", `used` "Confirmed", `retracted` "Not what I said", `expired` "Expired <time>", `ended` "Ended", `replaced` "Replaced by a later answer". One that holds keeps "Not what I said" and has no Confirm (console-api.md, `recorded_answers[].state`; its "End" is not built in the app); any other state has no buttons.
- How the cards write: an answer to a question goes out as a session write, and when the console refuses it as needing a challenge (a `keep_list` question: `challenge_required` or `assertion_required`) the app asks `POST /auth/challenge` for that request's method, path and body, then sends the same body again with `X-Yard-Challenge`, or with `X-Yard-Assertion` when the challenge asks for one. Confirm is always signed that way; "Not what I said" and a permission answer are session writes. The assertion is the device's passkey, the call sign-in uses: the app has it sign the challenge and sends the credential as `X-Yard-Assertion`. A card's write answered 401 `sign_in` (a form answer, a permission answer, a Confirm or a "Not what I said") opens the sign-in sheet and, once the owner has signed in, sends the same submission once more, as an option answer and a reply do; a second 401 shows "Not sent". A permission's command shows 4 lines, then "Show all", so Allow once and Deny sit close under it on a phone's first screen; nothing is pinned, and the buttons stay after the card's last line (D-788-1). Show all opens it in place, up to the 2,000 bytes the console sends; a command of 4 lines or fewer has no Show all. Its lines are counted at the width the card is laid out at, read from the layout, so a command that fits in 4 lines on a wide column offers no Show all where it would on a phone; until the card is first laid out it is judged at the smallest phone's width. Past that cut, with `input_more`, "Show all" reads the rest from `GET /api/permissions/{id}` and, until it has, the card says so; open, the card still shows at most the input's first 2,000 bytes, whichever read gave it. A number or a date is checked against its `min` and `max`, and a date against the calendar, before it is sent. An option answer carries the files attached in the reply box, as a reply does. An answer that gets no reply reads "Not sent" only once the next read shows its card still waiting, and a read that shows it taken clears the note and files it sent from the reply box, keeping what the owner wrote since; an option answer with no reply is kept with the app's settings until a read says, so leaving the thread or the app does not turn its note and files into a reply to send again; a Confirm or "Not what I said" is checked the same way against the system read, which Settings > Answers reads again on Home's schedule while it is open, and a check whose read fails stays uncertain (never "Not sent") until a read lands; a card the read shows answered, expired or closed loses its pick and its error.
- While the server sends `card` as a boolean, with no form card's read (`card`, `card_text`, `card_answer`), the app draws the post's text.

## Files on a post in the app

`console-api.md` (Files on a post) decides what a file may be and how it is served. The app draws and attaches files as follows.

- An image draws within the console's bounds and reserves its space. A press opens it at full size: a screen pushed on the stack, the image fitted, closed by Back and the back swipe. On iPhone a pinch zooms and a drag pans; on the Mac a trackpad pinch zooms.
- Another kind draws as a row. A press opens the viewer's address in the system's browser.
- The reply box and the new-thread box attach a photo, a file and a pasted image. On iPhone they come from the photo library and the Files picker through the box's + menu (The box on iPhone, t-777), and a pasted image from Paste in the system's edit menu (a long press in the text field). The app draws no paste button of its own and no paste workaround: Rune handles the paste the owner picks from that menu, and when iOS asks "Allow Paste?" the owner's Allow lands the text, or the image as a `pasted-1.png` chip, in the box (UNVERIFIED on a device until the first build on Rune's pin at or after `ed964b87`, Rune #7860 and PR 7862, is installed, D-782-8). On the Mac they come from a picker, a paste (image data or copied files) and a drop on the window. A pasted image is named `pasted-<n>.png`.
- A drop on the Mac goes to the box under the pointer. A drop elsewhere in the window goes to the open thread's reply box, else to the new-thread box, when one is on screen. With neither, nothing is attached, and a notice reads "Open a thread or a channel to attach files." for 4 seconds.
- Attached files belong to the draft. They are kept on the device with its text and picks through leaving the thread and a restart, and uploaded only on Send, each chip showing progress. The post is written once every upload succeeds. A failed upload keeps the post unsent, with Retry on its chip.
- The page uploads a file when it is picked; the app waits for Send. `yardd` drops an upload not put on a post within an hour, and a draft on the device can wait longer than that.

## The box on iPhone

The reply box and the new-thread box on iPhone take the whole width, so the text has room. Its controls are icons, and Photo and File sit in a + menu.

| State | What shows |
|---|---|
| Not focused | One capsule the width of the screen, with a hairline border and a soft shadow, floating above the tab bar. At its left, + in a filled grey circle; then the text field with the placeholder "Message <name>"; at its right end Send as an arrow icon once it holds text or a file, and nothing while it is empty. A draft longer than one line shows its first line, cut with an ellipsis |
| Focused | The box grows upward into a card the width of the screen. The text field is on top, at full width, and grows as text is typed, up to 40% of the screen's height. Under it is one row of controls: + at the left and Send at the right as an arrow icon, dimmed while the box holds no text and no file. The tab bar is hidden while the keyboard is up: for this box, and for any other field, such as Search's, so it never floats over the keyboard (t-788) |
| Leaving the card | A tap outside the card, a scroll of the thread or channel, or the keyboard's own dismissal ends focus and returns the box to its one row. The draft, its text and its files, stays |
| The + menu | Rune's menu, anchored to +: "Photo" (the photo library) and "File" (the Files picker). A later attach source joins this menu, not the row |
| Attached files | Their chips show above the box in both states: above the one row, and inside the card above the text field |

- Every control in the row is an icon of 22px with a target of at least 44 by 44 points, and a VoiceOver label: "Attach" and "Send".
- The Mac's box is described in The box on the Mac. iPhone keeps a plain text field: it has no formatting row.

## The box on the Mac

The reply box and the new-thread box on the Mac format text as it is typed, as a chat app's box does, and send Markdown. The field is Rune's rich text field (`rune-edit`, `TextEdit::rich`); the app patches nothing in Rune.

The box is one rounded rectangle (radius 22, padding 2, hairline border, the sheet colour) the width of the pane, in three rows:

| Row | What it holds |
|---|---|
| Formatting | Bold, Italic, Strikethrough; Link; Numbered list, Bulleted list; Quote; Code, Code block. Icons of 16px in groups split by a hairline, each with a tooltip naming its shortcut. A control whose mark covers the selection or the caret is drawn pressed |
| Text | The rich field, with the placeholder "New thread in #<slug>", "Message <Role>" or "Reply". It grows with its text up to 40% of the window's height (less the box's padding, from the window's height as last drawn), then scrolls |
| Controls | At the left: + (Attach, opening the picker), Aa (shows or hides the formatting row), the emoji button, @. At the right: Send as the up arrow, dimmed while the box holds no text and no file |

- The controls row has one inset at both ends (t-1055): +'s glyph sits 14 points in from the box's left border and its foot (the padding and +'s 44 point target around its 20 point glyph), and Send's filled 44 point square sits 14 points in from the right border and the foot. Send's corner radius is the box's less that inset, 8, so the two corners are concentric; the box's radius is 22 so that this stays above nought. Send's square sits 12 points higher than the glyphs' targets, which reach the padding; the padding is 2 points so the box grows by only those 12.
- Aa's choice is kept in the app's settings. The formatting row is shown at first.
- Shortcuts: Command-B, Command-I, Command-Shift-X (strikethrough), Command-Shift-U (link, with the selection as its text; Command-K stays search), Command-Shift-7 and Command-Shift-8 (numbered and bulleted list), Command-Shift-9 (quote), Command-E (code), Command-Option-Shift-C (code block). Return sends; Shift-Return starts a new line, and inside a list or a quote a new item or quote line (Lists and quotes, below). Tab moves focus from the text to Send, and Shift-Tab from the text back through the box's controls, as in any Mac form; Tab never inserts a character in plain text. The exceptions: inside a list item, Tab and Shift-Tab indent and outdent the item; inside a code block, Tab inserts a tab; with the @ list open, Tab picks the highlighted role.
- Link (D-938-1): the control and Command-Shift-U open a popover at the selection with two fields, Text and Link, Text filled from the selection. Return applies and Escape cancels. With no selection, an empty Text uses the URL as the text. With the caret in a link, the same popover edits it and adds Remove, which keeps the words and drops the link. A URL pasted over a selection makes the selection a link to it.
- Typed Markdown becomes formatting as it is typed: `**x**`, `_x_`, `~~x~~` and `` `x` `` when their closing mark is typed; `- `, `1. ` and `> ` at a line's start; three backticks on an empty line starts a code block. Command-Z right after undoes the conversion and keeps the typed characters.
- Lists and quotes (t-1000, D-1000-1). The new-line key is Shift-Return on the Mac and the keyboard's Return on iPhone, where Send is the button. The iPhone's box is plain text: Markdown typed stays as typed, and the same rules work on the text's own marks (`- `, `* `, `+ `, `1. `, `> `, indent by two spaces): Return on a marked line with text starts the next line with the mark (a number counts up); on an empty one it removes the mark (a nested one goes out two spaces first); Backspace right after a mark removes it and keeps the text.
  - `- `, `* ` and `1. ` at a line's start start a list item, and `> ` a quote, after a blank line or directly under a text line, as Markdown allows; the item is sent as a list. Typed at the start of an item or a quote line, a list mark of the other kind changes it (a bullet to a numbered item at the same level, a quote to an item) and `> ` makes an item a quote line; the item's own mark, or three backticks, stays text there.
  - The new-line key on an item or a quote line with text continues it: a new item, or a new quote line. On an empty item or empty quote line it ends the list or quote: the line becomes a plain line with no mark, and the caret stays on it. An empty nested item goes out one level first.
  - Backspace with the caret right after an item's or a quote line's mark removes the mark and keeps the text, on a plain line. On a nested item it goes out one level, as Shift-Tab does.
  - Rune's field keeps a line Shift-Return makes as a continuation of the line above (a soft break), drawn with the block's indent and no mark of its own, and its Backspace there joins the two lines. So the box never passes Shift to the field inside a list or a quote, and a line that becomes an item or a quote is made a line of its own.
- The emoji button opens the system's character picker (the one Control-Command-Space opens) at the caret.
- @ opens a list of the roles the nav names, filtered as more is typed, in a reply as in a new thread. The @ control and a typed `@` open it alike. Up and Down move in it, Return or Tab picks the highlighted role, a click picks a row, and Escape closes it. Picking one, or typing `@role` and a space, puts the role in the text as a pill: one unit the caret steps over and Delete removes whole. A pill does what `@role` text does today (console-api.md, the composer): the post also goes to that role, so a reply's `tags` name each role with a pill in it, once each. Only a name typed after an `@` typed in this box (or picked from the list) becomes a pill when the space follows: a name already in the box that way, pasted or restored with the draft, stays text when a space is typed after it, and tags nobody. A paste, even of one character, closes the open list and opens none, in a reply as in a new thread (a pasted `@` starts no name), so a name part pasted and the rest typed is text too. An `@` typed right after a letter, digit, `_`, `-` or `.` starts no name (the thread reads no mention there), and the @ control puts a space first in that place. Picking a role replaces the whole name the caret is in, not only what is before it.
- What is sent is Markdown: bold `**`, italic `_`, strikethrough `~~`, a link `[text](url)`, lists as `- ` and `1. `, a quote as `> `, code in backticks, a code block fenced with backticks (three, or one more than the longest run of backticks inside it, so a line of ``` in the code never closes it), a pill as `@role`. A link's URL may hold balanced parentheses. A link applied to a selection keeps the selection's edge spaces outside the link. Text inside a code mark or a code block is sent as it stands, with no escaping of its own characters; Markdown characters typed as plain text elsewhere are escaped so they read as typed: that includes an `&` that opens an entity (`&copy;` is sent as `\&copy;`) a line that starts with four spaces (its first space is sent as `&#x20;`, so it is not a code block), and a `<` before a letter, `/`, `!` or `?` (`<https://x>` is sent as `\<https://x>`, so it is not a link or a tag).
- A paste of plain text that is Markdown is converted as if typed, escapes included: pasted `\*x\*` is the text `*x*`. A paste of rich text (from a browser or another app) keeps bold, italic, strikethrough, links, lists, quotes and code, and drops every other style: fonts, sizes, colours and underline. Markdown lists nest by their indent, as Markdown does (a child indented two, three or four spaces under its parent is one level down), and a blank line between two items or two quotes is read as one list or quote (a loose list), with no empty paragraph; the box keeps no loose mark and writes it tight (`- one\n- two`). A numbered list always counts from 1: Rune draws a numbered list from 1 and holds no start value, so Markdown that starts at 5 is read as 1, 2, … and written so (OPEN: keeping the start needs Rune to draw it; until then the box would show `1.` where it sends `5.`, which the drawing rule forbids). A paste into a code block is plain text. Command-Shift-V pastes plain text with no conversion: the box asks for the clipboard itself and inserts its text as it stands, so `**bold**` stays literal and a URL is not linked, and a single pasted character is never read as typed. A pasted name of a role is plain text.
- The draft is saved as the Markdown it would send, and read back through the same conversion, so a draft and its sent post never differ. A pill and a `@role` pasted as text are the same Markdown, so the draft also keeps where its pills stand; read back, only those are pills, with or without the nav, and any other `@role` is text.
- What the box shows is what the thread draws: a post just sent renders with the same marks it had in the box. A case where they differ is a bug, and the app's tests hold one round trip (box to Markdown to box, and box to Markdown to the thread's drawing) for every row of the formatting row and for a pill.
- Underline, colour, headings, tables, images inline and slash commands are not offered: Markdown posts have no underline, and yard's commands are the CLI's.
- Every control has a VoiceOver label, its tooltip text, and is reachable by Tab and Shift-Tab from the field. Dictation and the system's text input work in the field as in any Mac text field.
- Files attach as in Files on a post in the app: by +, paste and drop. Their chips show above the text row.

## Search in the app

- A chip's picker is a sheet on iPhone and a menu on the Mac. In lists General, every channel including hidden ones, and every role's page; From lists every role and the owner. Each list has Any first, and choosing Any clears the chip; a chip that is set also has a × beside it that clears it in one press. Every role the nav names is listed, with or without a Direct row. The lists come from the nav the app already reads; no new read.
- A thread opened from search shows a bar pinned above the reply box on both platforms: "2 of 4", Previous, Next and Close. Close removes the bar and the marks, and so does leaving the thread. The count is announced to VoiceOver when it changes, and the three controls are reachable by keyboard on the Mac. The Mac's find in thread reuses this bar.
- The next page loads when the list is scrolled to its end, with no marker text. Reaching the last row with VoiceOver or the keyboard loads it too. While it loads, the app's usual loading row shows ("Loading"); nothing shows when there are no more.
- A hit on a thread's title alone stays in the results, since search covers titles (console-api.md (What is searched and how)). Opening it opens the thread at its default window, the newest posts. A thread on screen draws no title (console-api.md, The thread's bar), so nothing in the thread is marked. The find bar reads "Matched the title" with Previous and Next disabled, where a thread with no match at all reads "No matches". "Matched the title" needs the title to hold every word of the search; a title that holds only some of them, with the rest in posts that no one post holds, reads "No matches". A thread whose title and posts both match opens at the first matching post, and the title is marked too. A matching post longer than the fold opens whole when it is opened or stepped to, so its words are drawn and marked.
- The app asks 200 ms after the last key, a space included: a key that leaves the trimmed words as they were still starts the quiet time again while an ask waits for it. An older answer is dropped.
- With a thread open in the rail, Command-K shows the panel. While the thread sits beside its channel (On the Mac), the panel stays beside it and Escape, Up, Down and Return are its own while its field has the focus; Escape closes the panel and the thread stays. While the thread covers the channel, Command-K closes the thread to show the panel.
- A thread opened at a match outside the posts it draws moves its window to start at the match and hold 100 posts. "Newer posts" and "Newest" at its foot read on, so a match early in a long thread never builds every post since.
- The search field takes at most 200 bytes of UTF-8, as console-api.md limits `q`: typing past the limit adds nothing, and a paste is cut at the last whole character within 200 bytes. No length message shows. If the console still refuses `q` for its length (400), the results area reads "Search is limited to 200 bytes", with no Try again.
- On iPhone, Search opens over the place it was opened from, so Back and the edge swipe return to that channel or role's page; from 900 points it takes the main column. A thread's row and a ticket's row are separated by a one-point rule.
- A page that fails to load after the first shows "Could not load more" and "Try again" in place of the loading row; it is not asked for again until Try again is pressed.
- With all kinds, the sessions' hits (`GET /api/sessions/search`) are read beside the first page and drawn at once after the thread and ticket rows read so far; a next page of threads and tickets goes in before them (D-1044-1). A sessions' search that fails (500, no answer or timeout, 403) never fails the search: the thread and ticket hits stay and, where the session hits would be, one line reads "Sessions could not be searched" with Retry, which asks `/api/sessions/search` again for the same words and nothing else. A 401 `sign_in` shows "Sign in to search sessions" with Sign in, which reads only the sessions again once signed in.

## Tickets in the app

The Tickets place (console-api.md, Tickets) is built from `GET /api/tickets` (t-713). Where the app draws it differently, it is recorded here.

- It opens from the phone bar's Tickets tab and from a Tickets row in the Mac's left column, above System. The ticket page's milestone and each label open it over the ticket with only that filter set, on the tab that holds the ticket ("A filtered arrival"); Back returns to the ticket at every width.
- From 900 points a row opens the ticket in a second card beside the list, 560 points wide at first and at least 460 (console-api.md, Two cards): the card narrows as the window does so the list keeps 320, then holds at 460 and the list takes what is left, folding by its own width; a ticket never covers its list, as only a thread covers its channel. It has `t-<n>`, "Open as a page" and Close in its bar; Open as a page makes it the main column's page, with Back to the list. Under 900 a row opens the ticket's page.
- The folds go by the width the list is drawn in (at most 1000 points), after the left column and the second card, not the window's: under 1080 points the text filter shortens, under 920 the Labels, Milestone, Kind and Repo menus fold into one Filters menu, and under 760 the tabs fold into one menu and the filter into a search button that shows it. From 900 points a menu opens under its pill; under 900 it is a sheet.
- A row's meta reads what the list gives: a running ticket its position and host; a parked one its position in the warning ink with its taker and how long ago it parked; a held one "held until <day>"; a blocked one "waits on <first blocker>". Under 600 points the meta takes its own line under the title.
- A row's age is the time since the ticket was filed (`created_at`). The urgent chip's accessible name and tooltip say why, as console-api.md's priority rule gives it.
- The ticket page's text is Markdown, drawn as a post's is, through the same renderer and settings (dialect, code highlight, links): the problem or intro, each section's prose, each Done-when item, each decision and the head's park, wait or start line. Its references link as "Links in a post" gives. A Done-when item keeps its box or tick before its text, as the console sends it with its `[ ]` or `[x]` taken off; a task list inside the prose draws as boxes, not brackets. A decision's own id is not linked, so it does not open the page it is on. Titles, the spend line and the page's labels stay plain text.

## Reports in the app

Reports draws console-api.md's Reports: the "Standing" list and "The week" (t-796, D-796-1).

- On the Mac it reuses the channel and thread split (On the Mac): the Reports list sits where a channel's list does, and the open report sits where a thread does, under the same 320 and 460 point rules, and covers the list when the window is too narrow for both. Opening another report takes the open one's place. A report is not a thread: picking a channel or any other place closes it, so that place fills the window, and coming back to Reports shows the list with no report open (console-api.md's keep-the-thread rule is for threads only). On iPhone, a row opens its report as a pushed screen, and Back returns to the list.
- The week has the three ranges, This week, 30 days and 90 days, and opens on this week each time: the choice is not remembered. Each range is its own `GET /api/reports?range=`. This week always draws a value on each bar's total, at any text size: a value wider than its bar is centred above its own bar (each of a day's two bars has its own), kept inside the chart at the edges, judged against the width the chart is drawn in (the rail's on the Mac, not the window's), and may run into the gap between bars, and when neighbouring values would touch the chart grows taller and puts every value on a line of its own above its bar. With 30 and 90 days only the highest bar and the latest day are labelled, once when they are the same day (a day with two bars labels both); every day's numbers are in the hover box (a press and hold on iPhone) and each day is one VoiceOver element.
- Each chart has a box over its bars that reads the range's totals. On the Mac, hovering a day shows that day's date and numbers in the box. On iPhone, a press and hold on a day shows them, and lifting closes it. Each day is one VoiceOver element, read as its date and numbers.
- A standing report is drawn whole from `GET /api/reports/standing?repo=`: byline, verdict, path, findings and the folded detail. A finding opens and folds by its row, and a detail row by its name.

## The page in the app

Every screen and control of console-api.md's page, as built in the app or left out with its reason (t-309). A screen built by its own ticket names it; what t-309 built, and each difference it made, is said in the row. A link between two built screens is never missing: a row that opens another screen opens the built one, and the only stub left is the Notifications sheet's, which t-306 replaces.

| Of the page | In the app |
|---|---|
| Every screen: the name Yard, Markdown, light and dark, the colours, role marks, times | Built (t-786, t-787) |
| The hash routes and the page's keys | Left out: the app has no address. Places and Back follow the place model (On the Mac, A place keeps its thread) and the keys are menu commands |
| One set of status marks | Built: one set of marks for Good, Watch, Bad, Paused and Last known, used by the health dot, System, reports and a machine's row, each with its sign or word (`system_page.rs`) |
| The Mac's left column: "Yard" and the health dot, Search, Inbox, Channels, Direct, Tickets, System, Reports, Settings | Built (t-786, t-713, t-796) |
| A new channel | Built (t-1098; see New channel), with t-309's rules for a post that gets no answer. A post that gets no answer is read back by the slug the form would make (`GET /api/works/{slug}/shelf`, D-309-1): found, the channel opens as a create that worked; not found, "Not sent: Yard did not answer" with the form kept; the read-back also unanswered, "Yard did not answer; the channel may have been made". Open after a no answer reads back first, then posts even when the read-back is unanswered; changing the name to another slug makes it a new request, not a retry; a 409 slug conflict on that post opens the existing channel by itself, with no second read-back. A retry that finds the channel opens it under the name first sent, whatever the form now says. An answer belongs to the sheet that sent it: once that sheet is closed it opens and prompts nothing, and an answer that comes while another screen covers the sheet opens nothing over that screen: the sheet reads "The channel was made. Open opens it.", and Open then reads the channel back by its slug and opens it |
| A card, Two cards, Widths | Built (t-1016) |
| The thread beside its channel, Resizing, the keyboard on a handle | Built (t-794, D-735-1); the rail's 240 to 520 point boundary is not built (D-795-1) |
| Expand and "Collapse thread" | Built here: in the thread's bar while the thread sits beside its channel; the thread covers its channel at its own width, and the left column stays. It lasts until the thread is closed. With no address, nothing like `?solo=1` keeps it past a relaunch |
| Closing, Moving about, System, A narrow window | Built (t-794, D-1004-1) |
| Floating controls on the phone | Built for the bottom bar, the box, Inbox's select bar, Home's "+" and the Yard pill: rounded panels set 12 points in, a 0 4 16 shadow at 15%, the page's colour at 80% over a 16-point blur, solid when the device asks for reduced transparency. A channel's and a thread's top controls are left out and stay a header row: floating them needs every list under them (a channel, a role's page, a thread) to scroll beneath and clear them, which is each screen's own scroll work |
| The bar | Built (t-572) |
| Home on the phone, its rows, Settings | Built (t-786) |
| Home's channels | Built here: "+" beside the heading (New channel); channels that need the owner or hold an unread post first, then by latest activity; six shown, then "More channels", which reads "Fewer channels" once open |
| A new thread on Home | Built (t-943): the round "+" opens the menu of places; it is a floating panel (Floating controls) |
| A channel's top and a thread's top on the phone | Built as header rows (t-786); see Floating controls |
| A channel and a role's page: the timeline, entries, the reply line, needs you, New replies, Mark all read | Built (t-787, Console 63) |
| An entry's eight-line fold | Left out: the page cuts a root at 600 bytes and never built the eight-line fold, and Rune's line clamp holds one text, not a post's Markdown blocks. "Show more" on a cut root and "Show less" at its foot are built here: Show more reads the whole root (the thread's first post) and draws it in the entry as a post is drawn, Markdown and links included |
| Inbox | Built (t-788). "Dismiss alerts" is replaced by a swipe on a row and Select, which dismisses the chosen rows in one write (D-843-1) |
| The thread's bar, the thread, the rail | Built (t-794, t-795, t-787) |
| The channel's shelf | Built (t-1042; see On the Mac, The shelf): the channel's Shelf glyph from 900 points and More's Shelf under it (`hide.rs`, key `channel-shelf`), the thread rail's "On the shelf" (`thread/rail.rs`) and "Put on shelf" in a ticket page's header (`ticket.rs`) and in a post's ⋯ |
| The question card, Other cards | Built (t-787, t-1016) |
| A post's actions, Reactions, Forward, Share | Built (t-303) |
| Hide and Show of a channel | Built (t-304) |
| Quoting a part of a post, the box, Where a new thread goes, the Direct box, A send that got no answer | Built (t-787, Direct, The box on iPhone, The box on the Mac) |
| Spacing | Built in each screen's drawing |
| Search | Built (Search in the app) |
| Files on a post, Pictures and marks | Built (Files on a post in the app, t-787) |
| Notifications and its sheet | The sheet is a stub until t-306 |
| System, Settings, a role's sheet | Built |
| Tickets and the ticket page | Built (t-713, t-487; Tickets in the app) |
| Reports | Built (t-796; Reports in the app) |
| Sessions | Built (Sessions in search, the session run page) |
| The fixtures | Checked by `app/src/fixture_audit.rs` (t-309, App 25's fixture check): every file under `yard/console/fixtures/` is read by the app's code or tests (`fixture!("<path>")` or a quoted `fixtures/<path>`) or is listed in `LEFT_OUT` with its reason, and the test fails on a fixture that is neither, on a listed one that is gone or that the app now reads, and on a listing with no reason. Left out: `activity*.json` and `status.json` (no read of `GET /api/activity` or `GET /api/status`), `roles.json` and `roles/*/activations.json` (a role is opened by name, and its usage per day is not drawn), `files/*` (a file's bytes are drawn unread) and `topics/*.json` (the page reads a thread from `threads/<id>.json`). That the fixtures match the server's reads is `yard/tests/console_contract.rs` and `yard/console/check.sh` (P-4552); App 25's `live_tests` run the app against `yardd` |

## New channel

The app opens a channel as the console's New channel does, through `POST /api/works` (console-api.md), with the same fields and refusals (t-1098, D-1098-1).

- A "+" named "New channel" sits beside the Channels heading, in the Mac's left column and at the top of the phone's channel list. On the Mac it is drawn while the heading or a channel row is hovered or it has focus, as the console's is (console-api.md); the iPhone has no hover, so it always shows there. A Mac window under 900 points keeps the hover rule. The sheet, a screen pushed over Home as the app's other sheets are (the ticket sheet, Settings' controls), holds Name, Scope (one line saying what belongs in it) and Keeper: No keeper, or one of the roles the nav names.
- An empty name, a name of more than one line or of more than 140 UTF-8 bytes is refused in the sheet before anything is sent ("Give it a name of one line"), and so is an empty scope, or a scope of more than one line or 140 bytes ("Say in one line what belongs in it"), with the console's words.
- With no keeper the write is a session write. With a keeper it is an action write, signed through the app's signed-write path (`auth::one_use`), as the console signs it. The console's switch for a standing channel is the keeper picker here: a channel with a keeper is a standing one.
- A refusal from the server (a slug taken, a keeper that is not a role) shows the server's message in the sheet, and the sheet stays open with what was typed. On success the sheet closes, the new channel joins the list and is selected.
