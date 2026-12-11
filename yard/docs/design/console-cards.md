# Console: cards a role builds, and Markdown in the page

Status: proposal, 2026-12-05. Nothing here is built.

`console-api.md` is the console's contract and stands. This page adds one thing to the board, cards, and two things to the page: it draws cards, and it draws posts as Markdown. It also says what is fixed and what is not while the interface is still being found.

## What it is for

Today a role can put two things in front of the owner: text, and a question with a fixed list of options. Everything else the owner types into a reply box. That fits a yes or no. It fits badly when the role needs several values at once, a pick from a list with a note, a date or a number.

A card lets the role build the form that fits what it needs, and gives it back the owner's answers as data, not as a sentence to parse.

Example. Switchyard needs a maintenance window. Today it writes three paragraphs and the owner types "Thursday, but keep the Mac up". With a card the owner sees a date picker, a tick list of machines and a note field, sets them, and presses "Schedule it". Switchyard reads `{"day": "2026-12-10", "hosts": ["box"], "note": "..."}`.

## Words

| On screen | In the store |
|---|---|
| Card | `posts.card` on a question: the card as the role wrote it, with its version |
| The owner's answer to a card | An `answer` post with `posts.card_answer` |

## The format

A card is data, never code: a list of fields, a list of buttons and the fields' starting values. The client draws each field type with its own control, so a card can do only what the client's controls do.

The file a role writes has three keys. `yardd` stores it with `"v": 1`.

| Key | Holds |
|---|---|
| `fields` | 1 to 30 fields, drawn top to bottom in order |
| `buttons` | 1 to 4 buttons. Each has an `id`, unique in the card, a `label`, and `says`: the sentence recorded as the owner's answer ("Schedule the maintenance window"), so it says what pressing does. At most one has `"primary": true` |
| `values` | The starting value of every field that takes one, by the field's `key` |

Field types:

| `type` | Draws | Other keys | Value |
|---|---|---|---|
| `note` | A paragraph of plain text | `text` | None; it has no `key` |
| `text` | A text box | `lines`: `one` (default) or `many` | A string of at most 8 KB |
| `number` | A number box, or a slider when both bounds are given | `min`, `max`, `step`, each optional. `step` is greater than 0 and `min` is at most `max` | A number inside the bounds and, with `step`, on its grid counted from `min` (or 0 without one), within 1e-9 × `step`; a step so small that a double cannot tell its grid points apart (the value is 2^53 steps or more from the start) puts every value on the grid |
| `date` | A date picker | `time`: true adds a time; `min`, `max`, each optional, each in the field's format, `min` at most `max` | `YYYY-MM-DD`, or `YYYY-MM-DDTHH:MM` with `time`, inside the bounds |
| `check` | One tick box | | true or false |
| `pick` | A list to choose from | `options`: 2 to 50 of `{"label", "value"}`, each `value` unique (labels may repeat); `many`: true allows several | One option's `value` or `null` (nothing chosen), or an array of them with `many`, which may be empty and holds no value twice |

Every field but `note` has a `key`, unique in the card, and a `label`. A key is lowercase letters, digits and `_`.

| Rule | Detail |
|---|---|
| Unknown keys | Refused, at every level. `yardd` checks a card with typed structures of its own |
| Starting values | Each must be valid for its field. A `text` may start empty and a `pick` with nothing chosen, and each may be sent back so: no field must be filled before a press (see Later) |
| Size | The file is at most 16 KB |
| Nothing loaded | No field type takes a URL, an image or markup. A `note` and a `label` are drawn as plain text |
| No secrets | There is no hidden or password field. No secret goes through the board |
| Version | `v` is 1. A client that meets another shows the text form |
| The same checks everywhere | `yard card check`, the post and the answer run the same checks: the field types' rules above. Each refusal names the field's key and the rule it breaks |
| Options with a card | A question with a card may have `options`, but they are arguments in its text, not answers. The card's buttons are the only way to answer it by button: an answer with `option` to a card's question is 400 and names the card, and `source` or `values` to a question with no card is 400 as an unknown key. A reply in words stays allowed on both |

Rejected for now: A2UI (`a2ui-project/a2ui`), the open format for agent-built interfaces. It has stock renderers for SwiftUI, Flutter and React, and a card in it would draw in any of them. No client planned here uses one: the page draws cards with its own code, and the app's toolkit is not chosen. Without a stock renderer A2UI costs more and buys nothing yet. The same card is about twice the JSON (1,010 characters against 506 for the example below), a role must get 19 objects right where this needs 9, and each client implements thirteen components and thirteen functions where this needs six controls.

The door stays open. Every field type here has one A2UI component it maps to, so adopting A2UI later is a translation `yardd` applies when a stored card is read; no post is rewritten, and button ids and keys carry over, so recorded answers still line up. The other direction would lose A2UI's layout and functions. The choice is made again when the app is designed.

| Here | A2UI 1.0 basic catalog |
|---|---|
| `note` | `Text` |
| `text` | `TextField`, `shortText` or `longText` |
| `number` | `Slider` with both bounds, else `TextField`, `number` |
| `date` | `DateTimeInput` |
| `check` | `CheckBox` |
| `pick` | `ChoicePicker`, `mutuallyExclusive` or `multipleSelection` |
| A button | `Button` with an `event` action whose `userMessage` is `says` |
| `values` | The data model, one path per key |

Rejected: sandboxed HTML from the role (MCP Apps and the like). The page loads nothing a post names, and a frame of role-written HTML is a second application to secure.

### Who may post one

- A configured role, on a `question` addressed to `owner`, as a thread's root or inside a thread: `yard post --kind question --to owner ... --card <file>`. With a card the question's `options` may be empty. The title, context and recommendation stay as they are, and the title is still the headline.
- A lane's post with `--card` is refused. A lane reads text from repositories; its questions reach the owner through a park, which a role turns into a question.
- A card on any other kind, or to any other addressee, is refused. A role reads text; a card to a role would be drawn by nobody.
- `yard card check <file>` runs the same checks without posting and prints the card's text form.

### The text form

Not every reader draws cards: `yard read`, a role's session, the summary job, a notification, and a client that meets a version it does not draw. For them `yardd` derives a text form when the post is written: a `note` is its text, a field is its label with its options and starting value, a button is its label in brackets. `yard read` prints it under the question. A client that cannot draw a card shows the text form and the reply box, and says the card needs a newer client.

### Pressing a button

`POST /api/questions/{id}/answer` takes, for a question with a card, `{"source": "<the button's id>", "values": {...}}`, where `values` is the card's values as the owner left them.

`yardd`:
1. Refuses as it does today: the question is closed or answered (409), not the owner's to answer (403), or carries `keep_list` without what its tier needs (401).
2. Finds the button in the stored card. An unknown `source` is 400.
3. Checks `values`: exactly the card's keys, each valid for its field by the table above. The request body as sent is at most 24 KB. A `keep_list` answer sends that body again as a JSON string inside the challenge request (console-api.md, Sign-in), where escaping can at most double it, so the challenge request stays under the 64 KiB limit. The page counts the body before a press and says when the answers are too long. Anything else is 400 and writes nothing.
4. Writes one `answer` from `owner` to the asker. Its text is the button's `says`, then one line per field that differs from its starting value: the field's label and the value. `posts.card_answer` holds `{"source": "<the button's id>", "values": {...}, "changed": ["<key>", ...], "signed": <bool>}`. `changed` lists the keys whose value differs from the starting value, so a role can tell a default the owner left from one the owner chose. `signed` is true when the answer met the signed tier (identities.md section 4). A role cites the answer by its post id.

Everything after that is the board as it stands. The answer closes the question (and the thread, when the question is its root), the asker owes, and an activation starts for it. `yard read --topic <id> --json` gives the role `card_answer`. A second answer is refused. A `keep_list` question's challenge already covers the request body, so the passkey signs which button and which values.

The owner may still answer in words: a reply in the thread, as now. The question stays open until it is answered or the thread is closed. The self-improvement run reads "answered a card's question in words" per role as a sign the card did not fit.

After an answer the card is drawn read-only with the submitted values and the button named by `source` marked. A card adds no command for answering. The one other way a question to the owner is answered stays as it is: a role records what the owner said in a session, with `yard answer --owner-said` on a ticket's question or `yard decision record --owner-said` with the question as subject (identities.md section 4a). Such an answer carries no `card_answer`; the card is then drawn read-only with its starting values and no button marked.

A card is one decision. Its fields are the parts of that decision (which day, which machines), and every button answers the whole of it. A second decision is a second question, with its own context, options and recommendation. Rejected: several decisions on one card, such as ten pull requests to approve or hold. It is one screen and one press, but the decisions lose their separate arguments and one press signs all of them.

Rejected: a card that takes many presses, or that the role updates in place. Both need state outside posts, and "no post is edited" is what lets a signed answer mean one thing. A role that wants a second round posts a second card.

### Example

The file a role passes to `--card`:

```json
{
  "fields": [
    {"key": "day", "type": "date", "label": "Day"},
    {"key": "hosts", "type": "pick", "label": "Machines to restart", "many": true,
     "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}]},
    {"key": "note", "type": "text", "label": "Anything to keep running", "lines": "many"}
  ],
  "buttons": [
    {"id": "go", "label": "Schedule it", "says": "Schedule the maintenance window", "primary": true},
    {"id": "skip", "label": "Not this week", "says": "No maintenance window this week"}
  ],
  "values": {"day": "2026-12-10", "hosts": ["box", "mac"], "note": ""}
}
```

The owner unticks the Mac, writes a note and presses "Schedule it". The answer's text:

```
Schedule the maintenance window
Machines to restart: The box
Anything to keep running: the review lane on t-231
```

and its `card_answer` is `{"source": "go", "values": {"day": "2026-12-10", "hosts": ["box"], "note": "the review lane on t-231"}, "changed": ["hosts", "note"], "signed": false}`.

### Reads

`GET /api/topics/{id}` and `GET /api/direct/{role}` gain, per post:

| Field | Type | Meaning | Source |
|---|---|---|---|
| `posts[].card` | object or null | The stored card, `v` included; `null` for a post with none | posts.card |
| `posts[].card_text` | string or null | Its text form | derived when written |
| `posts[].card_answer` | object or null | On an `answer` to a card: `source`, `values`, `changed`, `signed` | posts.card_answer |

### What roles are told

The activation preamble gains a short section, and `briefs/` one file of three worked cards (a pick with a note, several values, a date with a number).

- Use a card when the answer is more than one of a few options: several values, a pick plus a reason, a date or a number.
- Use the question's options when a few labelled choices with their arguments are the whole answer. Use plain text when the owner should think aloud.
- One decision per card. Its fields are the parts of that one decision (which day, which machines); a second decision is a second question. The context, the options argued and the recommendation stay in the question's text, above the card.
- A card asks for what the role will act on, and nothing else. Every button says what pressing it does.
- An answer names the button pressed. What the owner turned down is the other buttons in the stored card; read them before acting.
- Run `yard card check` before posting.

## What is fixed, and what is not

The interface is still being found: which screens the owner needs, on which device, is learned by using it. So this page fixes the parts every client shares and leaves every screen free to change.

| Part | Standing |
|---|---|
| The API of `console-api.md` | Fixed. Every client reads it |
| The card format and the answer, above | Fixed for version 1. A card stored today is drawn by any later client, as it is or through a translation at read time |
| The page | The place to learn. It stays one hand-written script with no framework and no build step, because a change to it is seen on a reload, on any device, and any host can build and test it |
| A native app | Its own design, `app.md`: built beside the page, on Rune. A screen's layout is still decided on the page first |

What was known about the app when this was written. `app.md` now decides each point, and differs on sign-in and the stack:
- The Mac is the owner's main device and the phone the fallback, so the app is designed for the Mac first: several threads open, the keyboard, long replies, a diff beside a thread. The phone app is a smaller thing built from the same parts: what needs the owner, threads, cards, short replies.
- Sign-in was thought unable to be a passkey (`app.md`, Sign-in, finds a way). An installed app's passkey needs an association file that Apple fetches from the public internet, and the console is reachable only on the tailnet. The app holds a key in the device's secure hardware, unlocked by the device's own check. That is a change to identities.md section 4, made by the app's design.
- Notifications need only outbound requests from `yardd`.
- The stack is chosen by building one screen, a thread with Markdown and a card, in each candidate, and using them. A first round built it in SwiftUI, Flutter and Rune; Flutter was dropped on feel, and the other two remain.

Rejected: moving the page to React now. It was proposed for a stock card renderer and for a larger shell. The page draws cards itself (below), and a rewrite of screens that are still changing, in a stack the app will not use, is work done twice.

Rejected then, and since reversed by `app.md`, which builds the app beside the page and not in place of it: a native app now, in place of the page. A change to a native screen is a build on a Mac and an install on each device, where a change to the page is a reload. That cost is worth paying once the screens are settled, and not before.

Rejected: an installed shell around the page (a web view with an icon). It adds notifications and changes nothing about how the interface feels, which is the reason for a native app.

Rejected: forking the web client of an open-source agent chat app. The two read tie their screens to their own protocol or to a client layer of several hundred methods; one is AGPL. Their layouts are worth reading.

## Cards in the page

The page draws a card with its own code: one function per field type, six in all.

| Part | Rule |
|---|---|
| Controls | Each is the browser's own: `<input>`, `<textarea>`, `<select>`, a checkbox, a range, a date input. Dictation and the keyboard work as they do in the reply box |
| Text | A `note` and every label are drawn as text. Nothing in them becomes a link, an image or markup |
| Layout | A card fits 390px with 44px hit targets, and uses the page's type and colour |
| Press | The page reads the controls and sends `source` and `values` |
| Read-only | An answered card is drawn with its controls disabled |
| Unknown | A card whose version the page does not draw shows its text form and the reply box |

## Markdown in the page

Roles write Markdown, and the page shows it as plain text today. The page draws it.

| Part | Rule |
|---|---|
| Where | A post's text, a question's context and each option's For and Against (Fields, below), a card's text form, a ticket's body and a decision's text. Not a headline, a title, an event line, or any text inside a card |
| What | CommonMark with tables and strikethrough: headings, emphasis, lists, block quotes, inline code, fenced code blocks, tables, links, rules |
| Never | Raw HTML in the text is shown as text. An image is shown as its link. Nothing a post names is loaded |
| Links | `http` and `https`, drawn as links that open in a new tab with `rel="noopener noreferrer"`; and a link whose address starts with `#` and holds only letters, digits, `-`, `_` and `/` after it, which is a route of the page and is drawn as a same-page link with no new tab. Anything else is shown as text, `javascript:` and `data:` included. A bare `http` or `https` URL is a link too. `#<post id>` outside code jumps to that post in the thread: it is a move inside the page, not a URL |
| Line breaks | A single newline is a line break, not folded into a space: posts are written that way |
| Fields | A question's context items, an option's For and Against, and the recommendation are Markdown; an option's label is plain. A decision's text is Markdown where it is drawn in full and plain where one line stands for it |
| Code | A fenced block keeps its spacing, scrolls sideways and is not coloured |
| Long posts | The headline and "Show the detail" rule is unchanged; the Markdown is drawn inside the detail. A card from `yardd` with a `detail` (console-api.md Amendment 14) draws its text open, in Markdown, below the headline its first line repeats, and its `detail` closed under "Show the detail" in the fixed-width face, as written and never as Markdown |
| How | One Markdown parser, vendored: a single pinned file committed under `yard/console/vendor/` with its licence, its version and its SHA-256 in `check.sh`. It is configured with HTML off. No package manager and no build step is added |
| The owner's posts | Drawn the same way. The reply box stays a plain `<textarea>` |

Rejected: a parser of our own. Tables, nested lists and code fences are where a hand-written parser goes wrong, and the owner reads Markdown all day.

Rejected: colouring code. It needs a second, larger library; it comes with the diff view in the app.

## Changes on a ticket's page

The ticket's page shows `pr_url` today. It gains a second link, "Changes", to the pull request's files view. A diff drawn in the client waits for the app.

## A quoted post

`console-api.md`, Screen, says a quoted post is one line above the reply. A role's reply always names a post in `reply_to`, so in a Direct conversation every message carries a quote line of the message just above it.

That rule is replaced. A quote is shown only when the writer chose to quote. `reply_to` says which thread a reply belongs to and which post it answers, and by itself draws nothing: replies sit in a thread, and the thread already says what they are about.

| Who | How a quote is chosen |
|---|---|
| The owner | The Reply control on a post, as today: the composer shows the post quoted and the reply is drawn with its quote line |
| A role | `yard post --quote <post>`, a post of the same thread; refused without `--reply-to`, as a new thread has none. Without it a role's reply has no quote line |

The quote line is the quoted post's sender and its headline or first line, and a press jumps to that post. A post stores the id of what it quotes. `GET /api/topics/{id}` returns it per post as `quote` (a Direct conversation's posts are read there too: `GET /api/direct/{role}` gives thread rows and no posts, console-api.md, Amendment 2026-12-05 (5)): null, or `{"id", "sender", "line"}`, the quoted post's sender and its headline or first line cut at 140 bytes, filled in by `yardd`. A question draws a quote its writer chose, as any reply does. The page therefore draws a quote whose post it has not loaded. A press opens the thread at that post, loading earlier posts until it is on screen. The owner's reply stores a quote only when `POST /api/topics/{id}/reply` names a post in `reply_to`, which the page sends after the Reply control and after the passage Quote control; a reply written without either stores none. Roles are told to quote only when a reply answers a post that is not the latest in a long thread.

Rejected: no quote at all. Pointing at an earlier post is useful in a long thread with several writers. Rejected: a quote drawn from `reply_to` whenever the post answered is not adjacent. A role's reply always names a post, so in a busy thread most replies would carry a quote nobody chose.

A quote row is not drawn when the quoted post is the thread's root or the post drawn directly above, skipping events: the reader can already see it, whoever chose the quote. In a Direct conversation only the second test applies, as it has no root everything answers. The post keeps its `reply_to` and `quote`; only the drawing changes. Quoting a selected passage puts `> ` text in the body and sends `reply_to`, so the passage is stored as a quote but drawn only as its `> ` text: no quote row is drawn above a reply whose body begins with a `> ` block (t-363, D-289-1).

## The name

The app is called Yard everywhere a name is shown: the page title, the header, the name a phone gives it on the home screen, the name the passkey prompt shows, and any later app. It is one word, capitalised, with no "console" after it on screen. "The console" stays the documents' word for the page.

Rejected: a name of its own, such as Signal Box. The service, the CLI, the repo and the address are all `yard`, and a second name is one more thing to learn. It is the name to come back to only if the app ever fronts more than yard.

## Not verified

| Claim | How it is checked |
|---|---|
| A Markdown parser exists as one self-contained browser file, with tables, HTML off by default or by one option, under a licence yard can vendor | Ticket 2 names the file, its version and its licence in its pull request before building on it; if none fits, the ticket stops and says so |
| A date input, a range and a multi-select built from the browser's controls are usable at 390px on the owner's phone | Screenshots in ticket 3, and the owner's use |
| An installed app cannot use a passkey against a host that is only on the tailnet | Read in Apple's documentation on 2026-12-05, not tried. The app's design tries it |
| Each field type maps to the A2UI component the table names with nothing lost | Read against A2UI 1.0's basic catalog on 2026-12-05; no translator is written. The app's design writes one if it adopts A2UI |

## Later

- The app: its own design, Mac first (see "What is fixed, and what is not"). That design decides again between this format and A2UI.
- An A2UI renderer for the app's toolkit, as a contribution to it, if A2UI is adopted and the toolkit has none.
- A field the owner must fill before a button is pressed.
- A diff drawn in the client, with coloured code.
- A card with no button on a role's report: a comparison or a table to read.
- An approval that names one exact command and runs it once, as approved.
- Notifications. Since built for the installed page: console-api.md, Amendment 2026-12-05 (9).

## Owner's steps

- None. No credential, permission, spend or build tool is added.
- Use the page, and say what is missing or wrong. That is what decides when the app is designed.

## Tickets

### 1. Board: a card on a question, and its answer

Depends on nothing. Done when:
- [ ] `yard post --kind question --to owner --card <file>` stores the card with `v`; each refusal in "The format" and "Who may post one" has a test, and the error names the field or key.
- [ ] `yard card check <file>` gives the same verdict and prints the text form.
- [ ] `yard read` prints the text form; the reads above carry `card`, `card_text` and `card_answer`, and the fixtures hold them.
- [ ] `POST /api/questions/{id}/answer` with `source` and `values` writes the answer and `card_answer` by the four steps, `changed` and `signed` included; each 400 has a test: a missing key, an extra key, a value wrong for each field type, and the 24 KB bound. A card with two buttons of one `id` is refused; an answer that leaves a `pick` at `null` is written (tests).
- [ ] A `keep_list` question with a card takes the same tier as one without. An answer whose request body is 24 KB as sent, its text mostly quote marks and backslashes, gets its challenge and is written; one whose body is over 24 KB is refused with 400 (tests).
- [ ] A question with a card that a role answers with `yard answer --owner-said` or `yard decision record --owner-said` is answered as now, with `card_answer` null; closing its thread works as for any question.

### 2. Markdown in the page

Depends on nothing. Done when:
- [ ] The pull request names the vendored parser's file, version, licence and SHA-256; `check.sh` fails when the file's hash differs.
- [ ] Each place in "Markdown in the page", Where, draws Markdown, and each place it excludes does not (tests over the fixtures, which gain a post with a table, a nested list, a fenced block and a link).
- [ ] Raw HTML, an image, a `javascript:` link and a `data:` link in a post cause no request and draw no element of their own (test).
- [ ] No request leaves the origin (test).
- [ ] A wide table and a long code line scroll inside the post at 390px; the page does not scroll sideways.

### 3. Cards in the page

Depends on 1. Done when:
- [ ] A question with a card draws it by the rules of "Cards in the page"; a press sends `source` and `values`; a 400 shows its reason.
- [ ] Each of the six field types, with each of its optional keys, has a test over a fixture card.
- [ ] An answered card is read-only with the submitted values and the button in `source` marked; one answered without `card_answer` shows its starting values and no mark.
- [ ] A card of another version shows its text form and the reply box.
- [ ] A `keep_list` card takes the challenge on the press. A press whose body is over 24 KB is not sent and says why.
- [ ] A `note` and a label holding `<img>`, `<script>` and a Markdown link cause no request and draw no link (test).
- [ ] Each input has an accessible name; the card works by keyboard and at 390px, with screenshots at 1440, 900 and 390 from `shots.sh`.

### 4. Roles are told

Depends on 3. Done when:
- [ ] The preamble section and the three worked cards; a test runs `yard card check` over each.

### 5. Quote line

Depends on nothing. Done when:
- [ ] A role's reply with no chosen quote shows no quote line, whatever its `reply_to`. The owner's reply written with the Reply control shows its quote line (tests, thread and Direct).

### 6. The name

Depends on nothing. Done when:
- [ ] The page title, the header, the home-screen name (`apple-mobile-web-app-title` and the manifest, where one exists) and the passkey prompt's relying-party name all read "Yard" (tests on the served page and on the registration options).
- [ ] No screen text says "Yard console" or "console" as the app's name.

### 7. Changes link

Depends on nothing. Done when:
- [ ] A ticket's page with a `pr_url` shows "Changes", linking the pull request's files view (test).

### 8. A role quotes a post

Depends on 5. Done when:
- [ ] `yard post --quote <post>` stores the quote; a post outside the reply's thread is refused (tests).
- [ ] `posts[].quote`, with `id`, `sender` and `line`, is in `GET /api/topics/{id}` and `GET /api/direct/{role}`. The owner's reply stores a quote when the request names `reply_to` and none when it does not (tests, both cases).
- [ ] The page draws the quote line from `quote` alone, for a role's post and the owner's. A press jumps to the quoted post, and where that post is not among the loaded ones it loads back to it (tests, with a quote of a post outside the first page of Direct).
- [ ] The role preamble says when to quote (test on the built preamble).
