## Role names

console-api.md (Display names) decides the name: a role's label is its display name in nav (`roles.<id>.name`), else its id.
What is sent and stored is the id (t-1448).

- The app shows the label wherever it names a role: message authors, Direct rows and page titles, Recent rows, search results, mentions in a post, pickers and card controls.
  With no name set it shows the id as before.
  Every label is read from the nav of the frame, so changing a name changes how old messages show, as a new picture does.
- A retired role (nav's `retired`; console-api.md, Pictures, "Drawn") keeps its display name, and its picture or mark is drawn grayed everywhere the app draws it: beside a message, in thread rows and reply lines, the thread's subscriber pictures and list, Recent and search rows, and the head of the role's sheet if it opens.
  The full-size viewer shows the stored picture as it is.
  It is not offered by `@` or a role picker and has no Direct row (t-1692, D-1692-1).
  A nav without `retired` reads as before.
- The role's sheet keeps the id as small text under the name, at its head.
  Message rows do not repeat it.
  The "Forwarded from" line of a forwarded post keeps the id, as stored text roles read, and the app draws it as it stands (D-1448-1).
- The `@` list shows a role when the typed letters start its id, its display name, or any later word of its display name (words split at spaces and hyphens).
  The destination pickers keep matching any part of a name, as console-api.md says.
- A full display name or id typed after `@` names the role, compared without case, when the end follows on Send or when the caret leaves the name.
  A full display name also settles when a space or punctuation follows.
  The longest matching name or id wins: while the text after `@` can still become a longer one, the box waits and the list stays open, and Return or Tab picks at once.
  It settles when the next character rules out every longer one, at punctuation, when the caret leaves the name, or on send; text after the match stays text.
  A run of whole words of a display name typed after `@` names the role when exactly one role's display name holds that run, compared without case: `@Night Owl ` names "Chief Night Owl" when no other role's name holds "Night Owl".
  A single word is a run of one, and the words are separated as the name has them, a space or a hyphen.
  The longest such run wins.
  A full display name or an id always wins over a run, even a longer one.
  A run two or more roles hold names nobody, and it stays text as an unknown name does.
  The box waits while the text can still grow into a longer name, id or run, and a run settles as a name does.
  Letters inside a word name nobody.
  An id works as before.
- On the Mac the name becomes a pill that shows the label and is sent as `@<id>`.
  On iPhone the box keeps `@<display name>` as typed or picked, a saved draft too, and the send turns it into `@<id>`, with the names of the nav at the send, wherever `@<id>` would count: not in code and not after a letter (D-1448-1).

## Search in the app

- A chip's picker is a sheet on iPhone and a menu on the Mac.
  In lists General, every channel including hidden ones, and every role's page; From lists every role and the owner.
  Each list has Any first, and choosing Any clears the chip; a chip that is set also has a × beside it that clears it in one press.
  Every role the nav names is listed, with or without a Direct row.
  The lists come from the nav the app already reads; no new read.
- Search also finds channels and roles by name, in a group headed "Channels and roles" above the other results, on the iPhone's screen and in the Mac's panel (console-api.md (Search, On screen) has what matches, the order and when it shows).
  The app matches them against the nav it already reads, so they show as the owner types, before the console answers, and stay when its search fails.
  At most five show, then "Show all <n>".
  A hidden channel's row says "Hidden", and opening it does not unhide it.
  Kind "Channels and roles" shows every match with In and From hidden, and sends no search.
  An In set by the page search was opened from leaves the group showing until a choice is made in In or From; opening a chip's menu and closing it chooses nothing, and clearing In shows the group.
- A thread opened from search shows a bar pinned above the reply box on both platforms: "2 of 4", Previous, Next and Close.
  Close removes the bar and the marks, and so does leaving the thread.
  The count is announced to VoiceOver when it changes, and the three controls are reachable by keyboard on the Mac.
  The Mac's find in thread reuses this bar.
  On iPhone the bar stays above the keyboard, and an unsent reply is kept while the bar is open and after Close.
- The next page loads when the list is scrolled to its end, with no marker text.
  Reaching the last row with VoiceOver or the keyboard loads it too.
  While it loads, the app's usual loading row shows ("Loading"); nothing shows when there are no more.
- A hit on a thread's title alone stays in the results, since search covers titles (console-api.md (What is searched and how)).
  Opening it opens the thread at its default window, the newest posts.
  A thread on screen draws no title (console-api.md, The thread's bar), so nothing in the thread is marked.
  The find bar reads "Matched the title" with Previous and Next disabled, where a thread with no match at all reads "No matches".
  "Matched the title" needs the title to hold every word of the search; a title that holds only some of them, with the rest in posts that no one post holds, reads "No matches".
  A thread whose title and posts both match opens at the first matching post, and the title is marked too.
  A matching post longer than the fold opens whole when it is opened or stepped to, so its words are drawn and marked.
- The app asks 200 ms after the last key, a space included: a key that leaves the trimmed words as they were still starts the quiet time again while an ask waits for it.
  An older answer is dropped.
- With a thread open in the rail, Command-K shows the panel.
  While the thread sits beside its channel (On the Mac), the panel stays beside it and Escape, Up, Down and Return are its own while its field has the focus; Escape closes the panel and the thread stays.
  While the thread covers the channel, Command-K closes the thread to show the panel.
- A thread opened at a match outside the posts it draws moves its window to start at the match and hold 100 posts.
  "Newer posts" and "Newest" at its foot read on, so a match early in a long thread never builds every post since.
- The search field takes at most 200 bytes of UTF-8, as console-api.md limits `q`: typing past the limit adds nothing, and a paste is cut at the last whole character within 200 bytes.
  No length message shows.
  If the console still refuses `q` for its length (400), the results area reads "Search is limited to 200 bytes", with no Try again.
- On iPhone, Search opens over the place it was opened from, so Back and the edge swipe return to that channel or role's page; from 900 points it takes the main column.
  A thread's row and a ticket's row are separated by a one-point rule.
- A page that fails to load after the first shows "Could not load more" and "Try again" in place of the loading row; it is not asked for again until Try again is pressed.
- With all kinds, the sessions' hits (`GET /api/sessions/search`) are read beside the first page and drawn at once after the thread and ticket rows read so far; a next page of threads and tickets goes in before them (D-1044-1).
  A sessions' search that fails (500, no answer or timeout, 403) never fails the search: the thread and ticket hits stay and, where the session hits would be, one line reads "Sessions could not be searched" with Retry, which asks `/api/sessions/search` again for the same words and nothing else.
  A 401 `sign_in` shows "Sign in to search sessions" with Sign in, which reads only the sessions again once signed in.

## Tickets in the app

The Tickets place (console-api.md, Tickets) is built from `GET /api/tickets` (t-713).
Where the app draws it differently, it is recorded here.

- It opens from the phone bar's Tickets tab and from a Tickets row in the Mac's left column, above Pages and System.
  The ticket page's milestone and each label open it over the ticket with only that filter set, on the tab that holds the ticket ("A filtered arrival"); Back returns to the ticket at every width.
- From 900 points a row opens the ticket in a second card beside the list, 560 points wide at first and at least 460 (console-api.md, Two cards).
  Its edge drags as the thread's does, and the width is kept on the device (console-api.md, Resizing); where the list cannot keep 320 beside 460 there is no handle.
  The card narrows as the window does so the list keeps 320, then holds at 460 and the list takes what is left, folding by its own width; a ticket never covers its list, as only a thread covers its channel.
  It has `t-<n>`, "Open as a page" and Close in its bar; Open as a page makes it the main column's page, with Back to the list.
  Under 900 a row opens the ticket's page.
- The folds go by the width the list is drawn in (at most 1000 points), after the left column and the second card, not the window's: under 1080 points the text filter shortens, under 920 the Labels, Milestone and Kind menus fold into one Filters menu, and under 760 the tabs fold into one menu and the filter into a search button that shows it.
  From 900 points a menu opens under its pill; under 900 it is a sheet.
- A row's meta reads what the list gives: a running ticket its position and host; a parked one its position in the warning ink with its taker and how long ago it parked; a held one "held until <day>"; a blocked one "waits on <first blocker>".
  Under 600 points the meta takes its own line under the title.
- The list read is the open tickets; Done reads `?state=closed` when the owner opens it, 50 at a time, newest close first, and a "Loading" row at the list's foot reads the next page as it comes into view, until a page gives no `next_before` (D-1189-1).
  The tab counts and the "<n> tickets" line count the open tickets and the closed pages read so far, of the repository chosen in the switch, or of every one with All; the text filter and the menus do not change the line, and Home's ticket count stays the total (D-1706-1).
  A page that fails is asked again when the foot comes into view again.
  On Home's 10 s tick, and when Done is opened again, the first closed page is read again and folded in: its tickets lead, the older pages read stay after them, and a ticket that is open again is drawn once, from the open list (P-9450).
- The repository switch (t-1706; console-api.md, The Tickets place) is drawn above the menus at every width.
  The device keeps its choice by `repo_full`, so it holds after the app quits, and a filtered arrival opens on All without changing it.
  The repositories read are kept by origin in memory, so a choice stays in the switch until the app quits, also when a closed page is replaced.
  Changing the switch drops the closed pages read for the earlier choice; on Done the first page of the new one is read, with `?state=closed&repo=<owner/name>`, so another repository's tickets are never paged through.
  `app/src/ui/tickets_repo.rs` holds it.
- A row's age is the time since the ticket was filed (`created_at`).
  The urgent chip's accessible name and tooltip say why, as console-api.md's priority rule gives it.
- The ticket page is a head and four tabs (t-1500; console-api.md, The ticket page).
  `app/src/ui/ticket.rs` holds the page's state and its reads, and `app/src/ui/ticket/` one file for the head, one for the row of tabs with the page's layout, and one for each tab.
  The open tab is kept by ticket id in the app's state, so it is gone when the app quits.
  The page measures the head and the tabs against the height under the header; when they would take more than half of it, everything goes in one scrolling area with the tabs held at its top, and else only the tab's content scrolls.
  Both use the same key for the scrolling area, so focus stays in the row of tabs when the window's height changes.
- Title and text editing (t-3064; console-api.md, The ticket page): an open ticket's ⋯ offers "Edit title and text" when the read has `body` and a revision.
  `ticket/edit.rs` keeps a snapshot and the draft outside polling reads.
  "Edit ticket" is a bottom sheet on the phone and the existing dialog on the Mac, with Title, Text as whole Markdown source, and Cancel and Save at the bottom right.
  Only changed fields are sent.
  Save is off while pending or unchanged; refusal retains both fields and says "Not sent: <the console's words>".
  Success closes the sheet and reads the page from the server.
  A running build shows the amber "A build is running and keeps the old text."
  from opening, and "Save anyway" sends `running`; a server `confirm` lists its reasons and offers that same action.
  A stale answer keeps the draft and says the ticket changed since opening: "See the new text" replaces the fields with the returned version for further editing, while "Save mine anyway" resends the changed fields at the returned revision.
  Closed tickets and older servers without `body` have no editor.
  Lists, the board and previews stay read-only, and other ticket actions are unchanged.
  Phone and Mac light/dark drawings and headless PNGs cover the editor under descriptions.md section 4b.
- Priority, milestone and labels (t-3065; console-api.md, The ticket page): open tickets whose read has `body` show Change on each Details row, including Normal and empty values.
  Phone sheets and Mac dialogs select the ticket's own priority (Urgent requires a reason), a ranked repo milestone or None, or labels in use and a new label.
  Inherited urgent retains its source, and milestone and label values still open filtered Tickets.
  A refusal keeps the draft and shows the console's words, while a pending write disables Save; success rereads the server.
  Closed tickets and older servers offer no controls.
- Hold and close (t-3066; console-api.md, The ticket page): open tickets on servers with `body` offer signed Hold and Close in ⋯.
  Hold sets a date or a merge-only hold with a reason; the page offers removal of each active hold separately.
  Close takes a reason, optional note and another ticket for a duplicate.
  A running job is warned about before the red Stop and close button; the first close does not confirm, so the server can list every reason, including an open PR, before asking again.
  Refusals retain inputs, pending writes disable sending, and success rereads the page.
  Closed tickets and old servers hide the controls.
- Ticket comments (t-2844, t-2995; console-api.md, The ticket page) end Overview after Details, including on closed tickets.
  `ticket/comments.rs` supplies metadata and navigation only; `thread/comments.rs` adapts the ticket's single conversation to the shared thread message list and composer.
  There is no ticket-only message row or send box.
  Comments have the thread's model and effort picks, reactions, message menu, attachments, formatting, drafts, send errors and working line.
  A comment offers no Reply in thread: the whole ticket has one thread, including all existing comments.
  Quote inserts selected words as quoted text without a per-comment reply target or “Replying to” line; Command-R focuses the box without targeting a comment.
  Before the first comment creates a thread, model and effort offers come only from the destination role's capabilities in `/api/nav`, as for a new Direct message; no advertised capability means no picker.
  The first and later sends use the ticket comments endpoint with optional model and effort; omitted picks remain compatible with older apps.
  Ticket-keyed drafts survive tabs, navigation and the first thread's creation.
  Missing metadata or no destination role hides the section; an empty thread has only the heading and box.
  The newest 20 posts appear oldest first, with Show earlier and the heading opening the thread.
  Visible comments send seen receipts, and the open Overview polls on the thread's five-second schedule.
  Refused sends retain the draft and console error.
  The box scrolls with the page, and the phone's keyboard inset and focus scroll keep it reachable.
  Kept drawings cover empty and populated ticket comments on phone and Mac in light and dark; the matching headless PNGs follow descriptions.md section 4b.
- A parked ticket's head shows "Waiting for the sweep at <time>.
  Waiting since <time>."
  when `park.sweep_wait` is present (t-2204).
  The times are in the device's zone.
  It keeps the frozen due time while queued, even when overdue, and disappears when a read says the stop no longer waits.
  A missing field from an older console leaves the usual "Since" line unchanged.
- Stop on the ticket page (t-1518, D-1518-1; console-api.md, The ticket page): a running ticket's head has Stop on every tab, a plain button, and the Stop a lane form opens with the ticket chosen, the same sheet and write as Settings.
  Confirm is disabled while the write is out.
  An accepted Stop closes the form and the page reads the ticket again, with "Stopping…" and Stop disabled until a read shows it parked.
  A console warning shows as one line under the head with a close button.
  A refused or failed Stop keeps the form open with the reason typed and the error shown, and a refused one reads the ticket again when the form closes.
  Settings' Stop a lane is unchanged.
- In the app's Stop a lane form, the empty required reason field visibly asks "Why are you stopping it?"
  (t-2227), whether opened from Settings or a ticket.
- The Runs tab (t-1501) measures a running job's time from the device's clock as the page draws, so it goes on with the app's once-a-minute redraw.
  Against a console that does not send `spend.no_cost_jobs`, it counts every job with no cost as missing one, so the cost line never says more than is known.
  Which questions are open on Decisions is kept by the page and is gone when it closes.
- The ticket page's text is Markdown, drawn as a post's is, through the same renderer and settings (dialect, code highlight, links): what changes, the problem or the text as written, each section's prose, each Done-when item, the priority's reason, each decision and the head's park, wait or start line.
  Its references link as "Links in a post" gives.
  A Done-when item keeps its box or tick before its text, as the console sends it with its `[ ]` or `[x]` taken off; a task list inside the prose draws as boxes, not brackets.
  A decision's own id is not linked, so it does not open the page it is on.
  Titles, the spend line and the page's labels stay plain text.

## The last good read

System, Tickets and Recent keep their last read that landed, by origin, for as long as the app runs (t-1178).
The System panel shares the System page's kept read; a read by either is available to both.
Opening any of these pages again draws that read at once while its own read is under way, and the read replaces it in place when it lands; until then System's ages run on from the kept read as they do between polls.
A failed read keeps the kept one drawn.
System marks `yardd` not answering only after three consecutive failed reads, since the first failure; before then it shows the last read without a warning.
It retries after one second, then two, then follows the page's schedule; any successful read resets the count, and a pull to refresh counts as a read.
With no read yet, System shows Loading until the third failure, then "Could not read System".
Tickets shows "Could not read the tickets" only when no read has landed since the app started.
The copy is in memory only: a launch starts with none.

System's open tab and whether its "Rounds and waits" and "Check times by repo" folds are open are kept the same way, in memory for as long as the app runs, and so is the last rounds report read, by origin, which the fold draws at once when it is opened again, still "as of <time>" when its newest read failed (console-api.md, Rounds and waits).
`app/src/ui/system_tabs.rs` holds the tabs, and `app/src/ui/tabbed.rs` the row of tabs and the layout under the head that System and the ticket page share.
Work, Machines and Fuel are laid out the same at every width (console-api.md, System): `system_work.rs`, `system_machines.rs` and `system_fuel.rs` in `app/src/ui/` hold them (D-1542-1).
Machines shows a rented host's state, monthly cost and limit, and disk retention date when known; an asleep host is neither a fault nor part of a connected or missing count.
An older yardd with no rental details keeps the previous presentation.
Overview's "At a glance", a line for each of the three that opens its tab, is in `system_glance.rs` (console-api.md, At a glance).

Home's three reads (nav, Needs you, the inbox) go at once, not one after another, so a cold start waits on the slowest, not their sum, and each lands on its own: the nav draws Home when it answers, and Needs you and Unread fill in when theirs do, the last lists staying until then (t-1189, P-9450).
After the first lists land, once per app run, the app reads System in the background for the shared panel and page cache, when signed in and an address is kept.
A failure is not retried by the prefetch; opening the panel or page can read again.
The panel's age, polling and failure rules are in console-api.md, The System panel.

The System and Tickets reads wait up to 30 seconds for an answer, where every other read waits 10 (D-1178-2): the server's heavy reads were measured at 9.4 s, and a cache cannot help until a read has landed.

## When Home shows Down

Home reads the nav, Needs you and the inbox every 10 s (t-1258).
The health dot shows Down, and the System row its word, when three reads in a row fail (the first and two retries), at launch or after a read that landed.
One failed or slow read shows no Down: before any read has landed Home shows Loading, and after one it keeps the board as it was.
A read answered 401 `sign_in` is an answer, not a failure: it counts toward neither Down nor the three, clears the failed count and any Down showing, and opens the sign-in sheet (below).
Signed out, Home shows no Down and no "Could not reach Yard"; the sidebar keeps what it last read, or stays empty.

How the app recovers, with no relaunch:

- A failed read (an error status, no answer, or the client's 10 s timeout) is read again after 1 s, then 2, 4 and 8 s, then every 10 s, the page's own schedule.
  A read answered 401 `sign_in` waits on the same schedule, counted with the failed reads, so being signed out never reads faster.
  The first read that lands clears Down and returns to the 10 s schedule.
- A read whose answer never lands (a connection a `yardd` restart or a network change dropped mid-read) is given up 35 s after it started, the three requests at the client's limit each and some.
  It counts as a failed read and a new read starts; the lost answer, if it ever lands, is dropped.
- Coming back to the screen or the front reads at once, whatever Home's health, giving up the read that is out.
- With the Mac's window closed no frame runs, so the nav read's 35 s is counted in the closed 10 s ticks that find it still out: the fourth gives it up and reads again.

The app holds no stream or socket open: each read is its own request on a pooled client, so nothing held from before a restart is reused past its timeout.

## Reports in the app

Reports is System's fifth tab and draws console-api.md's Reports: the "Standing" list, when a report is written, and "The week" (t-796, D-796-1, t-1759).
`app/src/ui/reports.rs` holds the tab.
Its state is made when the tab is selected and dropped when another is, so it reads only while open.
A last place kept as "reports" opens System on the tab.

- With two or more configured repos the tab's repository switch opens on All repos, is not remembered, and filters the standing rows and every figure; selecting another repo closes a report of a different repo.
  It uses the Tickets switch's names and appearance.
  Range changes keep the repo, and stale answers are discarded.
  An older answer with no `repos` has no switch.
- Spend stacks the six kinds in order with a legend, and the box and each day's VoiceOver name the nonzero kinds and their dollars.
  Nonzero kinds below the chart show swatch, name, dollars and whole-percent share in descending order, ties in kind order.
  A nonzero amount not tied to a repo is separate and shown only on All repos.
  Older answers without kind spend retain the one-series chart; an absent not-tied amount is omitted.
- On the Mac an open standing report sits where a thread does, beside System, under the same 320 and 460 point rules, and covers System when the window is too narrow for both.
  Opening another report takes the open one's place.
  A report is not a thread: picking a channel or any other place closes it, so that place fills the window, and coming back to System shows no report open (console-api.md's keep-the-thread rule is for threads only).
  On iPhone, a row opens its report as a pushed screen, and Back returns to the tab.
- The week has the three ranges, This week, 30 days and 90 days, and opens on this week each time the tab is opened: the choice is not remembered.
  Each range is its own `GET /api/reports?range=`.
  This week always draws a value on each bar's total, at any text size: a value wider than its bar is centred above its own bar (each of a day's two bars has its own), kept inside the chart at the edges, judged against the width the chart is drawn in (the rail's on the Mac, not the window's), and may run into the gap between bars, and when neighbouring values would touch the chart grows taller and puts every value on a line of its own above its bar.
  With 30 and 90 days only the highest bar and the latest day are labelled, once when they are the same day (a day with two bars labels both); every day's numbers are in the hover box (a press and hold on iPhone) and each day is one VoiceOver element.
- Each chart has a box over its bars that reads the range's totals.
  On the Mac, hovering a day shows that day's date and numbers in the box.
  On iPhone, a press and hold on a day shows them, and lifting closes it.
  Each day is one VoiceOver element, read as its date and numbers.
- A standing report is drawn whole from `GET /api/reports/standing?repo=`: byline, verdict, path, findings and the folded detail.
  A finding opens and folds by its row, and a detail row by its name.

## The page in the app

The app follows [the console's page](../console-api/screens-shell.md#screens) with differences described here and elsewhere in this design.
A link between two built screens is never missing: a row that opens another screen opens the built one.
The Notifications sheet is the only remaining stub.

The dark theme's text/surface pairs must meet the highest WCAG contrast step reached by the corresponding neutral-dark pair: 7:1, 4.5:1 or 3:1; this includes each text colour over the selection, compared with neutral dark's own selection (D-1202-3).
Ghostty's #606060 selection is darkened to #585858 so #feffff text reaches the required 7:1 step (D-1202-6).
In dark, the fill of a selected item (a selected tab, a selected row) and of a field (the search capsule) is #333333: at least 1.5:1 against the page #040404, so it is seen there, and text over it keeps the same contrast steps (D-1944-1).

| Of the page | In the app |
|---|---|
| Every screen: the name Yard, Markdown, light and dark, the colours, role marks, times | Built (t-786, t-787). Light is Rune's neutral kit; dark follows Ghostty's "12-bit Rainbow" theme (t-1202): the kit is built from its background #040404, foreground #feffff and bright cyan #00b0c0 as the accent and focus ring, with danger its bright red #c06060, success its green #40d080, warning its yellow #e09040 and info its cyan #0090c0, each state's text moved only as far as it must to read at 4.5:1 on its fill and the surfaces under it. The theme's selection #585858 (Ghostty's #606060, darkened so white text reaches 7:1) is the highlight of selected text in every field and in selectable Markdown (Rune's kit has no selection token, so each field takes it by `selection_color` and each Markdown by `theme::select_tree`); light keeps Rune's. The values are one set in `app/src/ui/theme.rs`, so another theme is one more set; no setting chooses a theme |
| The hash routes and the page's keys | Left out: the app has no address. Places and Back follow the place model (On the Mac, A place keeps its thread) and the keys are menu commands |
| One set of status marks | Built: one set of marks for Good, Watch, Bad, Paused and Last known, used by the health dot, System, reports and a machine's row, each with its sign or word (`system_page.rs`) |
| A new channel | Built (t-1098; see New channel), with t-309's rules for a post that gets no answer. A post that gets no answer is read back by the slug the form would make (`GET /api/works/{slug}/shelf`, D-309-1): found, the channel opens as a create that worked; not found, "Not sent: Yard did not answer" with the form kept; the read-back also unanswered, "Yard did not answer; the channel may have been made". Open after a no answer reads back first, then posts even when the read-back is unanswered; changing the name to another slug makes it a new request, not a retry; a 409 slug conflict on that post opens the existing channel by itself, with no second read-back. A retry that finds the channel opens it under the name first sent, whatever the form now says. An answer belongs to the sheet that sent it: once that sheet is closed it opens and prompts nothing, and an answer that comes while another screen covers the sheet opens nothing over that screen: the sheet reads "The channel was made. Open opens it.", and Open then reads the channel back by its slug and opens it |
| The thread beside its channel, Resizing, the keyboard on a handle | Built (t-794, D-735-1; the ticket's boundary t-1492); the rail's 240 to 520 point boundary is not built (D-795-1) |
| Expand and "Collapse thread" | Built here: in the thread's bar from 900 points, also where the thread already covers its channel (console-api.md, "A narrow window"); the thread covers its channel at its own width, and the left column stays. It lasts until the thread is closed. With no address, nothing like `?solo=1` keeps it past a relaunch |
| Floating controls on the phone | Built for the bottom bar, the box, Recent's select bar, Home's "+" and the Yard pill: rounded panels set 12 points in, a 0 4 16 shadow at 15%, the page's colour at 80% over a 16-point blur, solid when the device asks for reduced transparency. A channel's and a thread's top controls are left out and stay a header row: floating them needs every list under them (a channel, a role's page, a thread) to scroll beneath and clear them, which is each screen's own scroll work |
| Home's channels | Built here: "+" beside the heading (New channel); General, then every channel in the order the nav's `works` gives them, with no sort by activity; six shown, then "More channels", which reads "Fewer channels" once open |
| A new thread on Home | Built (t-943): the round "+" opens the menu of places; it is a floating panel (Floating controls) |
| An entry's eight-line fold | Left out: the page cuts a root at 600 bytes and never built the eight-line fold, and Rune's line clamp holds one text, not a post's Markdown blocks. A cut inside a Markdown link draws its label so far as plain words, without the opening marker or incomplete target, followed by an ellipsis; a cut web address is plain text, not a link to the shortened address. "Show more" on a cut root and "Show less" at its foot are built here: Show more reads the whole root (the thread's first post) and draws it in the entry as a post is drawn, Markdown and links included |
| Recent, with All, Unread and Needs you | Built (t-788, t-2860). "Dismiss alerts" is replaced by a swipe on a row and Select, which dismisses the chosen rows in one write (D-843-1); on the Mac an alert's or question's row also shows a × on hover or keyboard focus that dismisses it in one click (t-1159); a question dismissed without an answer, and a question its role or its closed ticket withdrew, show on its card as "Dismissed by the owner" or "Withdrawn: ..." with no answer controls, from the thread read's `resolution` (t-1188) |
| The channel's shelf | Built (t-1042; see On the Mac, The shelf): the channel's Shelf glyph at every width, before ⋯, with More holding Settings and Hide (`hide.rs`, key `channel-shelf`), the thread rail's "On the shelf" (`thread/rail.rs`) and "Put on shelf" in a ticket page's header (`ticket.rs`) and in a post's ⋯. A role's page has the glyph and the Direct shelf too, the picker lists Direct conversations and a ticket page's "Direct · <role>" row opens the role's page (t-1566) |
| Notifications and its sheet | The sheet is a stub until t-306 |
| System, Settings, a role's sheet | Built. The sheet (t-1425, t-1426): its parts, and how the Direct page's name opens and shuts it, are console-api.md, A role's sheet; it keeps the chosen tab and the opened rows while it is on the stack or kept by its page; at a larger text size a closed row's first line wraps, as every cut label does, and its mark goes under it; its drawings are `app/screens/sheet-*.txt` |
| The fixtures | The app's fixture audit and its exclusions are in `app/src/fixture_audit.rs`. Left out: `activity*.json` and `status.json` (no read of `GET /api/activity` or `GET /api/status`), `roles.json` and `roles/*/activations.json` (a role is opened by name, and its usage per day is not drawn), `files/*` (a file's bytes are drawn unread) and `topics/*.json` (the page reads a thread from `threads/<id>.json`). Fixture agreement with the server is checked by `yard/tests/console_contract.rs` and `yard/console/check.sh`; the app also has live tests against `yardd` |

## New channel

The app opens a channel as the console's New channel does, through `POST /api/works` (console-api.md), with the same fields and refusals (t-1098, D-1098-1).

- A "+" named "New channel" sits beside the Channels heading, in the Mac's left column and at the top of the phone's channel list.
  On the Mac it is drawn while the heading or a channel row is hovered or it has focus, as the console's is (console-api.md); the iPhone has no hover, so it always shows there.
  A Mac window under 900 points keeps the hover rule.
  The sheet, a screen pushed over Home as the app's other sheets are (the ticket sheet, Settings' controls), holds Name, Scope (one line saying what belongs in it), and a "Who answers here" picker.
  The picker offers configured roles by display name and "Nobody set"; the selected role is sent as `answers`.
  It holds no keeper.
- An empty name, a name of more than one line or of more than 140 UTF-8 bytes is refused in the sheet before anything is sent ("Give it a name of one line"), and so is an empty scope, or a scope of more than one line or 140 bytes ("Say in one line what belongs in it"), with the console's words.
- The write is a session write with no passkey.
  It sends `name` and `scope`, and `answers` when a role is selected, with no `keeper`.
- The app reads neither `works[].keeper` nor `works[].kind` from the nav.
  A server that still sends them, or stops, draws the same: every channel has one mark.
  The sidebar and the phone's list show the channels in the nav's order, General first, with hidden ones left out.
  Search ranks its channels as console-api.md (Search, On screen) says: a name equal to the query first, then the rest by latest activity, hidden ones included.
  Forward and the box's `#` panel include hidden channels too; the `#` panel types them after the others.
- A refusal from the server (a slug taken) shows the server's message in the sheet, and the sheet stays open with what was typed.
  On success the sheet closes, the new channel joins the list and is selected.

## A channel's Settings

The owner changes a channel's name, purpose (its scope), and answering role in the app, through `POST /api/works/{slug}` (console-api.md, Channels, Editing and names; t-1507).
Both are session writes with no passkey, and neither sends a keeper.

- "Settings" is in the ⋯ menu of every channel, hidden ones included, above Hide.
  General has no ⋯.
  It opens New channel's sheet, titled "Settings" and filled with the channel's name, scope and answering role, without the line about what a channel is.
  A removed role or one that does not take activations is identified as "Not set up"; it stays selected until changed.
  The slug never changes and the sheet does not show it.
- "Save" is off until something changed; outer spaces are no change.
  Only changed fields are sent, as `name`, `scope` and `answers`; choosing "Nobody set" sends null.
  A changed name or scope is checked in the sheet as New channel checks it.
- A save closes the sheet, and the channel's top, the sidebar and Home show the new name at once.
  A save shows no line on the channel's page.
- A refusal shows the server's message in the sheet, which stays open with what was typed.
- With no answer the app reads the nav again.
  It closes the sheet when the channel already holds the change; it says "Not sent: Yard did not answer" when it does not, and "Yard did not answer; the change may have been saved" when the read fails too.
