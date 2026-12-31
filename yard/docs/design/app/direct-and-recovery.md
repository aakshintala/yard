## Server

| Where | Change |
|---|---|
| `/auth/login` | A body with `"token": true` is answered with `"token"` and `"expires_at"` (Unix ms) and no cookie: a new session of the cookie's kind, ended by `session_days`, `POST /auth/logout` sent with it, and `yard owner revoke`. `Authorization: Bearer` is accepted wherever the session cookie is: a request with it is authenticated by it alone, the cookie unread; a live session's token is not held to the `Origin` rule, and any other value is 401 even with a good cookie. A role's or a worker's token is no console session, and a console session's token is unknown to `/v1/command` |
| `GET /.well-known/apple-app-site-association` | The `webcredentials` list from `[console] app_ids`, as `application/json` with no redirect; 404 while it is unset. Besides the hosts every path takes, `Host` may be the `rp_id` host bare or on port 443, so the file can be forwarded from port 443 when `origin` names another port (`console-api.md`, #115) |
| `/auth/enrol`, `/auth/approve`, `/auth/collect`, `/api/passkeys/codes` | Not built: signing in at enrolment on the console's page, approving an app from the browser, and a code for another device (`console-api.md`, Passkey) |
| `POST /api/push/subscriptions` | Takes `{"kind": "apns", "token", "environment", "label", "key"}`, its only form since the Web Push form went (t-1129); `environment` is `sandbox` or `production`; `key`, optional, is the device's P-256 public key, raw X9.63 in base64, stored with the subscription and refused 400 `key` when malformed (Encrypted notifications) |
| APNs payload | The role-only alert, the badge, `device`, the subscription's id, `thread` when there is one and, for a record to confirm, its name as `confirm`; the ids are strings. A device with a key also gets `mutable-content` 1, `ct` and `enc` (HPKE of `{title, card_id, origin, subtitle, text}`); with no key, or when encryption fails, neither |
| Config | `[console] app_ids`, `apns_key_file`, `apns_key_id`, `apns_team_id`, `apns_topic`: kept settings |

## Direct

The owner's own posts carry their tick here and in a channel as in the open thread (console-api.md, Whether the role has it; t-1906): a channel's entry for a root the owner wrote, General included, and each of the owner's messages on a Direct page.
One implementation draws all three (`app/src/ui/thread/tick.rs`).
A long press on the tick shows its words and not the post's menu.

A role's page is one conversation of ordinary threads (console-api.md, Direct; P-13101, which replaces D-998-1).
Each message is a thread, drawn as an entry with its root, its fold and its own thread screen, as on a channel, at its root's start time (D-844-1).
The composer opens a new thread, and Reply answers in the message's own.
Rename, Move, Subscribe and Mark unread are in its menu as in any thread's.

The installed app does all this with no change, since it already draws a split thread so and `GET /api/direct/{role}` now answers `standing: null` and `threads: []`.
What it holds for a standing topic, below and under Recent rows, is how it draws an older server; against this one nothing reaches it.
A later ticket removes it from the app and from here (t-844):

- The posts of the standing topic that `GET /api/direct/{role}` names in `standing` are the conversation's own messages, read from `GET /api/topics/{id}` and drawn in time order: the sender's mark and name, the time, the text and its files.
  A post with `thread` set is in a message's thread and is not drawn in the conversation (D-998-1, replaced).
  The standing topic's root, `yardd`'s opening note, is not drawn, and the standing topic is not drawn as an entry.
- A thread split out of the standing topic is an entry, with its root, its fold and its own thread screen, as on a channel.
  Its entry sits at its root's start time (`at`), the order the read gives, and does not move when the thread gets replies; a new reply shows as the fold's unread count, and Needs you or the role's own post in the conversation brings it to the owner's attention (D-844-1).
  A conversation whose old parts jumped about would be harder to read than a chat list.
- Every message has the same Reply as a post in a channel.
  Reply opens the message's thread screen (`GET /api/topics/{message}`), and the reply sent there carries `reply_to` and lands in that message's thread.
  Reply, from the swipe or the sheet, opens the thread with its box focused and empty: nothing of the message is pasted into it (t-1017).
  A standing message gets a reply bubble once its thread has a reply, and pressing the bubble opens the thread: a message whose thread has a post (the read's `threads`) is drawn as an entry, with its bubble and its own thread screen, at the message's own place in time; later replies through the bubble go to that thread.
  The composer at the foot still writes to the standing topic (D-998-1, replaced).
- A thread in a Direct conversation (its read has `direct_in`) has Move in its bar: a menu of General and the channels.
  Move sends `POST /api/topics/{message}/place`, which splits the thread out of the standing topic.
  A channel selection places it there; General leaves the new topic Direct with the same role, so the split is visible but its place does not change.
  A failure shows in the bar as "Not moved" and why.
- A message's thread menu, on the Mac and the iPhone sheet, holds Mark unread or Mark read, Move and Details.
  Rename is left out, since it would act on the whole conversation (console-api.md, Direct).
  A message's thread inside a Direct conversation (its read has `direct_in`) shows neither Subscribe nor Unsubscribe; a thread outside one shows whichever the owner's follow calls for.
  Unsubscribing a thread inside a conversation may change where it is listed; that is today's behaviour, and Subscribe from its open page undoes it.
  A message with a thread is drawn as an entry with its text in Markdown, as a message without one is, so its links work.
- The thread bar of the conversation and of a thread inside it names the role and opens its page, never General: `yardd` sends `direct_role` for both, recorded from the standing topic itself and not guessed from who subscribes (t-1257).
  The bar of a thread inside it shows the thread's own title.
- The unread pill counts message threads and steps to the oldest root among them; Mark all read is unchanged.
- The page reads the standing topic with each read of its newest page, so a reply that lands there, and a message sent from the box (stored as a reply in the standing topic), shows at the foot of the conversation.
  A read that shows a post newer than the last one marked sends `POST /api/topics/{id}/seen` for it, since the conversation on screen shows it.
  On screen means visible to the owner (D-999-1): the list is at its foot, so the post is drawn within it, and the window is visible with the app in front.
  On the Mac the window is not minimised or hidden and the app is active; on iPhone the app is in the foreground.
  A post that arrives while the owner reads further up stays unread until they scroll to it; one that arrives while the window is hidden or the app is behind another stays unread until the window shows again with the list at its foot, and then the newest post drawn is marked seen.
  A post drawn at the foot while an earlier `seen` is out is told when that one answers.
  The standing topic is read on Home's 10 s clock together with the nav, so the nav can land first with that post counted unread: while the conversation is on screen at its foot and a post of it is drawn or about to be, the app keeps the role's count at what Home last drew, and it never goes up for that post.
  Once `seen` answers, the app reads the nav again, so the count and the bold in the sidebar and on Home drop at once and do not wait for Home's next read (t-999).
- The header's count is of the split threads; the standing topic and its message threads are not counted.
- A message of the conversation carries a post's actions as a thread's post does (Thread and post controls): on iPhone the swipe right and the long press's reaction pill and menu, on the Mac the hover bar and the right-click menu, and reaction chips under it (t-1007).
  Reply on a message opens its thread, as above; Quote on selected text puts the quote into the box, which sends no `reply_to`, and focuses it, opening the box on iPhone.
- On iPhone a message's text is not selectable in the conversation, so selecting never competes with the swipe or the long press (D-1007-1): a long press anywhere on a message, text included, lifts it with the reaction pill and the menu, and a swipe right anywhere on it replies.
  The menu has Copy text, which copies the message's Markdown, and Select text, which shows the text selectable in a dialog with the system's selection handles, a Done button above it and the Quote control under it once some text is selected (console-api.md, Quoting a part of a post).
  Quote closes the dialog and opens the message's thread with the quote in its reply box; Done and a tap outside return to the conversation with nothing written.
  There is no double tap to select: it would fight with the tap that opens a link.
  On the Mac the text stays directly selectable and a right click opens the menu.
  Threads and channels are unchanged.

## A role's state under Direct

Each role's row under Direct, on Home on the iPhone and in the left column on the Mac, carries `direct[].state` as a dot on the lower right corner of its picture, or of its mark when it has no picture (t-1376).
The rules are console-api.md's ("A role's state").

| State | Dot | Read to a screen reader |
|---|---|---|
| `working` | Filled green | "Coordinator, working" |
| `idle` | A hollow ring in the muted text colour | "Coordinator, idle" |
| `stuck` | Filled red | "Coordinator, stuck" |
| null | None | "Coordinator" |

The dot is 8pt, ringed 1.5pt in the row's background so it reads on any picture.
It does not move, and the row has no spinner or dot at its right edge; the unread weight and the unread count stay.
A live session's dot on the mark (`direct[].reading`) has the same corner, so it shows only on a row with no state.

## Recent rows

A row of Recent, on each of its filters, leads with the newest post's writer and their 36-point picture or mark, then the name, place and time on one baseline (at the plain text size; at larger sizes they wrap with nothing overlapping), then the post's text and, for a reply, "Replying to: <title>".
The owner's name is "You".
A divider begins at the text edge between rows.
A press, including on the picture, opens the thread.
A row for a post in a role's standing topic with the owner, or in a thread inside it, is the Direct conversation's, not a thread's (t-1169):

- Label: "Direct", never the channel the topic is stored under nor the read's `place`; otherwise "in <place>".
- Title: the thread's title appears after "Replying to:" only for a reply, using `direct_thread.title` inside a Direct conversation; a top-level Direct message has no reply line.
- Line: the newest post's text, at most two lines, or the full `root_text` when the newest post is the thread's root and that text is not empty.
  The standing topic's root is never shown.
  The text is one run of running text: its inline Markdown is drawn (bold, italic, strikethrough and inline code as spans; a heading bold; a link its label in the link colour, not pressable) and no marker shows, with headings, paragraphs, list items, quotes, table cells and code blocks joined by one space and line breaks removed.
  A style cut off by the two-line limit runs to the end without its opening marker.
  The same helper draws the Recent row's preview and the "Replying to:" title.
- A press opens the Direct conversation scrolled to that post (`last_id`) when it is a top-level message, even if newer messages have come since; for a thread inside it, that thread's screen.

The read marks such an entry with `direct_role`, and `direct_thread` when the newest unread post is in a thread inside it; Needs you's rows (`GET /api/needs-you`) carry both too, so a standing topic's Needs you row, on Recent and on Home, names the role or the thread's headline, never the root.
`yardd` names a standing topic once, by its role, with place "Direct", and a thread inside it by its own headline with place "Direct · <role>" (console-api.md, the thread read); its root comes as an empty `root_text`.
The app draws what `yardd` sends and matches no root text: every live server sends these fields (t-1257).
The standing topic's root post is never shown as a title or a preview anywhere in the app.
A notification row that comes to draw it follows the same rule.

A Needs you row's second line is "<asker> in <place>".
Every row whose thread is in a Direct conversation reads "<asker> in Direct", the standing topic and any other Direct thread alike, for example "Flywheel in Direct" (D-1485-1): a row with `direct_role`, or with no `work` and a `place` other than `General`.
"in General" is only for a thread really in General.

The standing topic opened or acted on from anywhere else is the Direct conversation too (t-1480, D-1480-1), so a role's conversation has one screen and no action that acts on all of it:

- Its row on a role's sheet, on the Threads tab, opens the role's Direct page, the same page and state as from Direct, not a thread screen, at every width when that page is not already on screen.
  Under 900 points Back returns to the sheet on its Threads tab.
  From 900 points this moves to another place, closing a sheet opened from a thread and leaving its thread kept.
  When the Direct page is already on screen, the press changes nothing.
- Its ⋯ offers no action `yardd` refuses for a standing root or that would act on the whole conversation: Rename, Move and Unsubscribe are left out.
  Below 900 points it starts with the subscribers (console-api.md, The thread's bar) and holds Details when there is any; with neither, and from 900 points, the ⋯ button is not drawn.
  No thread has the button until it is read, since only the read says whether it is a standing topic.
  A long press or right click on its Recent or Home row opens no menu.

Recent is the one list of threads across places, with three filters (console-api.md, Recent): All, Unread and Needs you.
Choosing Recent in the bar or column opens All.
Back from a thread returns to the filter and scroll position left.

- The unread dot is the accent colour, left of the picture, and takes no room from the text.
  The "needs you" tag is on the header line before the time.
  The time is never cut: the place is cut first, then the name.
  At larger text the header wraps with nothing overlapping.
- "Mark all read" is at the right of the head on All and Unread, at least 44 points tall on the iPhone, and only while a thread it can mark is unread (t-1521).
  One press sends one write, `POST /api/seen?in=inbox` with the newest `last_id` the read held, and asks nothing first (console-api.md, Writes).
  The rows go when the console takes the write, except one that has since had a later post.
  On All, a marked row keeps its dot until the next read, as the write does not say which marks it cleared.
  A thread in Needs you is not touched.
  A write that fails leaves the rows and shows the error under the control.
  A second press while one is in flight sends nothing.
- Needs you holds what needs the owner, in Needs you order (longest wait first): confirm cards on top, then entries.
  A thread is drawn as a Recent row with its tag; a park keeps its own row.
  Swipe, Select, the Mac's hover × and "Dismissed" work only on this filter.
  Next and Previous thread walk the rows of the filter on screen; "Next thread that needs you" is unchanged.
- From 900 points wide, on the Mac, a row has 18 points above and below its press row and 6 points between its lines; below 900 points it keeps 12 and 2.
  Each filter's list is at most 1000 points wide and centred in its card, dividers and "Show older" included; its scroll area stays the full width.
  A read row's preview is `text_muted` at every width, and an unread row's stays `text_base`; the name is `text_base` on both.

## The ticket a thread is about

A thread whose root names a ticket says which, as "About t-1484: <title>".
The title is the ticket's current one, `ticket_title` beside `ticket` in the reads (console-api.md); the app reads nothing more for it.
With no ticket the line is not drawn.
With a ticket whose title the console cannot read, the open thread reads "About t-1484.", not a link, and entries show no line.

- In an open thread it is the first line of the first block, wraps, and the whole of it is a link that opens the ticket's page.
- A channel's entry, and every entry of a role's Direct conversation whose root names a ticket, draws it on one quiet line under the starter's name, cut at the end with "…"; pressing it opens the ticket.
  A message of the conversation whose own post names a ticket draws the line too, with a thread or without one.
  A reply drawn under its root does not repeat it.
- A thread's queued or working roles appear as quiet elapsed-time lines at its foot; a short reply leaves them there until the session ends.
  Recent's rows under each filter and thread search results show the first such line instead of their preview.
  A role held up on its machine has other words (Role machines, below).
  Pick-ups alone draw no activity line (console-api.md, Whether anything is being done).
- A Recent row draws the same quiet line, which is no link of its own: the row opens the thread.
  Home's Needs you rows do not draw it.

At a text size over the plain one the quiet line wraps, as other cut lines do.
Ticket ids inside a message stay links of their own.

## A reply that is sent

- A reply that is sent belongs to the thread until it is known to have arrived.
  It is written to the app's saved state, beside the draft, before the request goes out, so it outlives the screen and the process: a screen of that thread opened again, or after a restart, starts with Send held and reads back, and a double post after a restart is the same fault as one after a reopen (console-api.md (A send that got no answer)).
- Nothing runs while no screen of the thread is open, with one exception: on the Mac, with the window closed, Home's read of nav goes on for the Dock count (On the Mac).
  A send with no answer only leaves the saved reply in place; the next screen of that thread sees it, holds Send and reads back at once, whether or not an answer ever arrived.
  An answer that does arrive with no screen open settles the saved reply by thread.

## How the app last ended

An iPhone app that ends with no system crash report leaves nothing to diagnose, so the app keeps its own record and sends it on the next launch (t-1177, D-1177-1).

- `app/src/ended.rs` keeps it in `ended/` beside the settings.
  A panic hook writes the panic's message, place, thread and backtrace, on any thread, then runs the hook it replaced.
  An `atexit` hook writes the backtrace of an `exit()` that no quit asked for: the Mac's Quit, a window closed off the Mac and the iPhone, and a `--measure-state` run end as asked and write nothing; a return from `UIApplicationMain` on the iPhone is recorded.
  A `running` file is kept only while the app is in front, since iOS ends a background app as a matter of course; left at the next launch with no panic and no exit, it reports an end from outside while in front: a kill by the system (a watchdog or memory limit) or a signal.
  On the iPhone "in front" also means active: the app switcher, Control Center or a system alert makes the app inactive without backgrounding it, and `running` is removed as it goes inactive and written again as it becomes active, so a swipe away of a working app from the switcher is not reported.
  A frame drawn while inactive writes none, and an end while inactive is not reported on the iPhone; that is accepted.
  An app that hangs never handles the change to inactive, so its `running` stays and a swipe away of it is still reported.
  On the Mac and Linux an app behind another window stays in front and keeps `running` (t-1704).
- These quits are not reported: on the Mac, a quit by an Apple event (`osascript -e 'quit app "Yard"'`), Command-Q, the menu's Quit, the Dock's Quit and a log-out; and the end of a `--measure-state` run.
  Each removes `running` as the quit starts and nothing writes it again.
  It cannot wait for the `atexit` hook: Rune ends a quitting Mac app with `_exit`, which runs none (t-1482).
  A kill from outside, a panic and an `exit()` that no quit asked for are reported.
- The `running` file names the build and launch time, the platform, device model and OS version, the installed copy of the app, and a reading of the app's memory footprint (`phys_footprint` from `task_info` on the Mac and the iPhone, the figure iOS ends an app by at the device's limit; the resident size on Linux) and of the screen in front, rewritten when the app comes to the front and then at most every 10 s while it stays there (t-1197).
  The report states each, as the last reading before the end, and how long the launch ran to that reading, so a memory kill (jetsam on the iPhone, which leaves no crash log) shows as a footprint near the device's limit, where a watchdog or a signal does not.
- The installed copy is the executable's path, its inode and its modification time, read once at launch (t-1705).
  An install writes a new file, so one of the three changes at every install, a reinstall of the same build included: the inode, since the running process pins the old file, and the modification time; the path too, a new container on the iPhone (UNVERIFIED).
  The next launch reads the copy again.
  When the report is an end from outside (no `panic` and no `exit`) and the copy `running` names differs from the copy this launch finds, its first line says the app was installed again between the two launches, so an install probably ended it, and the rest of the report reads as before.
  The report is still sent.
  A panic or an `exit()` report reads as before whatever copy is installed, since its cause is known.
  If either copy is unknown, or `running` came from an older app, the report reads as before (D-1705-1).
- Only `main` installs the hooks, so tests and `--snap` runs write nothing.
- The next launch turns what is left into a report of that bad end, a file of its own cut to 32 KB, and to 63 KB once escaped as JSON so the request stays under `yardd`'s 64 KB, with an id that is kept in its name.
  The report is kept as `collected-<id>` until the files it was made from are removed, and only then waits to be sent, so a launch ended while collecting makes no second report of the same end.
  Its name also holds a hash of each of those files: a later launch finishing it removes only them, and an end since then is a report of its own, even while the older one cannot be finished.
  Once the saved session is back the app sends the waiting reports, oldest first, through `POST /api/app-reports`, and deletes each as `yardd` takes it (t-1488; console-api.md, The app's reports).
  `yardd` posts each as its own, not the owner's, to the role `[console] app_reports` names; the app names no role.
  The first report refused or unsent stops the run, and it and the newer ones are sent at a later launch or sign-in: that covers an older `yardd` with no such route and one with the setting unset.
  A send that got no answer is sent again with the same id, which makes no second post.
  At most the 5 newest reports are kept.
  The one `report` file an older app left gets an id at the first launch and is sent once (D-1488-1).
- A field's text lens returns nothing once its screen has gone (`on_edit_opt`), so a key, IME or focus event that Rune or the system delivers after a sheet closes is dropped, not a panic (t-1177).
