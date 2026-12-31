## Screens

The look of each screen is in `mocks/`: `mocks/mac/mock-mac.html` for the Mac's shell, a channel, a thread and Inbox (no longer a page; Recent below), and `mocks/phone/index.html` for the phone.
This doc decides behaviour and the mock decides look; `mocks/README.md` maps each mock to its sections and lists where a mock is out of date.

One page; the hash routes, with `#inbox` (and `#needs`, which opens it), `#w/<slug>`, `#general`, `#dm/<role>`, `#system`, `#settings` and `#home`, and `/topic/<id>` after any of them.
A post's address is the thread's address with `/post/<id>` after it.

### Every screen

- The app's name on screen is Yard: the page title, the header, the home-screen name and the passkey prompt (console-cards.md, The name).
- Posts are drawn as Markdown, with raw HTML shown as text and nothing a post names loaded (console-cards.md, Markdown in the page).
  A post's body and headline are set as text, never as HTML.
  The page loads no image, frame or script a post names.
  A URL in a body is a link that opens in a new tab with no referrer; `#<post id>` is the only other thing made a link.
  A ticket's page links its pull request's files view as "Changes".
- The typeface was served by `yardd` from `yard/console/fonts/`; the files went with the page (t-1129).
  The page loaded nothing from another origin.
- The console follows the device's light or dark setting.
- Colour: yellow marks what needs the owner and nothing else.
  An unread count is drawn in the text colour.
  The role marks are the only other colour.
  An event line is small and grey.
- Role marks are drawn from `console/marks.json`.
  The file stays, compiled into `yardd` and the app; its `/marks.json` route went with the page (t-1129).
- `GET /api/tickets`, `/api/roles` and `/api/activity` stay served; the role sheet is reached from the head of a Direct conversation.
- The page draws no line that describes its own working: nothing such as "Older threads load as you scroll up" or "<n> done tickets continue below".
- Text size: a role's post and the owner's post use the same text size.
  Under 900px both are 17px: it is the phone's reading size, and the two sides of a conversation read as one text.
  Code inside a post keeps the size it has.

### Times

A time follows the device's 12-hour or 24-hour setting, in figures of one width.
A post or row from an earlier day shows the day with the time.
Days are calendar days in the device's time zone, never a count of hours.

| When | Shown |
|---|---|
| Today | "04:10" |
| One to six calendar days before today | The weekday and the time, "Fri 04:10" |
| Seven or more calendar days before today, in this calendar year | The date and the time, "28 Nov 04:10" |
| A day in an earlier calendar year | The date with the year and no time, "28 Nov 2025" |

The month is its three-letter English name and the day has no leading zero.
A post from this weekday last week is seven days old and so reads as a date, never as a bare weekday.

### One set of status marks

A status is drawn the same way wherever it appears: the health dot, System, a report, a machine's row.

| Status | Mark | Its word for yard | Its word for a judgement |
|---|---|---|---|
| Good | A disc holding a check | Running | On track |
| Watch | A triangle holding "!" | none: a watch is named by its own sentence | At risk |
| Bad | A disc holding "!" | Down, or stalled | Off track |
| Paused | A grey disc holding two bars | Paused | none |
| Last known | A hollow grey ring holding a check | none: it marks a reading taken before `yardd` stopped answering | none |

One set of colour tokens serves all of them, in light and in dark, and each mark's inner sign has a contrast of at least 4.5:1 against its fill.
A status is never colour alone: a dot with no room for a sign has its word beside it or as its accessible name.
A ticket's state marks (Tickets) are a separate set.

### The Mac's shell, from 900px

There is no home page.
The console and the app open to the place the owner last had open, General on the first run.
`#home` stays a known tab and opens that place too; a hash naming no known tab shows Recent.
The left column is always in view and holds what a home page would.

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
| A narrow window | When the left column, 320px of channel and 460px of thread do not fit, the thread card covers the channel and the left column stays. The thread's bar keeps Expand there: pressing it changes only the button, to "Collapse thread", and the thread stays by itself when the window widens. A role's sheet stays beside its conversation instead ([A role's sheet](settings-reports.md#a-roles-sheet)). Below 900px the thread covers the screen |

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
| A channel's top | A round Back button, a pill holding "# <name>" over one line of "<n> threads, <m> need you" (with m at 0, "<n> threads"; with one, "1 needs you"), the Shelf glyph (at every width, before ⋯), and a round ⋯ where More holds Hide, and in the app Settings above it (app.md, "A channel's Settings") (a channel with nothing for More shows no ⋯). The name and the counts line wrap to two lines at most, then end with "…", at every text size and width; a name with no spaces breaks inside the word, the full name stays whole for VoiceOver, and on the Mac the cut name shows whole in a tooltip (D-1506-1). From 900px the channel's header card writes it "#<name>", with no space. A role's page is the same, with the role's name and no "#", and its pill is one button, named "About <Role>" and its counts, that opens the role's sheet ([A role's sheet](settings-reports.md#a-roles-sheet)). Back goes to home |
| A thread's top | A round Back button, "Thread" with its place in a pill, and a round ⋯. Back goes to the channel, the role's page or Inbox the thread was opened from, or else to the thread's own channel |
| Back | The Back button goes to the place this table names, by setting the hash as any other move does. It does not step back through the browser's history. The browser's own back, and the system's back swipe, still step through the hash. The page adds no swipe of its own beyond the post swipe in "A post's actions" |
| The box | In a channel and a thread the box is a one-line pill, 44px tall, floating above the bottom bar. On focus it opens to two lines and grows with its text to eight, and Send shows while it is open or holds text |

From 900px nothing floats over content but a channel's unread pill (A channel and a role's page, New replies): a window has room for a header row, and floating panels cover text the reader is scrolling to.
The pill is small, sits over the top of the list rather than the text being read, and goes once the reader scrolls up to what it points at.
