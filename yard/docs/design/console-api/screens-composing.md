### A post's actions

| Item | Rule |
|---|---|
| The hover bar, from 900px | While a post or a channel entry is hovered or has focus, a small bar shows at its top right, overlapping its top edge by 14px, and the post's background takes a faint tint. It holds "+1", 👍 and 👀, each reacting in one press; Add reaction, which opens a picker of every emoji with a search field; Reply in thread; Forward; and ⋮. Each has a tooltip and an accessible name |
| Reply in thread | On a channel entry it opens the thread beside the channel with its box in focus. On a post in a thread it is Reply: it selects the post, the box shows it quoted, the reply carries `reply_to`, and what is in the box stays |
| ⋮ and the right click | A right click anywhere on a post, ⋮ in the hover bar, or the menu key or Shift+F10 on a focused post opens one menu: at the pointer for a right click, under ⋮ otherwise, kept inside the window. Rows: Quote (only with text in the post selected), Reply, on a channel entry, a Direct message or any post in an open non-standing thread Mark unread or Mark read (Unread), Copy text, Copy link, each an icon, a label and its key (Q, R, ⌘C), then a separator and Share…. Escape, a click outside or scrolling the thread closes it. Arrow keys move through it and Enter acts. At every width a post can take focus, so a keyboard reaches the menu below 900px as above it |
| Copy link | Copies the address of the post. Opening that address opens the thread scrolled to the post, which is marked for 2 seconds. `#<post id>` in a body keeps linking |
| On iPhone | A swipe right on a post or an entry replies, as Reply in thread does. A swipe that starts inside a block that scrolls sideways (a wide table, a code line) scrolls it and does not reply; the system's back swipe from the screen's edge is unchanged. A long press on a post or an entry lifts it, as iMessage's tapback does: a small rounded reaction pill ("+1", 👍, 👀, Add reaction) just above it and a compact menu just under it: Reply, on a channel entry, a Direct message or any post in an open non-standing thread Mark unread or Mark read, Forward, Copy text, Copy link, Share… A tap outside closes both (app.md, Thread and post controls) |
| Share… | Opens the system's share sheet (`navigator.share` in the page) with the selected text or the whole post as a quote, then "— <Name>, in <place>". No link: the address works only for the owner. With no share sheet, it copies the same text and says "Copied" |
| Forward | Opens the destination picker on channels and roles, titled "Forward to". Choosing one opens a new thread there with the post quoted and "Forwarded from <Name> in <place>" linking the original, in the box, for the owner to add to and send |

### The destination picker

The app has one picker for where a thing goes.
It draws "Forward to" (A post's actions), and "Put on shelf" and "Which link?"
(The channel's shelf) (D-1372-1).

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

Anyone in a thread may react to a post: the owner and every role.
Reactions do not start a role's session, and yard gives no reaction a meaning of its own.

| Item | Rule |
|---|---|
| What is stored | One row per post, reactor and emoji, in `reactions` (`post_id`, `by`, `emoji`, `at`; key `post_id, by, emoji`). Any single emoji, and yard's own "+1", which is drawn as a "+1" chip and means agreement. 👍 means "go ahead" or "OK" and is a separate reaction. Reacting twice with the same emoji does nothing; removing one that is not there does nothing |
| Writes | `POST /api/posts/{id}/reactions` `{"emoji": "..."}` and `DELETE` with the same body, from the owner. `yard react <post> <emoji> --from <role>`, and `--remove`. A reactor is any configured role or the owner, as for a post |
| Reads | Every post in a thread read, and each entry's root, carries `reactions`: a list of `{"emoji", "by": [...]}` in the order each emoji was first used |
| Drawn | Chips under the post: the emoji and its count, tinted when the owner is among them. Each chip is a pill, its corners half its height at every text size (24 points at the default, the kit's Regular button, growing with the text), with a hairline border; the tinted one keeps its fill, and its hover, pressed and focus shapes follow the same corners (UNVERIFIED for focus). Chips wrap onto a second line rather than run off the post. Pressing a chip adds or removes the owner's reaction. Hovering it names who reacted |
| Delivered | A reaction reaches the post's author as an inbox item that reads "<Name> reacted <emoji> to your post <id>: <its first line>". It starts no activation, matches no `wake_on` and does not mark a running session to go again; it goes into the next eligible brief's **For your information** list like an fyi post. A thumbs up may not be read until the next session, so a role needing a go-ahead asks for a written answer. `yard wait --for` for a role outside yard still receives the inbox item. It is sent 5 seconds after the reaction; removed within those 5 seconds, it is not sent, and several reactions in them arrive as one item. A reaction to one's own post, and a removal after the item is sent, send nothing. A reaction to the owner's post marks the thread unread and sends no notification. In an unsubscribed thread nothing wakes the owner |
| What a reaction is not | An answer to a question card, an approval of anything on the keep list, or a request. Nothing replies to a reaction. Roles' briefs carry one line: react "+1" to agree instead of posting agreement, and react as a person would, sparingly; a thumbs up may wait until the next session, so ask for a written answer when a go-ahead is needed |

Settled in D-448-1:

1. Unread from a reaction.
   A thread is unread for the owner when the post rule for unread holds, and also when it holds a reaction by anyone but the owner, to a post the owner wrote, whose `at` is later than the time on the owner's `reads` row; with no `reads` row, any such reaction counts.
   `POST /api/topics/{id}/seen` moves that time forward on every call, even when the post id does not change, so opening the thread clears the mark.
   The same test feeds every `unread` the reads give: thread rows, channel and Direct counts, and Inbox's unread list.
   They stay booleans and counts of threads, and no read gains a reaction id.
   Muted, closed and non-member threads are left out, as for posts.
   Removing the reaction ends the mark.
2. The window is one pending item per author and post, and it is fixed.
   The 5 seconds start at the first reaction to that post by anyone but its author and do not restart.
   When they end, one item is sent if any of those reactions is still there.
   A reaction after the item is sent opens a new window.
   Reactions to two posts are two items.
   With one reactor the item reads `<Name> reacted <emoji> to your post <id>: <its first line>`; with several, `<Name> reacted <emoji> and <Name> reacted <emoji> <emoji> to your post <id>: <its first line>`, the reactors in the order they first reacted, each with its emojis in order, joined by ", " and a final " and ".
   The pending window is a row in `reaction_windows`, written with the reaction, so the CLI and the console, which write through their own stores, open it alike.
   `yardd` sends the items due every 2 seconds, so an item arrives 5 to 7 seconds after the first reaction.
   The window is settled at its deadline, not at the tick: a reaction or removal that arrives after the 5 seconds and before the tick first sends the item the window held, then applies.
   A reaction belongs to the window with `opened_at <= at < opened_at + 5s`, so one made in the millisecond a window ends opens the next.
   An author that is no longer a configured role when the window ends gets no item and its window is dropped.
   The item is a `post` from `yardd` to the author whose `reply_to` names the post; it is in no thread and starts none.
   Only `yardd` writes such a post: another writer's `post` with a `reply_to` is a post in that post's thread.
3. The owner's reaction does not make the owner a member.
   It does not join the reply line, the thread does not count toward bold or unread, and nothing later wakes the owner because of it.
   The chip still shows the owner among the reactors.
4. One emoji is the string `+1`, or exactly one extended grapheme cluster of at most 32 bytes whose first scalar is U+00A9 or above and is not alphanumeric.
   Skin tones, ZWJ sequences and flags pass.
   `ab`, `:+1:`, `é`, a CJK character, two emoji, and a keycap that starts with an ASCII digit are refused.
   The CLI and both console writes refuse with the words `a reaction is one emoji, or +1`: `yard react` exits non-zero and the console write returns 400.
5. An item is sent only when the post's author is a configured role.
   The owner as author gets only the unread mark.
   `yardd`, a lane, and any name that is not a configured role get nothing: the reaction is stored and drawn.
   A role that wrote in the thread is a member, so it gets its item.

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
| `/` | In every message box, a `/` typed at the start or after a space or line break opens the pack's skills, except inside code marks or a code block. Paths, links, dates and pasted text stay text. Each row shows name and description on one line; typing narrows to names starting with the query first, then names or descriptions containing it. The list shares the `@` list's keys, clicks, taps and VoiceOver. No match closes it |
| Skills on a post | Picking a skill or typing its full name then a space selects it: on the Mac and web it is a `/name` pill deleted whole, and on iPhone it remains text. Only names typed or picked in this box count; a draft keeps its selections. The sent text holds `/name`, and `skills` names each selected skill once; a skill alone can be sent. A sent post draws pills for its `skills` and other `/word` text as text. The pills do nothing when tapped. Editing a sent post changes no skills |
| Skills read | Read `GET /api/skills` on connection and again when `/` opens the list, showing the last read meanwhile. Before the first read show "Loading skills"; with no pack configured, open no list and leave `/` as text. A refused send, including one with a skill removed from the pack, keeps the draft and shows the server's message by the box. The controls row gains no button |
| `#` | In a new thread's box, typing `#` opens a panel of channels that are current, then General. Letters narrow it, and once typed they also match hidden channels, listed after the rest. A pick writes `#<slug>` (`#general` for General) and closes the panel, by the same rules as `@` |
| One channel | A thread is in one channel. Picking a second channel replaces the first `#<slug>` in the text. A `#` in a reply box is plain text: a thread is moved with ⋯, Move |

### Where a new thread goes

The text decides, by its picks, in this order.
`POST /api/topics` takes `work`, `to` and `tags`, and the page turns the picks into them.

| Picks | The thread |
|---|---|
| A piece of work | `work` is its slug; tagged roles go in `tags`; no `to`. The first tagged role is the addressee; with none tagged, the triage role is the addressee. The pick, not the text, gives the piece of work. The slug `general` is reserved for General: opening a channel with it is refused, so `in=general` and `#general` always mean General. A store that holds one anyway keeps it readable through `work=general`, and `in=general` marks General. The slug `inbox` is refused the same way, for `in=inbox` (t-1521); a channel that already has it keeps its own Mark all read (Writes, `POST /api/seen?in=inbox`) |
| General, or no channel, and no tagged role | No `work` and no `to`. The triage role is the addressee and places the thread. A thread whose only roles are the owner and the triage role reads as Direct with the triage role |
| General and one tagged role | No `work` and no `to`; the role goes in `tags`. The triage role is the addressee, as for any General thread, and the tagged role is subscribed, so the thread shows in General, where it was started. When the tagged role is the triage role it adds no subscriber, and the root's tag keeps the thread, a triage note, out of Direct. A thread sent `to` a role, with that role also tagged, is still Direct |
| No channel and one tagged role | `to` is that role: a new thread, Direct with it |
| General, or no channel, several tagged roles | The root is addressed to the first role named and the others are tagged, so each is subscribed and no other role gets it; the thread is in its channel and on no role's page. A role named twice counts once |

The triage brief lists all unhidden channels together, roles and the triage instructions, and the owner's other open threads whose newest post by anyone is within 48 hours.
The cutoff is fixed, not a setting.
A line after the threads counts older open threads omitted and gives `yard search --kind post <words>` to search them; there is no line when none are omitted.
If one-line entries still exceed the subject budget, the quietest threads are omitted first and included in that count.
Channels, roles and instructions are never omitted; if these cannot fit the brief still fails.
No thread is changed, closed or hidden, and app lists and `yard read --open-topics` are unchanged.

### The Direct box

A Direct thread is the owner and one role subscribed.
A talk with several roles is a thread in a channel.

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
- The control that closes sits at the foot of the opened text.
  While the text is open nothing is drawn above it; while it is closed, "Show more" or "<n> more lines" sits after the first part.
- It reads "Show less", for posts and code excerpts alike.
- On close, "Show more" (or "<n> more lines") is brought fully into the part of the thread that the sticky header and the composer do not cover, by the least scroll, at once and never smoothly; when it is already fully there nothing scrolls.
  It then has focus.
- Each control is a button that carries `aria-expanded`: `false` on the one that opens, `true` on "Show less".
- A card from `yardd` keeps "Show the detail" and "Hide the detail": its detail is a fold that holds a command and log names, not text cut short, and this list does not change it.

### Spacing

| Item | Rule |
|---|---|
| Section headings | In the left column, the lists, the channel and the rail: 13px, weight 600, the quiet colour, 14px above and 6px below |
| Day lines | 12px, a hairline each side, 14px above and 4px below |
| A channel entry | 10px above and below. The mark 34px. The root text 15px, cut at eight lines at every width |
