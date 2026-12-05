# Console: cards a role builds, and the page's move to React

Status: proposal, 2026-12-05. Nothing here is built. Two choices in "Open choices" are not settled; the text is written as if the recommended option were taken, and changes if it is not.

`console-api.md` is the console's contract and stands. This page adds one thing to the board and changes how the page is built.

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

Rejected: a schema of our own. It would be smaller and would never change under us. But A2UI already has renderers for React and for SwiftUI, so a card stored today draws in the page and in a native app later with no second format, and models have seen its examples. What we give up is control of the format's pace: version 1.0 broke 0.9's wire format within a year, and every renderer is below 1.0. The rules below keep that cost bounded: yard pins one version, stores it with each card, takes only a subset, and never depends on A2UI's transport or SDKs.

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

Because the stored message names the basic catalog and holds only its components, a stock A2UI renderer draws it with nothing registered. `yardd` checks the subset with typed structures of its own that refuse unknown keys; it does not embed A2UI's JSON Schemas or an SDK.

### Who may post one

- A configured role, on a `question` addressed to `owner`, as a thread's root or inside a thread: `yard post --kind question --to owner ... --card <file>`. With a card the question's `options` may be empty. The title, context and recommendation stay as they are, and the title is still the headline.
- A lane's post with `--card` is refused. A lane reads text from repositories; its questions reach the owner through a park, which a role turns into a question.
- A card on any other kind, or to any other addressee, is refused. A role reads text; a card to a role would be drawn by nobody.
- `yard card check <file>` runs the same checks without posting and prints the card's text form.

### The text form

Not every reader draws cards: `yard read`, a role's session, the summary job, a notification, and a client that meets a version it has no renderer for. For them `yardd` derives a text form when the post is written, walking the tree from `root`: a `Text` is its text, an input is its label with its options and starting value, a button is its label in brackets. `yard read` prints it under the question. A client that cannot draw a card shows the text form and the reply box, and says the card needs a newer page.

### Pressing a button

`POST /api/questions/{id}/answer` takes, for a question with a card, `{"source": "<the button's component id>", "values": {...}}`, where `values` is the card's data as the owner left it.

`yardd`:
1. Refuses as it does today: the question is closed or answered (409), not the owner's to answer (403), or carries `keep_list` without what its tier needs (401).
2. Finds the button in the stored card. An unknown `source`, or one that is not a button, is 400.
3. Checks `values`: only paths an input binds; each of its input's type; a `ChoicePicker`'s among its options; a `Slider`'s and a `DateTimeInput`'s inside their bounds; a `TextField`'s at most 8 KB, and `values` as a whole at most 48 KB, so a filled card always fits the 64 KiB request limit. Anything else is 400 and writes nothing. The card's own checks (`required`, `regex`) run in the renderer only; a role treats the values as the owner's input, not as validated data.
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

## The page moves to React

The page is one hand-written script with no framework and no build step. That was right for five tabs. It now holds a chat app's shell, and cards need a renderer that exists for React and not for a plain page worth keeping.

| Part | Rule |
|---|---|
| Stack | React, TypeScript and Vite. Source in `yard/console/src/`, built to `yard/console/dist/`, which is not committed. `yardd` serves `dist` |
| Contract | `console-api.md` is unchanged but for the quote-line rule and the name below: the same endpoints, fixtures, routes, keys, layout widths and rules. `check.sh` still holds the fixtures to the doc |
| Text entry | Every place the owner writes stays a plain `<textarea>` with the one key handler it has now, so dictation works. No rich-text editor |
| Dependencies | `react`, `react-dom` and the A2UI React renderer at run time. Anything further is named with its reason in the ticket that adds it. No router, state or styling library: the hash routes and polling stay hand-written, and `app.css` carries over |
| Outside requests | None, as now. The bundle, the fonts and the renderer are served by `yardd` |
| Build | `npm ci --ignore-scripts` and `npm run build`, from a committed lockfile; every documented command keeps `--ignore-scripts`. Node is pinned to major 24: `engines` in `package.json` and a `.node-version` file, which CI reads; CI on 24 is the reference when two hosts' builds differ. CI's `check` builds and tests the page. The install steps build it beside `yardd`, into a temporary directory renamed into place, so a half-written build is never served; when the build fails the step fails, says so, and the previous build stays served. A host that serves the console needs Node; a host that only runs lanes needs it only for console tickets. This design adds no allow rule for `npm` to any guard |
| New toolchain | React and a Node build are a new kind of dependency for yard. Taking them on is decided by this page, before ticket 3, and not in a ticket's review |
| Parity | The new page is built against the fixtures until it matches the old one at 1440, 900 and 390: the tests of tickets 18, 19 and 22 carried over, and `shots.sh` screenshots of both pages, which the design role compares for layout (same columns, order, labels and controls at each width; pixel equality is not asked) |
| Cutover | In three steps. The new page is finished while the old one is served. Then `yardd` serves the new page at `/` and the old one at `/old/`, and the owner checks the new page on the phone. After 7 days with no regression filed against the new page, the old page and its tests are deleted. Until then the way back is one config line, not a revert |

Rejected: staying a plain page and drawing cards with A2UI's Lit renderer, which is web components and needs no framework. It avoids the rewrite. It leaves the shell hand-built while a second component model grows inside it, and every chat feature after this one is still written from nothing.

Rejected: forking the web client of an open-source agent chat app. The two read tie their screens to their own protocol or to a client layer of several hundred methods; one is AGPL. Their layouts are worth reading.

Rejected: a native SwiftUI app in place of the page. See "Open choices".

## A quoted post in Direct

`console-api.md`, Screen, says a quoted post is one line above the reply. A role's reply always names a post in `reply_to`, so in a Direct conversation every message carries a quote line of the message just above it.

The quote is shown only when it adds something: not when `reply_to` is the post drawn directly above, and not when it is the thread's root. The owner's own Reply control is unchanged.

## The name

The app is called Yard everywhere a name is shown: the page title, the header, the name a phone gives it on the home screen, the name the passkey prompt shows, and any later native client. It is one word, capitalised, with no "console" after it on screen. "The console" stays the documents' word for the page.

Rejected: a name of its own, such as Signal Box. The service, the CLI, the repo and the address are all `yard`, and a second name is one more thing to learn. It is the name to come back to only if the app ever fronts more than yard.

## Not verified

Each is settled by ticket 1 before anything is built on it.

| Claim | How it is checked |
|---|---|
| The A2UI React renderer draws the example above from one stored `createSurface` message, with the basic catalog only | The spike renders it |
| It can be styled with the page's own type and colour, at 390px, with 44px hit targets | Screenshots in the spike |
| Its inputs have accessible names and visible focus | VoiceOver and keyboard pass in the spike |
| A `Text` holding `<img>`, `<script>` and a Markdown link causes no request and draws no link | A test in the spike |
| It can draw a card read-only with given values | The spike, or a wrapper that disables inputs |
| The page can read the data and the button's id at a press without A2UI's transport | The spike |
| What the renderer adds to the bundle | Measured, gzipped |

If the renderer fails one of these, the format stays and the page draws the subset with its own components: thirteen component types and thirteen functions.

## Open choices

1. A web page first, or a native app first. This page keeps the order `console-api.md` set: the web page first, a native client later over the same API. For the page: it runs on every device with no install, a Linux host can build and test it, and A2UI's React renderer is the most used. For SwiftUI first: scrolling, the keyboard and notifications are better on Apple devices, and A2UI has an official SwiftUI renderer. Against it: only a Mac can build or test it, it needs a paid developer account to stay installed and to send notifications, and it serves no other platform. Because cards are A2UI, they carry to a SwiftUI client unchanged, so this choice can be made again later at the cost of the shell only.
2. A2UI, or a schema of our own. Argued under "The format".
3. One decision per card, or several. This page says one: a card's inputs are the parts of a single decision, and each decision keeps its own question with its context, options and recommendation. For several: a batch of like decisions (ten pull requests to approve or hold) is one screen and one press, where one per card is ten. Against several: decisions bundled in a form lose their separate arguments, and one press signs all of them. A batch could come later as a list component with an answer per row.

## Later

- A card with no button on a role's report: a comparison or a table to read.
- A table component, which the basic catalog lacks and each client would have to implement.
- An approval that names one exact command and runs it once, as approved.
- Notifications, from an installed web page or the native app.

## Owner's steps

- None for cards. No credential, permission or spend is added.
- After the cutover (ticket 6), open the console on the phone and say whether anything is missing or worse than before.
- The host that serves the console gains Node as a build tool.

## Tickets

### 1. Spike: the A2UI React renderer on a phone

A lane like any other; its pull request is a doc edit. The code is throwaway and stays unmerged on its branch, which the pull request links so ticket 3 can read it. Done when:
- [ ] Each row of "Not verified" has a measured answer, with the phone, browser and versions it was measured on, and the pull request replaces that table with the results.
- [ ] If a row fails, the pull request says so and names what the page must draw itself.

### 2. Board: a card on a question, and its answer

Depends on nothing. Done when:
- [ ] `yard post --kind question --to owner --card <file>` stores the wrapped message; each refusal in "What yard takes from A2UI" and "Who may post one" has a test, and the error names the component or key.
- [ ] `yard card check <file>` gives the same verdict and prints the text form.
- [ ] `yard read` prints the text form; the reads above carry `card`, `card_text` and `card_answer`, and the fixtures hold them.
- [ ] `POST /api/questions/{id}/answer` with `source` and `values` writes the answer and `card_answer` by the four steps, `changed` and `signed` included; each 400 has a test, the 48 KB bound included; `action` and `context` come from the stored card when the request sends others.
- [ ] A `keep_list` question with a card takes the same tier as one without.
- [ ] A question with a card that a role answers with `yard answer --owner-said` or `yard decision record --owner-said` is answered as now, with `card_answer` null; closing its thread works as for any question.

### 3. The page in React: the toolchain and one column

Depends on 1. Done when:
- [ ] The build, the lockfile, the Node pin, and CI's `check` building and testing the page on the pinned version.
- [ ] The left column is drawn from the fixtures, at each width.
- [ ] No request leaves the origin (test).

### 4. The page in React: lists and the thread

Depends on 3 and 10. Built against the fixtures. Done when:
- [ ] What tickets 18 and 22 list, in the new page, with their tests carried over, and ticket 10's quote-line rule with its tests.
- [ ] `shots.sh` writes both pages' screenshots at 1440, 900 and 390, and the design role has compared them by the Parity row.

### 5. The page in React: Direct, System, pages, sign-in

Depends on 4. The old page is still what `yardd` serves. Done when:
- [ ] What tickets 19 and 20 list, the ticket page and the role sheet, in the new page, each surface with its tests carried over.
- [ ] Screenshots compared as in ticket 4.
- [ ] `check.sh` holds the fixtures to `console-api.md` as before.

### 6. Cutover

Depends on 5. Done when:
- [ ] `yardd` serves `dist` at `/` and the old page at `/old/`; one `[console]` key puts the old page back at `/`; the install steps build the page by the Build row, and a failed build leaves the previous one served (test).
- [ ] The pull request names the owner's step, and the merge is logged as a known change in any measured stretch it lands in.

### 7. The old page is deleted

Depends on 6, and on 7 days since it merged with no open regression against the new page. Done when:
- [ ] The old page, its tests, `/old/` and the `[console]` key are gone.

### 8. Cards in the page

Depends on 2 and 6. Done when:
- [ ] A question with a card draws it; a press sends `source` and `values`; a 400 shows its reason.
- [ ] An answered card is read-only with the submitted values and the button in `source` marked; one answered without `card_answer` shows its starting values and no mark.
- [ ] A card of another version shows its text form and the reply box.
- [ ] A `keep_list` card takes the challenge on the press.
- [ ] Each input has an accessible name; the card works by keyboard and at 390px.

### 9. Roles are told

Depends on 8. Done when:
- [ ] The preamble section and the three worked cards; a test runs `yard card check` over each.

### 10. Quote line

Depends on nothing; built in today's page, and lands before ticket 4 starts. Done when:
- [ ] A reply whose `reply_to` is the post directly above, or the thread's root, shows no quote line; any other shows it (tests, thread and Direct).

### 11. The name

Depends on nothing; built in today's page, and carried into the React page by tickets 3 to 5. Done when:
- [ ] The page title, the header, the home-screen name (`apple-mobile-web-app-title` and the manifest, where one exists) and the passkey prompt's relying-party name all read "Yard" (tests on the served page and on the registration options).
- [ ] No screen text says "Yard console" or "console" as the app's name.
