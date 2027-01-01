## How a channel draws its list

Channels, Direct conversations and open threads mount their complete message list and composer through `app/src/ui/conversation.rs`'s `Conversation` component (t-2994).
The host supplies its header and navigation shell, not a second message list or send box.
Another screen can attach channel/Direct or thread state under its own navigation id and draw it with `Conversation::hosted`; callbacks resolve that state even though the host is neither `Screen::Channel` nor `Screen::Thread`.
The nearest open host receives draft edits and sends; asynchronous thread answers retain their instance and read-sequence guards.
Hosted state survives covering sheets and is dropped with its host after navigation's exit transition.
Channel/Direct and thread adapters keep their existing row layouts, scroll/read tracking, threading controls, drafts, send errors, attachments, model choices and platform keyboard hooks; mounting adds no layout node.
Ticket Overview mounts the same thread posts and composer in its scrolling Comments section (t-2995).
Its ticket-keyed conversation state is owned by the page; the same host lookup routes edits, menus, reactions and asynchronous answers to it.
It has one comment thread, not a reply thread under each comment.

A channel, a role's page and a Direct conversation build and lay out only the rows near the screen, however many are loaded (t-2224), through Rune's virtualised list, which takes rows of differing heights and stays at the foot.
A row is a day line, a thread's entry or a message.

- A jump (the unread pill's step, a link to a post, the place a page was left) names its row, built or not, and scrolls to it.
- An older page lands above with what is on screen unmoved.
- Only a row that is built and on screen is read: an entry after its second there, a Direct conversation's newest post once it is in view.
- Tab and Shift-Tab go on from row to row through every loaded thread.
- The accessibility tree holds the built rows and some beyond the screen.
  A VoiceOver swipe moves to the next of them, and Rune scrolls what VoiceOver focuses into view, which builds the rows after it; a page scroll builds them too.
  UNVERIFIED on a device: a test covers the swipe with those same requests, without VoiceOver itself.

Rejected: a plain column of every loaded row, whose cost per redraw grew with each page read; a list of our own.

The thread view does not use it: it draws only the last 100 posts at first.

## Thread and post controls

What each control does is `console-api.md`'s: The thread's bar, A post's actions and Quoting a part of a post.
This section says how the app reaches them on each platform.
The swipe's tray is Rune's `SwipeRow`, the long press and right click its context menu, and the post's menu Rune's `Menu`.
The app builds only the swipe's gesture, below, since Rune's commits only past a share of the row's width.

- A thread's actions are one of Mark unread or Mark read, then Rename, Move and one of Unsubscribe or Subscribe, in ⋯: a sheet of rows on iPhone and a menu on the Mac.
  Unsubscribe shows while the owner follows the thread (`owner` is among its subscribers), Subscribe while it does not; either takes effect at once and reverses from the same menu.
  Subscribe sends `POST /api/topics/{id}/subscribe`, and the label changes only after the console takes it; a refused write leaves the label as it was and shows the refusal, as Rename does.
  Following again brings back no old notifications and moves no read mark.
  A menu opened from a row before the thread was read reads the thread, and shows its row disabled until the read lands, still reading "Unsubscribe"; if the read fails the row stays disabled and the rest of the menu works.
  Rename changes the title only after the console takes it; a refused write leaves the title as it was.
  The app ignores the thread summary field still sent by the server.
  Threads never close and are never muted, so the app has no Done, Reopen or Mute, and no swipe on a row.
  On an open thread the ⋯ also holds "Find in thread" (row `thread-find`) on both platforms, with ⌘F beside it on the Mac.
  It is not in the menu a list row opens, since no thread is open there, and not for a standing topic such as the Direct conversation itself; a message thread inside a Direct conversation gets it.
  Choosing it opens the find bar (Find in thread, below) with its field focused, and on iPhone the keyboard up; with the bar already open, it focuses the field.
- Mark unread and Mark read (t-1578; the mark is console-api.md's, Unread) are in the menu of every thread but a standing topic, from the open thread and from a list row.
  A row says Mark read when its thread is unread and Mark unread when it is not.
  The open thread's own ⋯ says Mark unread, since opening the thread read it, and Mark read only for a mark made after the one it was opened with, as from another device.
  Mark unread pressed in the open thread sends `POST /api/topics/{id}/unread`, and once the console takes it the app closes the thread and goes back to where the owner came from.
  From the press on, that screen sends no `/seen`, one already queued included, so the thread stays unread until the owner opens it; a refused write leaves the thread open, reading as before, and shows the refusal.
  Mark read sends `/seen` with the thread's newest post and no `mark`, which clears the owner's mark.
  Opening a thread sends the `mark` its read gave, so it clears that mark and no later one.
  Reading on screen never clears a mark: scrolling past a marked thread in a channel or a Direct conversation tells nothing, and it stays in the unread count and the unread pill.
  A marked thread with no new reply shows the unread sign with no number; with new replies its fold is as it was.
  In a channel and a Direct conversation the list row is the entry or the message, fold and all, so its post menu (below) holds the one that applies to its thread.
  A row read before another device's mark offers Mark read once the menu's read says the thread is marked.
- On a Mac, a place can keep its thread while the owner goes elsewhere.
  A read receipt that finishes while the thread is kept must not block later receipts when the owner returns.
  If Mark unread succeeds while that screen is kept, discard the kept screen: returning to the place must not reopen it and undo the mark.
  If the write is refused, the kept screen can read as before.
  Reopening the same thread from a sheet covering it must load the newly visible thread (t-2528).
- A row in a list opens that thread's ⋯ actions on a long press, and on the Mac on a right click too (`on_secondary_press`, as the post's own).
  This holds for every row of a thread in Recent (every filter), on Home and in a role sheet's Threads tab; the tab's rows read `place` from the thread list (console-api.md, `GET /api/topics`) for the same decision: `Direct` is the conversation itself and `Direct · <role>` a thread inside it, while a thread split out of one has the role's name there and the full menu, though its `direct_role` is set.
  A row's menu has no Thread details, so a row for a thread inside a Direct conversation offers Mark unread or Mark read, and Move; Details stays in the open thread's menu.
  A row for a Direct conversation itself opens no menu, since its actions would act on the whole conversation.
  Whether a row is inside a conversation is decided from the row's own data, so it holds before the thread loads, and a menu open on a row stays and acts on its thread when that thread is read elsewhere.
- On iPhone a post has no visible Reply control.
  A swipe right on it replies, on a thread's post, a channel entry's root and a Direct message alike (t-1017, D-1017-1).
  It commits at 64 points of travel: the haptic fires there, and a release past it replies.
  A release moving right at 600 points a second or more replies at any travel from 16 points, a flick, with the haptic at the release.
  Coasting does not impose a blanket no-reply rule.
  On a Direct message's non-selectable text, the tested two-step and eight-step 20-point flicks and slow 65-point swipe stop the coast without replying; the next flick at rest replies.
  On a thread reply's selectable text, those same gestures during a coast reply: the flicks give their haptic on release, and the slow swipe gives it at the commit distance.
  Rune can hand a horizontal drag on selectable text to the enclosing reply row while stopping the vertical coast.
  The gesture counts only while horizontal, its travel at least twice as wide as tall; a swipe left and a mostly vertical drag do nothing, so a list's scroll stays a scroll.
  The three numbers are named constants side by side in `app/src/ui/post_actions.rs` (`SWIPE_COMMIT`, `SWIPE_FLICK_SPEED`, `SWIPE_FLICK_MIN`), to be tuned once the owner has tried them.
  While the finger moves right the row slides by as much over the Reply of Rune's tray.
  Rejected: Rune's full swipe, which arms at the larger of a quarter of the row's width and the tray's width plus 24 points (about 100 points on a phone) and on a flick only opens the tray.
  A long press lifts the post, as iMessage's tapback does (t-1161): the screen dims around the post, a reaction pill sits just above it and a compact menu just under it, and a tap outside closes both.
  The pill is one row, the three quick reactions and Add reaction, 44 points tall with each button a 44-point target, its corners half its height, with a hairline border and a soft shadow.
  The menu is Rune's `Menu` with touch-sized rows, holding the rows `console-api.md` gives, with Edit after Reply (Editing a post), in this order: Quote (with text selected in the post), Reply, Edit (on a post the owner may edit), Mark unread or Mark read (on a channel entry, a Direct message, or any post in an open thread other than a standing topic), Forward, Copy text, Select text (on a Direct message), Copy link, Put on shelf (when offered) and Share.
  On a post in an open thread the mark action follows that thread's ⋯, including its rule for a later mark and closing the thread only after an unread write succeeds; this includes a thread inside a Direct conversation.
  When the menu does not fit under the post it opens above the pill, and on a post that leaves room for neither it sits at the window's foot over the post, with the pill raised to sit just above it, so the menu never covers the pill and both stay in the window.
  There is no sheet.
  On a thread's root in an ordinary thread the swipe does nothing and the row has no swipe action, but its long press and right click open the menu: Rune's row opens its context menu with no swipe action (Rune PR 9631).
- On the Mac, the hover bar shows on a post while the pointer is over it or it has focus: a pill 28 points tall over the post's top-right corner, half above it, so it takes no row.
  It holds the three quick reactions, Add reaction, Reply, Forward and More, each a 24-point target, with its corners half its height, a hairline border and a soft shadow.
  A right click or the menu key opens the post's menu, Reply, Edit, Forward and Copy text among its rows, Forward as on the iPhone and opening the same picker as the hover bar's.
- Rune issue for the owner to read before it goes out (not filed; the owner files it, and t-1017 links it).
  Title: "SwipeRow: a full-swipe commit distance in points, and a flick that commits".
  Body: "`SwipeConfig::full_swipe_fraction` is clamped to at least 0.25 of the row's width, and `SwipeRowBounds::full_swipe_distance` adds a floor of the tray's width plus 24 points, so on a 390-point phone row a full swipe arms at about 100 points at best.
  Messaging apps commit a swipe-to-reply at about 64 points, and on a quick flick of any length; `flick_velocity` only snaps the tray open.
  Ask: a `full_swipe_distance` in points on `SwipeConfig` that, when set, replaces the fraction and the tray floor, and a flick option that commits the first action on a release at or above a velocity once the travel passes a minimum, with the haptic at the commit."
  The 2026-12-27 pin includes point-distance and flick-to-commit controls on Rune's swipe-row state.
  The app's own gesture remains in place; a follow-up can check and adopt Rune's controls.
- Reply quotes the post, and the reply carries `reply_to`.
  A thread's root has no Reply in the swipe, hover bar or menu, except in a Direct conversation (`console-api.md`, "The root").
- Selecting text in one post offers Quote beside the selected lines (`Cx::selection_rects`), not the post: on iPhone just below the last line, on the Mac just above the first, and in the right-click menu.
  The floating Quote lies over the post's text, so its fill is opaque at rest, hovered and pressed, and it has no hint, which would cover the selection; it keeps its name and description for a screen reader.
  Quote on a channel entry or Direct message opens its thread first, as Reply does; in a thread, Quote stays there.
  Quote on a thread's root makes the reply answer the root.
  Share sends the selected text or the whole post however long, as a quote: the 2,000 byte cut is of what is written into the reply box.
  On Linux, with no share sheet, Share copies that quote with its author and place and shows "Copied" (console-api.md, A post's actions).
  A channel entry's root is cut at 600 bytes by the read, so Copy text, Share and Forward fetch the whole post first.
  Two taps on a reaction chip are written one after the other, in the order tapped.
  Add reaction offers every emoji of Unicode's list, skin tones included when searched.
- Each write and each platform's way in has a test.

## Editing a post

The owner changes the text of one of their own posts in place.
`console-api.md`, Post edits, owns the rules and the routes; this section is what the app does with them (D-1276-1).
Edit is a row of the post's menu: a long press on iPhone, a right click or the menu key on the Mac.

| Item | Rule |
|---|---|
| Where | Always in the post's thread, in its reply box. Edit on a channel entry's root or a Direct message opens that thread first, as Reply does. The boxes that start new messages never edit |
| Offered | Edit is hidden wherever the fields the app has show the post to be protected: another author, a decision, an answer, a post with a card, a first line starting with the word RATIFIED. A channel entry's read tells only the author and the root's text; a protected root that passes those is caught when its thread is read, with "This post can't be edited". The server still decides, and the app adds no field for this |
| The box | Edit sets the reply's draft aside (text, files, quote), and nothing in it is lost or changed. The box holds the post's Markdown, converted as a draft's is, under "Editing your post" and Cancel. Escape on the Mac is Cancel, once an open @ or # list is closed. Send reads Save, off while the text is unchanged or, on a post without files, blank. Save, once the server takes it, or Cancel ends the edit and puts the draft back. Cancel waits while a Save is out |
| Text only | +, and a paste or drop of files, add nothing while editing, and the post's files stay as they are |
| What waits | Reply (the swipe and Command-R too), Quote and a question card's Send answer leave the draft alone while its thread has an edit, and say "Finish or cancel your edit first" |
| One per thread | Edit on another post keeps the unfinished edit, focuses the box and says the same |
| Kept | An unfinished edit is kept on the device beside the draft, with the post's id and the revision it read, so it survives leaving the thread and a restart. The post the set-aside draft answers (its quote) is kept with it, so the draft comes back still answering that post; a reply already on its way when the edit began takes its quote with it once it is sent |
| A changed post | A Save refused for its revision keeps the typed text and shows "This post changed since you opened it" with the current text under it, read only. The box takes the new revision, so a second Save replaces that text. The app never saves over a changed post without a press |
| Other refusals | The typed text stays, under "Not saved: " and the server's reason |
| Sign-in | A Save refused for sign-in asks for it, and once signed in is sent once more without a second press |
| A lost reply | With no answer to a Save, the app reads the post back before it offers Save again ("Checking whether the edit was saved"). If the post holds the typed text, the edit is done |
| Typed while saving | Text typed while a Save is out stays in the box, as an edit of the new revision |
| The mark | "edited", a small secondary-colour line directly under the post's text, on every edited post, on a channel entry's root and a Direct message too. On iPhone its press area is 44 points; its accessible name is "Edited, show history" |
| History | Pressing the mark opens a dialog titled History, newest first: the text now, marked "Current", then each earlier version, each with the time it was written, which for the first is the post's own time. Each is shown as its Markdown source |

## Links in a post

What a post's text links to.
`console-api.md` gives `#<post id>` and `t-<n>` (The owner as a participant); this section is the app's whole list.
Nothing inside a code span, a code block or a link's own text is linked.
A reference opens where the thing lives, not in the screen the press came from: a post of a ticket's thread opens in that thread even from a Direct conversation.

| In the text | Opens |
|---|---|
| `#<n>`, digits only, not after a letter, digit, `/`, `#`, `@`, `.` or `-` | The thread holding post `<n>`, scrolled to it, with the post marked for 2 seconds. `GET /api/topics/{id}` takes any post of a thread and names the root. A 404 opens a page reading "No post #<n>" with Back |
| `P-<n>`, capital `P`, digits only, not after a letter, digit, `_` or `/`, not followed by a letter, digit, `_` or `-`; a number too large for a post id stays text | The same as `#<n>`: the thread holding post `<n>`, scrolled to it, with the 404 page "No post #<n>". The words stay as written |
| `PR #<n>`, `pull request #<n>`, `issue #<n>`, `<owner>/<repo>#<n>` | GitHub in the system browser, not a post: `https://github.com/<repo>/pull/<n>`, or `/issues/<n>` for an issue. `<repo>` is the one written, else the thread's ticket's repo, else the post's `repo`. With none of those the text stays text |
| `t-<n>` | That ticket's page, as `console-api.md` gives, with its "No ticket t-<n>" page for a 404 |
| `D-<t>-<n>` | Ticket `t-<t>`'s page at its Decisions tab, scrolled to that decision. A decision the page does not list opens the tab at its top |
| `#<slug>`, a letter first | That channel, when the channel list the app has loaded holds the slug, hidden channels included; otherwise text, never a not-found screen |
| `@<role>` | Direct with that role, when the role is in the roles the app has loaded; otherwise text |
| A URL, `https://` or `http://` | The system browser, sending no referrer |

Left as text, because the app has nothing to open for them: commit hashes, file paths and `path:line`, `DECISION-<x>-<n>` names, and the web page's own addresses.

Copy link on a post copies `#<post id>`, which links again wherever it is pasted into a post.
`console-api.md`'s Copy link row, which copies an address, is the web page's; the app has no address of its own to copy.

Each row has a test of its match and of where a press goes, including `PR #<n>` not opening post `<n>`, a reference in a code span staying text, and a post of another thread opening in its own thread.

## A stand-up

`console-api.md`, Stand-ups, owns what a stand-up's thread shows, what folds and where it opens (D-1513-1).
This section is how the app draws it (`app/src/ui/thread/standup.rs`).

| Item | Rule |
|---|---|
| Order | The summary, then the row "What the roles wrote · n posts", then, while the row is open, the folded posts as written, then every post that never folds, oldest first: the owner's, those to the owner, replies to the owner's and replies after the summary |
| Before the summary | In its place, "The roles are reading each other's reports. A summary follows."; after a close with none, "This stand-up ended without a summary.". A late summary takes the line's place |
| The row | A chevron after its words points down while it is closed and up while it is open. Opens and closes by a press and stays where it is, so the posts show under it. It is closed each time the thread is opened. With nothing folded there is no row |
| Opening | With the summary unread, or none, the thread opens at its head, so a discussion longer than the screen runs on below; all of it fitting, it sits at the foot. A read summary opens at the newest post. A later read of the open thread moves nothing |
| A long thread | Opened at its head, it draws every post, so the first reply follows the head. Opened at the newest post, it draws the last 100; scrolling to its top shows all the older ones at once, under the head, which stays where it is |
| A named post | A link, `#<n>`, a search hit, a saved item or a notification that names a folded post opens the row and goes to the post |
| Entries | A list's entry has no row: it shows the text the read gives, the summary once there is one. Its reply bubble opens the thread, or Reply does when there is no bubble. Its name, picture and time are the read's `standup.post_sender` and `standup.post_at`, so the role that wrote the text, else the root's; the picture, Forward and Share name the same one. Whether it can be edited follows the root. "Show more" and Copy text on it take the whole text of the post the read names (`standup.post`), not the root's |

## Dialog surfaces

Every app `Dialog` uses a surface derived from the theme's page and text colours, with a hairline in the theme's border colour and the theme's soft overlay shadow.
Compared with the app's painted page (`bg_base`), the surface is lighter in dark mode and distinguishable in light mode.
This is shared by all dialogs without changing their layout, focus, dismissal or actions (D-1373-1).

## Glyphs and words on buttons

A button whose action every phone user knows is a glyph, on iPhone and on the Mac.
A button that answers, confirms or changes something keeps its words.

| Action | Glyph |
|---|---|
| Send | an arrow pointing up |
| Back | a chevron pointing left |
| Attach, and Photo and File behind it | + opening its menu (The box on iPhone); the menu's rows keep their words |
| Previous and Next, in search's bar | chevrons pointing up and down |
| Close | × |
| Retry, on a file or image that failed | a circular arrow |
| Search and Settings | a magnifier and a gear |
| System at a glance | a gauge dial, which opens the System panel |

- Words stay on a card's answers and options, on Answer, and on Sign in and Cancel.
  A glyph there would hide what is being agreed to or sent.
- Every glyph is drawn in the mock's style: a 24-unit outline with a stroke of 2 and round ends, at 20 to 22px in the text's colour, from the same folder as the tab icons.
  A glyph is never a text character such as ⚙, ×, ⋯ or ›: those draw at the text's size, too small to see or hit.
  The same holds for marks that are not buttons, such as a row's › and a ✓.
  A button's glyph is 20 to 22 points.
  A mark inside a line of text, such as a fold's chevron, a ✓ or a status dot, keeps about the size of that text, so rows do not grow.
  Emoji reactions, words a person or role wrote, and arrows inside a sentence are not glyphs.
- Every glyph keeps its action's name as its VoiceOver label, shows it as a tooltip on the Mac while the pointer rests on it, and has a target of at least 44 by 44 points.
