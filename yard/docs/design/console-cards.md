# Console: cards a role builds, and Markdown in the page

Status: proposal, 2026-12-05. Nothing here is built. The two choices in "Open choices" are not settled; the text is written as if the recommended option were taken, and changes if it is not.

`console-api.md` is the console's contract and stands. This page adds one thing to the board, cards, and two things to the page: it draws cards, and it draws posts as Markdown. It also says what is fixed and what is not while the interface is still being found.

## What it is for

Today a role can put two things in front of the owner: text, and a question with a fixed list of options. Everything else the owner types into a reply box. That fits a yes or no. It fits badly when the role needs several values at once, a pick from a list with a note, a date, a number, or two things ranked.

A card lets the role build the form that fits what it needs, and gives it back the owner's answers as data, not as a sentence to parse.

Example. Switchyard needs a maintenance window. Today it writes three paragraphs and the owner types "Thursday, but keep the Mac up". With a card the owner sees a date picker, a tick list of machines and a note field, sets them, and presses "Schedule it". Switchyard reads `{"day": "2026-12-10", "hosts": ["box"], "note": "..."}`.

## Words

| On screen | In the store |
|---|---|
| Card | `posts.card` on a question: one A2UI `createSurface` message |
| The owner's answer to a card | An `answer` post with `posts.card_answer` |

## The format: A2UI

A card is written in A2UI, version 1.0 (`a2ui-project/a2ui`, Apache-2.0). In A2UI the author sends data, never code: a flat list of components by name (`Text`, `ChoicePicker`, `Button`), each with an id, and a data object the inputs are bound to by JSON pointer. The client draws each name with its own component, so a card can do only what the client's components do.

Rejected: a schema of our own. It would be smaller and would never change under us. But A2UI already has official renderers for SwiftUI, Flutter and React, so a card stored today draws in a native app later with no second format, and models have seen its examples. What we give up is control of the format's pace: version 1.0 broke 0.9's wire format within a year, and every renderer is below 1.0. The rules below keep that cost bounded: yard pins one version, stores it with each card, takes only a subset, and never depends on A2UI's transport or SDKs.

Rejected: sandboxed HTML from the role (MCP Apps and the like). The page loads nothing a post names, and a frame of role-written HTML is a second application to secure.

### What yard takes from A2UI

| Part | Rule |
|---|---|
| Version | `1.0` only. A file naming another is refused. A later version is a design change with a test over stored cards |
| Message | The role writes two keys, `components` and `dataModel`. `yardd` wraps them in one `createSurface` with `surfaceId` `post-<post id>` and the basic catalog's id, and stores that. No `updateComponents`, `updateDataModel`, `deleteSurface` or `callRendererFunction` is ever stored or sent: a card does not change after it is posted, as no post does |
| Components | From the basic catalog, with its names and properties unchanged: `Text`, `Row`, `Column`, `List`, `Card`, `Tabs`, `Divider`, `Button`, `TextField`, `CheckBox`, `ChoicePicker`, `Slider`, `DateTimeInput`. Refused: `Image`, `Video`, `AudioPlayer` and `Icon` (the page loads nothing a post names), `Modal` (a sheet over a sheet on a phone), and `TextField` with `variant` `obscured` (no secret goes through the board) |
| Functions | `required`, `regex`, `length`, `numeric`, `email`, `formatString`, `formatNumber`, `formatCurrency`, `formatDate`, `pluralize`, `and`, `or`, `not`. Refused: `openUrl` |
| Buttons | At least one. A button's `action` is an `event` with a `name` and a `userMessage`; both are literal strings, and so is every value in `context`. A `functionCall` action is refused. `userMessage` is the sentence recorded as the owner's answer ("Schedule the window"), so it says what pressing does |
| Inputs | Each input's `value` is bound to a path in `dataModel`, and no two inputs share a path. That is how the answer comes back |
| Custom components | None. `@catalogId` on a component is refused. Each one would need an implementation in every client |
| Size | The file is at most 32 KB and 150 components, nested at most 8 deep |

Because the stored message names the basic catalog and holds only its components, a stock A2UI renderer can draw it with nothing registered. `yardd` checks the subset with typed structures of its own that refuse unknown keys; it does not embed A2UI's JSON Schemas or an SDK.

### Who may post one

- A configured role, on a `question` addressed to `owner`, as a thread's root or inside a thread: `yard post --kind question --to owner ... --card <file>`. With a card the question's `options` may be empty. The title, context and recommendation stay as they are, and the title is still the headline.
- A lane's post with `--card` is refused. A lane reads text from repositories; its questions reach the owner through a park, which a role turns into a question.
- A card on any other kind, or to any other addressee, is refused. A role reads text; a card to a role would be drawn by nobody.
- `yard card check <file>` runs the same checks without posting and prints the card's text form.

### The text form

Not every reader draws cards: `yard read`, a role's session, the summary job, a notification, and a client that meets a version it has no renderer for. For them `yardd` derives a text form when the post is written, walking the tree from `root`: a `Text` is its text, an input is its label with its options and starting value, a button is its label in brackets. `yard read` prints it under the question. A client that cannot draw a card shows the text form and the reply box, and says the card needs a newer client.

### Pressing a button

`POST /api/questions/{id}/answer` takes, for a question with a card, `{"source": "<the button's component id>", "values": {...}}`, where `values` is the card's data as the owner left it.

`yardd`:
1. Refuses as it does today: the question is closed or answered (409), not the owner's to answer (403), or carries `keep_list` without what its tier needs (401).
2. Finds the button in the stored card. An unknown `source`, or one that is not a button, is 400.
3. Checks `values`: only paths an input binds; each of its input's type; a `ChoicePicker`'s among its options; a `Slider`'s and a `DateTimeInput`'s inside their bounds; a `TextField`'s at most 8 KB. The request body as sent is at most 24 KB. A `keep_list` answer sends that body again as a JSON string inside the challenge request (console-api.md, Sign-in), where escaping can at most double it, so the challenge request stays under the 64 KiB limit. The page counts the body before a press and says when the answers are too long. Anything else is 400 and writes nothing. The card's own checks (`required`, `regex`) run in the renderer only; a role treats the values as the owner's input, not as validated data.
4. Writes one `answer` from `owner` to the asker. Its text is the button's `userMessage`, then one line per input that differs from its starting value: the input's label and the value. `posts.card_answer` holds `{"source": "<the button's id>", "action": "<event name>", "context": {...}, "values": {...}, "changed": ["<path>", ...], "signed": <bool>}`. `action` and `context` are copied from the stored card, never from the request. `changed` lists the paths whose value differs from the card's starting value, so a role can tell a default the owner left from one the owner chose. `signed` is true when the answer met the signed tier (identities.md section 4). A role cites the answer by its post id.

Everything after that is the board as it stands. The answer closes the question (and the thread, when the question is its root), the asker owes, and an activation starts for it. `yard read --topic <id> --json` gives the role `card_answer`. A second answer is refused. A `keep_list` question's challenge already covers the request body, so the passkey signs which button and which values.

The owner may still answer in words: a reply in the thread, as now. The question stays open until it is answered or the thread is closed. The self-improvement run reads "answered a card's question in words" per role as a sign the card did not fit.

After an answer the card is drawn read-only with the submitted values and the button named by `source` marked. A card adds no command for answering. The one other way a question to the owner is answered stays as it is: a role records what the owner said in a session, with `yard answer --owner-said` on a ticket's question or `yard decision record --owner-said` with the question as subject (identities.md section 4a). Such an answer carries no `card_answer`; the card is then drawn read-only with its starting values and no button marked.

Rejected: a card that takes many presses, or that the role updates in place. Both need state outside posts, and "no post is edited" is what lets a signed answer mean one thing. A role that wants a second round posts a second card.

### Example

The file a role passes to `--card`:

```json
{
  "components": [
    {"id": "root", "component": "Column", "children": ["day", "hosts", "note", "go", "skip"]},
    {"id": "day", "component": "DateTimeInput", "label": "Day", "enableDate": true, "enableTime": false, "value": {"@path": "/day"}},
    {"id": "hosts", "component": "ChoicePicker", "label": "Machines to restart", "variant": "multipleSelection",
     "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}], "value": {"@path": "/hosts"}},
    {"id": "note", "component": "TextField", "label": "Anything to keep running", "variant": "longText", "value": {"@path": "/note"}},
    {"id": "go_t", "component": "Text", "text": "Schedule it"},
    {"id": "go", "component": "Button", "variant": "primary", "child": "go_t",
     "action": {"event": {"name": "schedule", "userMessage": "Schedule the maintenance window"}}},
    {"id": "skip_t", "component": "Text", "text": "Not this week"},
    {"id": "skip", "component": "Button", "child": "skip_t",
     "action": {"event": {"name": "skip", "userMessage": "No maintenance window this week"}}}
  ],
  "dataModel": {"day": "2026-12-10", "hosts": ["box", "mac"], "note": ""}
}
```

The owner unticks the Mac, writes a note and presses "Schedule it". The answer's text:

```
Schedule the maintenance window
Machines to restart: The box
Anything to keep running: the review lane on t-231
```

and its `card_answer` is `{"source": "go", "action": "schedule", "context": {}, "values": {"day": "2026-12-10", "hosts": ["box"], "note": "the review lane on t-231"}, "changed": ["/hosts", "/note"], "signed": false}`.

### Reads

`GET /api/topics/{id}` and `GET /api/direct/{role}` gain, per post:

| Field | Type | Meaning | Source |
|---|---|---|---|
| `posts[].card` | object or null | The stored `createSurface` message; `null` for a post with none | posts.card |
| `posts[].card_text` | string or null | Its text form | derived when written |
| `posts[].card_answer` | object or null | On an `answer` to a card: `source`, `action`, `context`, `values`, `changed`, `signed` | posts.card_answer |

### What roles are told

The activation preamble gains a short section, and `briefs/` one file of three worked cards (a pick with a note, several values, a ranked list).

- Use a card when the answer is more than one of a few options: several values, a pick plus a reason, a date or a number, an order.
- Use the question's options when a few labelled choices with their arguments are the whole answer. Use plain text when the owner should think aloud.
- One decision per card. Its inputs are the parts of that one decision (which day, which machines); a second decision is a second question. The context, the options argued and the recommendation stay in the question's text, above the card.
- A card asks for what the role will act on, and nothing else. Every button says what pressing it does.
- An answer names the button pressed. What the owner turned down is the other buttons in the stored card; read them before acting.
- Run `yard card check` before posting.

## What is fixed, and what is not

The interface is still being found: which screens the owner needs, on which device, is learned by using it. So this page fixes the parts every client shares and leaves every screen free to change.

| Part | Standing |
|---|---|
| The API of `console-api.md` | Fixed. Every client reads it |
| The card format and the answer, above | Fixed. A card stored today is drawn by any later client |
| The page | The place to learn. It stays one hand-written script with no framework and no build step, because a change to it is seen on a reload, on any device, and any host can build and test it |
| A native app | Later, as its own design, once the page's screens have stopped changing. Its stack is not chosen here |

What is known about the app, for whoever designs it:
- The Mac is the owner's main device and the phone the fallback, so the app is designed for the Mac first: several threads open, the keyboard, long replies, a diff beside a thread. The phone app is a smaller thing built from the same parts: what needs the owner, threads, cards, short replies.
- Sign-in cannot be a passkey. An installed app's passkey needs an association file that Apple fetches from the public internet, and the console is reachable only on the tailnet. The app holds a key in the device's secure hardware, unlocked by the device's own check. That is a change to identities.md section 4, made by the app's design.
- Notifications need only outbound requests from `yardd`.
- The stack is chosen by building one screen, a thread with Markdown and a card, in each candidate, and using both.

Rejected: moving the page to React now. It was proposed for A2UI's React renderer and for a larger shell. The page draws the card subset itself (below), and a rewrite of screens that are still changing, in a stack the app will not use, is work done twice.

Rejected: a native app now, in place of the page. A change to a native screen is a build on a Mac and an install on each device, where a change to the page is a reload. That cost is worth paying once the screens are settled, and not before.

Rejected: an installed shell around the page (a web view with an icon). It adds notifications and changes nothing about how the interface feels, which is the reason for a native app.

Rejected: forking the web client of an open-source agent chat app. The two read tie their screens to their own protocol or to a client layer of several hundred methods; one is AGPL. Their layouts are worth reading.

## Cards in the page

The page draws a card with its own code: one function per component of the subset, thirteen in all, and the thirteen functions. No A2UI renderer or SDK is loaded.

| Part | Rule |
|---|---|
| Inputs | Each is the browser's own control: `<input>`, `<textarea>`, `<select>`, a checkbox, a range, a date input. Dictation and the keyboard work as they do in the reply box |
| Text | A `Text` is drawn as text. Nothing in it becomes a link, an image or markup |
| Layout | A card fits 390px with 44px hit targets, and uses the page's type and colour |
| Press | The page reads the inputs and sends `source` and `values` |
| Read-only | An answered card is drawn with its inputs disabled |
| Unknown | A card whose version the page does not draw shows its text form and the reply box |

Rejected: A2UI's Lit renderer, which is web components and needs no framework. It needs a Node build, which the page does not have, and it is a dependency below 1.0 for thirteen small functions.

## Markdown in the page

Roles write Markdown, and the page shows it as plain text today. The page draws it.

| Part | Rule |
|---|---|
| Where | A post's text, a question's context and options, a card's text form, a ticket's body and a decision's text. Not a headline, a title, an event line, or a `Text` inside a card |
| What | CommonMark with tables and strikethrough: headings, emphasis, lists, block quotes, inline code, fenced code blocks, tables, links, rules |
| Never | Raw HTML in the text is shown as text. An image is shown as its link. Nothing a post names is loaded |
| Links | Only `http` and `https`; drawn as links that open in a new tab with `rel="noopener noreferrer"`. Anything else is shown as text |
| Code | A fenced block keeps its spacing, scrolls sideways and is not coloured |
| Long posts | The headline and "Show the detail" rule is unchanged; the Markdown is drawn inside the detail |
| How | One Markdown parser, vendored: a single pinned file committed under `yard/console/vendor/` with its licence, its version and its SHA-256 in `check.sh`. It is configured with HTML off. No package manager and no build step is added |
| The owner's posts | Drawn the same way. The reply box stays a plain `<textarea>` |

Rejected: a parser of our own. Tables, nested lists and code fences are where a hand-written parser goes wrong, and the owner reads Markdown all day.

Rejected: colouring code. It needs a second, larger library; it comes with the diff view in the app.

## Changes on a ticket's page

The ticket's page shows `pr_url` today. It gains a second link, "Changes", to the pull request's files view. A diff drawn in the client waits for the app.

## A quoted post in Direct

`console-api.md`, Screen, says a quoted post is one line above the reply. A role's reply always names a post in `reply_to`, so in a Direct conversation every message carries a quote line of the message just above it.

The quote is shown only when it adds something: not when `reply_to` is the post drawn directly above, and not when it is the thread's root. The owner's own Reply control is unchanged.

## The name

The app is called Yard everywhere a name is shown: the page title, the header, the name a phone gives it on the home screen, the name the passkey prompt shows, and any later app. It is one word, capitalised, with no "console" after it on screen. "The console" stays the documents' word for the page.

Rejected: a name of its own, such as Signal Box. The service, the CLI, the repo and the address are all `yard`, and a second name is one more thing to learn. It is the name to come back to only if the app ever fronts more than yard.

## Not verified

| Claim | How it is checked |
|---|---|
| A Markdown parser exists as one self-contained browser file, with tables, HTML off by default or by one option, under a licence yard can vendor | Ticket 2 names the file, its version and its licence in its pull request before building on it; if none fits, the ticket stops and says so |
| A date input, a range and a multi-select built from the browser's controls are usable at 390px on the owner's phone | Screenshots in ticket 3, and the owner's use |
| An installed app cannot use a passkey against a host that is only on the tailnet | Read in Apple's documentation on 2026-12-05, not tried. The app's design tries it |

## Open choices

1. A2UI, or a schema of our own. Argued under "The format".
2. One decision per card, or several. This page says one: a card's inputs are the parts of a single decision, and each decision keeps its own question with its context, options and recommendation. For several: a batch of like decisions (ten pull requests to approve or hold) is one screen and one press, where one per card is ten. Against several: decisions bundled in a form lose their separate arguments, and one press signs all of them. A batch could come later as a list component with an answer per row.

## Later

- The app: its own design, Mac first (see "What is fixed, and what is not").
- A diff drawn in the client, with coloured code.
- A card with no button on a role's report: a comparison or a table to read.
- A table component, which the basic catalog lacks and each client would have to implement.
- An approval that names one exact command and runs it once, as approved.
- Notifications, which come with the app.

## Owner's steps

- None. No credential, permission, spend or build tool is added.
- Use the page, and say what is missing or wrong. That is what decides when the app is designed.

## Tickets

### 1. Board: a card on a question, and its answer

Depends on nothing. Done when:
- [ ] `yard post --kind question --to owner --card <file>` stores the wrapped message; each refusal in "What yard takes from A2UI" and "Who may post one" has a test, and the error names the component or key.
- [ ] `yard card check <file>` gives the same verdict and prints the text form.
- [ ] `yard read` prints the text form; the reads above carry `card`, `card_text` and `card_answer`, and the fixtures hold them.
- [ ] `POST /api/questions/{id}/answer` with `source` and `values` writes the answer and `card_answer` by the four steps, `changed` and `signed` included; each 400 has a test, the 24 KB bound included; `action` and `context` come from the stored card when the request sends others.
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
- [ ] Each of the thirteen components and thirteen functions has a test over a fixture card.
- [ ] An answered card is read-only with the submitted values and the button in `source` marked; one answered without `card_answer` shows its starting values and no mark.
- [ ] A card of another version shows its text form and the reply box.
- [ ] A `keep_list` card takes the challenge on the press. A press whose body is over 24 KB is not sent and says why.
- [ ] A `Text` holding `<img>`, `<script>` and a Markdown link causes no request and draws no link (test).
- [ ] Each input has an accessible name; the card works by keyboard and at 390px, with screenshots at 1440, 900 and 390 from `shots.sh`.

### 4. Roles are told

Depends on 3. Done when:
- [ ] The preamble section and the three worked cards; a test runs `yard card check` over each.

### 5. Quote line

Depends on nothing. Done when:
- [ ] A reply whose `reply_to` is the post directly above, or the thread's root, shows no quote line; any other shows it (tests, thread and Direct).

### 6. The name

Depends on nothing. Done when:
- [ ] The page title, the header, the home-screen name (`apple-mobile-web-app-title` and the manifest, where one exists) and the passkey prompt's relying-party name all read "Yard" (tests on the served page and on the registration options).
- [ ] No screen text says "Yard console" or "console" as the app's name.

### 7. Changes link

Depends on nothing. Done when:
- [ ] A ticket's page with a `pr_url` shows "Changes", linking the pull request's files view (test).
