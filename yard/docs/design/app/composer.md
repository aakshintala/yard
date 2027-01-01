## The box on iPhone

A thread reply draft shows a quiet, wrapping “Goes to …” line once it holds text, a tag, a quote or a file.
It names the tagged roles, else the quoted role, else the server's `reply_goes_to.lead`, followed by distinct `waiting` roles identified as waiting on the owner; `all` says “Goes to everyone”.
Labels follow Role names.
Tags and Reply update it immediately, and the thread's refresh updates the server's part; the server decides again on send.
Without `reply_goes_to`, only tags and quoted roles are shown.
The line is hidden during edits, on card notes, in stand-ups, and when no name is available.
In a channel's new-thread box on Mac, iPhone and iPad, an untagged draft shows "New thread goes to" and the answering role's display name.
An unset, removed or inactive answering role falls back to the triage role; a tag hides the line because tags take precedence.
The nav supplies the triage role and activation eligibility, and an older server that supplies no routing information shows no line rather than guessing.
The server decides the recipient again when the thread is sent.

The app builds the author, time and content layout of conversation rows and the message field and platform box from shared conversation controls (`app/src/ui/conversation.rs`).
The screen supplies the post content, its actions, draft and send handling; sharing the controls does not change how a thread keeps or sends a draft.

The reply box and the new-thread box on iPhone take the whole width, so the text has room.
Its controls are icons, and Photo and File sit in a + menu.

| State | What shows |
|---|---|
| Not focused | One capsule the width of the screen, with a hairline border and a soft shadow, floating above the tab bar. At its left, + in a filled grey circle; then the text field with the placeholder "Message <name>"; at its right end Send as an arrow icon once it holds text or a file, and nothing while it is empty. A draft longer than one line shows its first line, cut with an ellipsis |
| Focused | The box grows upward into a card the width of the screen. The text field is on top, at full width, and grows as text is typed, up to 40% of the screen's height. Under it is one row of controls: + at the left, and at the right the model picker, where the box has one (The model and effort picker), then Send as an arrow icon, dimmed while the box holds no text and no file. The tab bar is hidden while the keyboard is up: for this box, and for any other field, such as Search's, so it never floats over the keyboard (t-788) |
| Leaving the card | A tap outside the card, a scroll of the thread or channel, or the keyboard's own dismissal ends focus and returns the box to its one row. The draft, its text and its files, stays |
| The + menu | Rune's menu, anchored to +: "Photo" (the photo library, Rune's `Tx::pick_photos`) and "File" (the Files picker, Rune's `Tx::pick_files`). A later attach source joins this menu, not the row |
| Attached files | Their chips show above the box in both states: above the one row, and inside the card above the text field. An image's chip is its thumbnail, any other file's its name (Files on a post in the app) |

- Every control in the row is an icon of 22px with a target of at least 44 by 44 points, and a VoiceOver label: "Attach" and "Send".
- The Mac's box is described in The box on the Mac.
  iPhone keeps a plain text field: it has no formatting row.
- Selecting and the cursor, in every message box (t-1413):
  - A double tap selects the word.
    The selection, its handles and the edit menu stay until a tap elsewhere, typing, or a pick from the menu; Cut, Copy and Paste act on the selection.
  - In the closed one-line box the taps only open the card (D-1413-1): no later tap of the same double or triple tap selects anything or opens the menu, since the text has moved under the finger.
    Selection starts with the next tap in the card.
    An empty box behaves the same as before.
    One exception is Rune's: a second tap that lands before the keyboard has raised the card may open Paste | Select All, and selects nothing (D-1413-4).
  - The cursor of a focused box can be dragged by touch across lines, including empty lines.
    The pinned Rune contains fixes for dragging across line breaks (t-3039) and triple tapping to select a paragraph (t-3031); the latter ticket checks triple tapping on iPhone.

## The box on the Mac

The reply box and the new-thread box on the Mac format text as it is typed, as a chat app's box does, and send Markdown.
The field is Rune's rich text field (`rune-edit`, `TextEdit::rich`); the app patches nothing in Rune.

The box is one rounded rectangle (radius 22, padding 2, hairline border, the sheet colour) the width of the pane, in three rows:

| Row | What it holds |
|---|---|
| Formatting | Bold, Italic, Strikethrough; Link; Numbered list, Bulleted list; Quote; Code, Code block. Icons of 16px in groups split by a hairline, each with a tooltip naming its shortcut. A control whose mark covers the selection or the caret is drawn pressed |
| Text | The rich field, with the placeholder "New thread in #<slug>", "Message <Role>" or "Reply". It grows with its text up to 40% of the window's height (less the box's padding, from the window's height as last drawn), then scrolls |
| Controls | At the left: + (Attach, opening the picker), Aa (shows or hides the formatting row), the emoji button, @. At the right: the model picker, where the box has one (The model and effort picker), then Send as the up arrow, dimmed while the box holds no text and no file. In a box too narrow for every control, the picker and Send go to a line of their own together, still at the right |

- The controls row has one inset at both ends (t-1055): +'s glyph sits 14 points in from the box's left border and its foot (the padding and +'s 44 point target around its 20 point glyph), and Send's filled 44 point square sits 14 points in from the right border and the foot.
  Send's corner radius is the box's less that inset, 8, so the two corners are concentric; the box's radius is 22 so that this stays above nought.
  Send's square sits 12 points higher than the glyphs' targets, which reach the padding; the padding is 2 points so the box grows by only those 12.
- A double click selects the word and a triple click the paragraph, the text between two line breaks, on the first one whether or not the box had focus (D-1413-1, t-1413).
- Aa's choice is kept in the app's settings.
  The formatting row is shown at first.
- Shortcuts: Command-B, Command-I, Command-Shift-X (strikethrough), Command-Shift-U (link, with the selection as its text; Command-K stays search), Command-Shift-7 and Command-Shift-8 (numbered and bulleted list), Command-Shift-9 (quote), Command-E (code), Command-Option-Shift-C (code block).
  Return sends; Shift-Return starts a new line, and inside a list or a quote a new item or quote line (Lists and quotes, below).
  Tab moves focus from the text to Send, and Shift-Tab from the text back through the box's controls, as in any Mac form; Tab never inserts a character in plain text.
  The exceptions: inside a list item, Tab and Shift-Tab indent and outdent the item; inside a code block, Tab inserts a tab; with the @ list open, Tab picks the highlighted role.
- Link (D-938-1): the control and Command-Shift-U open a popover at the selection with two fields, Text and Link, Text filled from the selection.
  Return applies and Escape cancels.
  With no selection, an empty Text uses the URL as the text.
  With the caret in a link, the same popover edits it and adds Remove, which keeps the words and drops the link.
  A URL pasted over a selection makes the selection a link to it.
- Typed Markdown becomes formatting as it is typed: `**x**`, `_x_`, `~~x~~` and `` `x` `` when their closing mark is typed; `- `, `1. ` and `> ` at a line's start; three backticks on an empty line starts a code block.
  Command-Z right after undoes the conversion and keeps the typed characters.
- Lists and quotes (t-1000, D-1000-1).
  The new-line key is Shift-Return on the Mac and the keyboard's Return on iPhone, where Send is the button.
  The iPhone's box is plain text: Markdown typed stays as typed, and the same rules work on the text's own marks (`- `, `* `, `+ `, `1. `, `> `, indent by two spaces): Return on a marked line with text starts the next line with the mark (a number counts up); on an empty one it removes the mark (a nested one goes out two spaces first); Backspace right after a mark removes it and keeps the text.
  - `- `, `* ` and `1. ` at a line's start start a list item, and `> ` a quote, after a blank line or directly under a text line, as Markdown allows; the item is sent as a list.
    Typed at the start of an item or a quote line, a list mark of the other kind changes it (a bullet to a numbered item at the same level, a quote to an item) and `> ` makes an item a quote line; the item's own mark, or three backticks, stays text there.
  - The new-line key on an item or a quote line with text continues it: a new item, or a new quote line.
    On an empty item or empty quote line it ends the list or quote: the line becomes a plain line with no mark, and the caret stays on it.
    An empty nested item goes out one level first.
  - Backspace with the caret right after an item's or a quote line's mark removes the mark and keeps the text, on a plain line.
    On a nested item it goes out one level, as Shift-Tab does.
  - Rune's field keeps a line Shift-Return makes as a continuation of the line above (a soft break), drawn with the block's indent and no mark of its own, and its Backspace there joins the two lines.
    So the box never passes Shift to the field inside a list or a quote, and a line that becomes an item or a quote is made a line of its own.
- The emoji button opens the system's character picker (the one Control-Command-Space opens) at the caret.
- @ opens a list of the roles the nav names, filtered as more is typed, in a reply as in a new thread.
  The @ control and a typed `@` open it alike.
  Up and Down move in it, Return or Tab picks the highlighted role, a click picks a row, and Escape closes it.
  Picking one, or typing `@role` and a space (a display name as Role names says), puts the role in the text as a pill: one unit the caret steps over and Delete removes whole.
  A pill does what `@role` text does today (console-api.md, the composer): the post also goes to that role, so a reply's `tags` name each role with a pill in it, once each.
  Only a name typed after an `@` typed in this box (or picked from the list) becomes a pill when the space follows: a name already in the box that way, pasted or restored with the draft, stays text when a space is typed after it, and tags nobody.
  A paste, even of one character, closes the open list and opens none, in a reply as in a new thread (a pasted `@` starts no name), so a name part pasted and the rest typed is text too.
  An `@` typed right after a letter, digit, `_`, `-` or `.`
  starts no name (the thread reads no mention there), and the @ control puts a space first in that place.
  Picking a role replaces the whole name the caret is in, not only what is before it.
- `all` is the list's last row, after the roles, and names every role: it narrows, is picked, typed and drawn as a role's name is, and is sent as the name `all`, which `yardd` expands when the post is written (console-api.md, Tags), so a nav that is out of date misses no role (D-1601-1, t-1601).
  - A bare `@` then Return or Tab still picks one role: starting every role takes a pick of the row or a typed `@all`.
    The row stays last while the list is narrowed, except that a typed name that is exactly `all` highlights it.
  - It has no Copy button: a copied "cc @all" would look as if it reached every role and reach none.
  - The Direct composer and a Direct thread's reply box do not offer it, since more than one role means a new thread in a channel.
    There `@all` is plain text.
  - The row stands even when the nav names no role or has not been read.
    `all`, whatever its case, always means every role: a role whose display name is `All` is not named by it.
    Its own row still picks it, and the box then writes its id.
    A longer name that starts with it, such as "All Hands", still wins as the longest match.
- What is sent is Markdown: bold `**`, italic `_`, strikethrough `~~`, a link `[text](url)`, lists as `- ` and `1. `, a quote as `> `, code in backticks, a code block fenced with backticks (three, or one more than the longest run of backticks inside it, so a line of ``` in the code never closes it), a pill as `@role`.
  A link's URL may hold balanced parentheses.
  A link applied to a selection keeps the selection's edge spaces outside the link.
  Text inside a code mark or a code block is sent as it stands, with no escaping of its own characters; Markdown characters typed as plain text elsewhere are escaped so they read as typed: that includes an `&` that opens an entity (`&copy;` is sent as `\&copy;`) a line that starts with four spaces (its first space is sent as `&#x20;`, so it is not a code block), and a `<` before a letter, `/`, `!`
  or `?`
  (`<https://x>` is sent as `\<https://x>`, so it is not a link or a tag).
- A paste of plain text that is Markdown is converted as if typed, escapes included: pasted `\*x\*` is the text `*x*`.
  A paste of rich text (from a browser or another app) keeps bold, italic, strikethrough, links, lists, quotes and code, and drops every other style: fonts, sizes, colours and underline.
  Markdown lists nest by their indent, as Markdown does (a child indented two, three or four spaces under its parent is one level down), and a blank line between two items or two quotes is read as one list or quote (a loose list), with no empty paragraph; the box keeps no loose mark and writes it tight (`- one\n- two`).
  A numbered list always counts from 1: Rune draws a numbered list from 1 and holds no start value, so Markdown that starts at 5 is read as 1, 2, … and written so (OPEN: keeping the start needs Rune to draw it; until then the box would show `1.`
  where it sends `5.`, which the drawing rule forbids).
  A paste into a code block is plain text.
  Command-Shift-V pastes plain text with no conversion: the box asks for the clipboard itself and inserts its text as it stands, so `**bold**` stays literal and a URL is not linked, and a single pasted character is never read as typed.
  A pasted name of a role is plain text.
- A draft keeps an open name still being typed, including at the end of a line, in the new-thread and reply boxes on both platforms.
  After restoration it can still be completed or settled on Send; an older draft or a name already plain text stays plain text.
  A pasted name or one closed with Escape is not an unfinished typed name.
- The draft is saved as the Markdown it would send, and read back through the same conversion, so a draft and its sent post never differ.
  A pill and a `@role` pasted as text are the same Markdown, so the draft also keeps where its pills stand; read back, only those are pills, with or without the nav, and any other `@role` is text.
- What the box shows is what the thread draws: a post just sent renders with the same marks it had in the box.
  A case where they differ is a bug, and the app's tests hold one round trip (box to Markdown to box, and box to Markdown to the thread's drawing) for every row of the formatting row and for a pill.
- Underline, colour, headings, tables, images inline and yard's slash commands are not offered: Markdown posts have no underline, and yard's commands are the CLI's.
  A typed `/` picks a skill from the pack as in console-api.md, The box; the list shares the `@` list's keys, pointer and accessibility behaviour.
  On the Mac a picked or fully typed skill is a `/name` pill, removed whole by Delete and kept in the draft; on iPhone it stays text with the pick kept alongside the draft.
  Pasted names stay text and editing a sent post changes no skills.
- Every control has a VoiceOver label, its tooltip text, and is reachable by Tab and Shift-Tab from the field.
  Dictation and the system's text input work in the field as in any Mac text field.
- Files attach as in Files on a post in the app: by +, paste and drop.
  Their chips show above the text row, an image's as its thumbnail.

## The model and effort picker

A small text control just before Send, on the Mac in the Controls row and on iPhone in the focused card's row with a target of at least 44 by 44 points; the unfocused capsule does not show it.
It reads the model's pick, then the effort's when that is not Auto ("Auto", "Opus", "Auto, High", "Opus, High"), and its accessible label is "Model: <pick>, effort: <pick>", or "Model: <pick>" where there is no Effort group.
A press opens Rune's menu with a "Model" group (Auto, then what the server lists, and in a reply box the thread's own pick where the list lacks it) and an "Effort" group (Auto, Low, Medium, High), the current one of each ticked.
The reads and writes are console-api.md, Model picks.

- A reply box shows a group when the thread's `model_pick` or `effort_pick` is not null.
  A new-thread or Direct box shows a group when a role the message would start (any role, when none is named) lists models or efforts.
  With neither group there is no control and no gap, and a reply box that is editing a post has none.
  A pick the named roles do not offer is not sent.
- In a new thread or a new Direct message the picks go with the send, and the box goes back to Auto.
  A new-thread draft keeps its picks.
- In an open thread a change is written at once.
  One write of each pick is out at a time: a pick made meanwhile is sent after it, and only the last one's outcome counts.
  A write refused or not answered puts the old value back and shows the box's usual error.
- A server without these fields shows neither the picker nor the names on posts.

## A post's header

A post's header is its author and time.
A post by a role that lists models then names the model that wrote it, "· Sonnet", in the secondary text colour, in a thread and on a Direct page; nothing when the post has no model, and never its effort.
Where the header is too narrow, as at the largest text sizes, the name goes to a line of its own.
A post that names its model is never grouped under the one before: each has its header.

In a thread and a channel entry, after the time and model, show the post's `for` names as "to a, b", then its `fyi` names as "fyi a, b", in secondary text and in its accessible label.
Use role labels, falling back to ids; `owner` is "you" and `all` is "everyone".
Empty lists show nothing, including when an older server sends neither field.
In a Direct thread omit both lists when they name only its role and the owner; if another role is named, show all names.
On a question card to the owner omit "you", already expressed by the card.
Names wrap onto their own line when the header is narrow, without clipping, including at the largest text size.
A post naming recipients has its own header.
These rules apply to every writer, not mentions in the text; Inbox, Recent, Search, events, folded answers and the web page do not change.

## Role machines

Built (t-3060, and t-3256 for the controls): [role-machines.md](../role-machines.md), section 9, lists the surfaces; console-api.md, "Role machine fields", owns the fields.
The Mac and the iPhone draw the same words, from `app/src/client/machines.rs`.
The selected machine and the actual one are always said apart, an unknown one as "unknown"; a selected machine never stands in for an actual one.

- A role's sheet has Machines under Now: the default machine, each placement with its generation, and each activation with its selected and actual machines, state, reason, delivery, generation and account.
  An older server sends none, and the section is not drawn.
- An open thread's foot, Direct or channel, has a session line only when the session is held up on its machine, as defined below: "Flywheel A-8 · selected machine box · actual machine box · stop pending: waiting for confirmed termination · delivery pending".
  That route is the session's own and never changes.
  A selected-machine line appears only for roles with a saved thread machine different from the default: "Selected machine for Flywheel, Surveyor: mac, set for this thread (default box)".
  A saved machine equal to the default stays saved but draws no line.
  A role with a list has no default, so its line names the list: "mac, kept for this thread (new work: first free of box, mac)".
  With no machine lines or working line, the foot and its rule are absent.
- A role held up on its machine is never drawn as "is working" or "is waiting to start".
  Held up means blocked, waiting for a machine, stop pending, state unknown, running elsewhere than selected, or started with a message not known to be delivered.
  Recent, its Needs you filter, a channel's entries and thread search results then say the state first: "Flywheel: waiting for machine · …".
- With two or more configured machines the app has the controls; with one, or from an older server, there are none.
  The choices are the machines in `/api/system` `hosts` that report role readiness.
  In the sheet's Machines, Change default sits under the default.
  A role with a list shows "New work: first free of box, mac" instead and has no such button: only the config changes a list.
  A thread's ⋯ holds Machine, which lists each of its roles with that role's machine; picking one opens a dialog that lists the machines with the current one marked.
  The thread's foot names machines and is not a control.
  No screen is added.
- Machine is in the ⋯ of the thread's own bar, not in a list row's menu, which has not read the thread.
  A role's Direct conversation has none: its menu holds Details alone (D-1480-1).
- A thread the role has not run in is placed there.
  One it has run in is moved: the request goes without `confirm`, the dialog shows the server's text, and only Confirm sends it again.
  Abandoning a lost machine is a separate button, offered when the old machine is unreachable, under its own warning.
  A refusal is shown in the server's words.
- A request with no answer is not sent again until the state has been read back, even after the dialog is closed and opened again: the dialog says what Yard now holds, or offers Check again.
  The app keeps this while it runs.
- The comments at a ticket's foot name machines but have no controls.
- A session's page has the same words on a line under its facts, and says its state in place of "running".
  A ticket's Sessions rows name both machines in place of the one host.
  Where nothing is recorded there is no line.
- System's Machines tab has a Roles row in every machine's block, connected or not: readiness, when its worker was last seen, failed role starts or the hold with the command that clears it, and each role activation and helper job placed there.

Remote placement stays disabled: the server refuses it, and the app shows the refusal.
