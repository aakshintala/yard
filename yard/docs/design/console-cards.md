# Console: cards a role builds, and Markdown in the page

Status: proposal, 2026-12-05.
Nothing here is built.

`console-api.md` is the console's contract and stands.
This page adds one thing to the board, cards, and two things to the page: it draws cards, and it draws posts as Markdown.
It also says what is fixed and what is not while the interface is still being found.

## What it is for

A question with a fixed list of options fits badly when the role needs several values at once, a pick from a list with a note, a date or a number.
A card lets the role build the form that fits what it needs, and gives it back the owner's answers as data, not as a sentence to parse.

## Words

| On screen | In the store |
|---|---|
| Card | `posts.card` on a question: the card as the role wrote it, with its version |
| The owner's answer to a card | An `answer` post with `posts.card_answer` |

## The format

A card is data, never code: a list of fields, a list of buttons and the fields' starting values.
The client draws each field type with its own control, so a card can do only what the client's controls do.

The file a role writes has three keys.
`yardd` stores it with `"v": 1`.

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

Every field but `note` has a `key`, unique in the card, and a `label`.
A key is lowercase letters, digits and `_`.
A value-taking field may have `required` (a boolean) and `show_when` (`{"field": "key", "equals": value}`); a text field may also have `min_len` and `max_len` (nonnegative character counts, inclusive).
A field is shown only when the named field is visible and its value equals `equals`; numbers compare by numeric value and multi-picks as sets, regardless of order.
A hidden field is omitted from the answer and is not required.
A required field cannot be empty: empty text or selection, null and false are empty.
Length counts Unicode scalar values, and applies to empty text too.
Starting values need not satisfy these answer-only rules, so an owner can fill a required field.
Unknown condition fields, cyclic conditions, malformed properties and a minimum greater than the maximum are refused when the card is posted.
The app shows validation errors while typing, and yardd checks the answer again.

| Rule | Detail |
|---|---|
| Unknown keys | Refused, at every level. `yardd` checks a card with typed structures of its own |
| Starting values | Each must be valid for its field's type. A `text` may start empty and a `pick` with nothing chosen; the optional answer rules above may require more before a press |
| Size | The file is at most 16 KB |
| Nothing loaded | No field type takes a URL, an image or markup. A `note` and a `label` are drawn as plain text |
| No secrets | There is no hidden or password field. No secret goes through the board |
| Version | `v` is 1. A client that meets another shows the text form |
| The same checks everywhere | `yard card check`, the post and the answer run the same checks: the field types' rules above. Each refusal names the field's key and the rule it breaks |
| Options with a card | A question with a card may have `options`, but they are arguments in its text, not answers. The card's buttons are the only way to answer it by button: an answer with `option` to a card's question is 400 and names the card, and `source` or `values` to a question with no card is 400 as an unknown key. A reply in words stays allowed on both. A typed yes or no answers a keep-list question without a card (identities.md section 4), never one with a card |

Rejected for now: A2UI (`a2ui-project/a2ui`); without a stock renderer for a planned client it costs more without benefit.

Every field type here has one A2UI component it maps to, so adopting A2UI later is a translation `yardd` applies when a stored card is read; no post is rewritten, and button ids and keys carry over, so recorded answers still line up.
The other direction would lose A2UI's layout and functions.

| Here | A2UI 1.0 basic catalog |
|---|---|
| `note` | `Text` |
| `text` | `TextField`, `shortText` or `longText` |
| `number` | `Slider` with both bounds, else `TextField`, `number`. A slider with a step sends the selected grid point calculated from the card's original bounds and step, not the drawing toolkit's single-precision approximation |
| `date` | `DateTimeInput` |
| `check` | `CheckBox` |
| `pick` | `ChoicePicker`, `mutuallyExclusive` or `multipleSelection` |
| A button | `Button` with an `event` action whose `userMessage` is `says` |
| `values` | The data model, one path per key |

Rejected: sandboxed HTML from the role (MCP Apps and the like).
The page loads nothing a post names, and a frame of role-written HTML is a second application to secure.

### Who may post one

- A configured role, on a `question` addressed to `owner`, as a thread's root: `yard post --kind question --to owner ... --card <file>`.
  With a card the question's `options` may be empty.
  The title, context and recommendation stay as they are, and the title is still the headline.
- A lane's post with `--card` is refused.
  A lane reads text from repositories; its questions reach the owner through a park, which a role turns into a question.
- `yardd`, for the owner's yes to a merge and to a change of a repo's rules (repo-policy.md sections 3 and 4; **not built**).
  The merge card has one button.
  `--owner-said` answers neither.
- A card on any other kind, or to any other addressee, is refused.
  A role reads text; a card to a role would be drawn by nobody.
- `yard card check <file>` runs the same checks without posting and prints the card's text form.

### The text form

Not every reader draws cards: `yard read`, a role's session, the summary job, a notification, and a client that meets a version it does not draw.
For them `yardd` derives a text form when the post is written: a `note` is its text, a field is its label with its options and starting value, a button is its label in brackets.
`yard read` prints it under the question.
A client that cannot draw a card shows the text form and the reply box, and says the card needs a newer client.

### Pressing a button

`POST /api/questions/{id}/answer` takes, for a question with a card, `{"source": "<the button's id>", "values": {...}}`, where `values` is the card's values as the owner left them.

`yardd`:
1. Refuses as it does today: the question is closed, answered or withdrawn (409), not the owner's to answer (403), or carries `keep_list` without what its tier needs (401).
2. Finds the button in the stored card.
   An unknown `source` is 400.
3. Checks `values`: exactly the visible card keys, each valid for its field and answer rules above.
   The request body as sent is at most 24 KB.
   A `keep_list` answer sends that body again as a JSON string inside the challenge request (console-api.md, Sign-in), where escaping can at most double it, so the challenge request stays under the 64 KiB limit.
   The page counts the body before a press and says when the answers are too long.
   Anything else is 400 and writes nothing.
4. Writes one `answer` from `owner` to the asker.
   Its text is the button's `says`, then one line per field that differs from its starting value: the field's label and the value.
   `posts.card_answer` holds `{"source": "<the button's id>", "values": {...}, "changed": ["<key>", ...], "signed": <bool>}`.
   `changed` lists the keys whose value differs from the starting value, so a role can tell a default the owner left from one the owner chose.
   `signed` is true when the answer met the signed tier (identities.md section 4).
   A role cites the answer by its post id.

Everything after that is the board as it stands.
The answer answers the question, and an activation starts for the asker.
`yard read --topic <id> --json` gives the role `card_answer`.
A second answer is refused.
A `keep_list` question's challenge already covers the request body, so the passkey signs which button and which values.

The owner may still reply in words: a post in the thread, as now.
A typed yes or no never answers a card, a recorded answer's confirm card included: a card can carry starting values the owner has not looked at, so only its buttons answer it, and the role is told so with the reply (D-1418-1).
The question stays open until it is answered, dismissed by the owner, closed by the owner with a note, withdrawn by its role, or withdrawn when its ticket closes without a merge (console-api.md, Kinds, `question`).
A card so ended draws its resolution line (the thread read's `resolution`: "Withdrawn: t-<n> closed: <reason>", "Withdrawn by <role>: <why>", "Dismissed by the owner", "Closed by the owner with a note") in the muted ink, with no buttons or form, and nothing recorded as an answer.
The self-improvement run reads "answered a card's question in words" per role as a sign the card did not fit.

The one way the owner's words alone end a question is to close it with a note (console-api.md, `POST /api/questions/{id}/close`): no button is pressed, no value is taken and nothing is approved.

After an answer the card is drawn read-only with the submitted values and the button named by `source` marked.
A card adds no command for answering.
The one other way a question with a card is answered stays as it is: a role records what the owner said in a session, with `yard answer --owner-said` on a ticket's question or `yard decision record --owner-said` with the question as subject (identities.md section 4a).
Such an answer carries no `card_answer`; the card is then drawn read-only with its starting values and no button marked.

A card is one decision.
Its fields are the parts of that decision (which day, which machines), and every button answers the whole of it.
A second decision is a second question, with its own context, options and recommendation.
Rejected: several decisions on one card, such as ten pull requests to approve or hold.
The decisions lose their separate arguments and one press signs all of them.

Rejected: a card that takes many presses, or that the role updates in place.
Both need state outside posts, and "no post is edited" is what lets a signed answer mean one thing.
A role that wants a second round posts a second card.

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

The owner unticks the Mac, writes a note and presses "Schedule it".
The answer's text:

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

`briefs/` holds one file of three worked cards (a pick with a note, several values, a date with a number), `briefs/cards.md`.
The cards are in no brief: `yard guide question` prints them with the rules below, and the activation preamble names that guide.
The improve preamble names the file by its path, which `yardd` fills in where it says `{{cards}}`.
A test runs `yard card check` on each worked card.
Rejected: the three cards inside the preamble, read by every activation, most of which ask nothing of the owner.

- Use a card when the answer is more than one of a few options: several values, a pick plus a reason, a date or a number.
- Use the question's options when a few labelled choices with their arguments are the whole answer.
  Use plain text when the owner should think aloud.
- One decision per card.
  Its fields are the parts of that one decision (which day, which machines); a second decision is a second question.
  The context, the options argued and the recommendation stay in the question's text, above the card.
- A card asks for what the role will act on, and nothing else.
  Every button says what pressing it does.
- An answer names the button pressed.
  What the owner turned down is the other buttons in the stored card; read them before acting.
- Run `yard card check` before posting.

## What is fixed, and what is not

This page fixes the parts every client shares and leaves every screen free to change.

| Part | Standing |
|---|---|
| The API of `console-api.md` | Fixed. Every client reads it |
| The card format and the answer, above | Fixed for version 1. A card stored today is drawn by any later client, as it is or through a translation at read time |

[app.md](app.md) owns the app's design, including sign-in and the stack.
Notifications need only outbound requests from `yardd`.

Rejected: forking an agent chat client; the clients read tie their screens to their own protocol or a large client layer.

## Cards in the page

[app/cards-and-files.md](app/cards-and-files.md) owns how the app draws a card; these rules hold for any client.

| Part | Rule |
|---|---|
| Text | A `note` and every label are drawn as text. Nothing in them becomes a link, an image or markup |
| Layout | A card fits 390px with 44px hit targets, and uses the page's type and colour |
| Read-only | An answered card is drawn with its controls disabled |

## Markdown in the page

Roles write Markdown, and the page draws it.

| Part | Rule |
|---|---|
| Where | A post's text, a question's context and each option's For and Against (Fields, below), a card's text form, a ticket's body and a decision's text. Not a headline, a title, an event line, or any text inside a card |
| What | CommonMark with tables and strikethrough: headings, emphasis, lists, block quotes, inline code, fenced code blocks, tables, links, rules |
| Never | Raw HTML in the text is shown as text. An image is shown as its link. Nothing a post names is loaded |
| Links | `http` and `https`, drawn as links that open in a new tab with `rel="noopener noreferrer"`; and a link whose address starts with `#` and holds only letters, digits, `-`, `_` and `/` after it, which is a route of the page and is drawn as a same-page link with no new tab. Anything else is shown as text, `javascript:` and `data:` included. A bare `http` or `https` URL is a link too. `#<post id>` outside code jumps to that post in the thread: it is a move inside the page, not a URL |
| Line breaks | A single newline is a line break, not folded into a space: posts are written that way |
| Fields | A question's context items, an option's For and Against, and the recommendation are Markdown; an option's label is plain. A decision's text is Markdown where it is drawn in full and plain where one line stands for it |
| Code | A fenced block keeps its spacing, scrolls sideways and is not coloured |
| Long posts | The headline and "Show the detail" rule is unchanged; the Markdown is drawn inside the detail. A card from `yardd` with a `detail` (console-api.md (One rule for every card to the owner)) draws its text open, in Markdown, below the headline its first line repeats, and its `detail` closed under "Show the detail" in the fixed-width face, as written and never as Markdown |
| The owner's posts | Drawn the same way. The reply box stays a plain `<textarea>` |

Rejected: a parser of our own; tables, nested lists and code fences are where a hand-written one goes wrong.

Rejected: colouring code.
It needs a second, larger library; it comes with the diff view in the app.

## Changes on a ticket's page

Beside `pr_url`, the ticket's page has a second link, "Changes", to the pull request's files view.
A diff drawn in the client waits for the app.

## A quoted post

A quote is shown only when the writer chose to quote.
`reply_to` says which thread a reply belongs to and which post it answers, and by itself draws nothing: replies sit in a thread, and the thread already says what they are about.

| Who | How a quote is chosen |
|---|---|
| The owner | The Reply control on a post, as today: the composer shows the post quoted and the reply is drawn with its quote line |
| A role | `yard post --quote <post>`, a post of the same thread; refused without `--reply-to`, as a new thread has none. Without it a role's reply has no quote line |

The quote line is the quoted post's sender and its headline or first line, and a press jumps to that post.
A post stores the id of what it quotes.
`GET /api/topics/{id}` returns it per post as `quote` (a Direct conversation's posts are read there too: `GET /api/direct/{role}` gives thread rows and no posts, console-api.md (Read endpoints)): null, or `{"id", "sender", "line"}`, the quoted post's sender and its headline or first line cut at 140 bytes, filled in by `yardd`.
A question draws a quote its writer chose, as any reply does.
The page therefore draws a quote whose post it has not loaded.
A press opens the thread at that post, loading earlier posts until it is on screen.
The owner's reply stores a quote only when `POST /api/topics/{id}/reply` names a post in `reply_to`, which the page sends after the Reply control and after the passage Quote control; a reply written without either stores none.
Roles are told to quote only when a reply answers a post that is not the latest in a long thread.

Do not draw a quote from `reply_to` alone: a role's reply always names a post, so in a busy thread most replies would carry a quote nobody chose.

A quote row is not drawn when the quoted post is the thread's root or the post drawn directly above, skipping events: the reader can already see it, whoever chose the quote.
In a Direct conversation only the second test applies, as it has no root everything answers.
The post keeps its `reply_to` and `quote`; only the drawing changes.
Quoting a selected passage puts `> ` text in the body and sends `reply_to`, so the passage is stored as a quote but drawn only as its `> ` text: no quote row is drawn above a reply whose body begins with a `> ` block (t-363).

## The name

The app is called Yard everywhere a name is shown: the page title, the header, the name a phone gives it on the home screen, the name the passkey prompt shows, and any later app.
It is one word, capitalised, with no "console" after it on screen.
"The console" stays the documents' word for the page.

A separate name, such as Signal Box, can be reconsidered if the app ever fronts more than yard.

## Not verified

| Claim | How it is checked |
|---|---|
| Each field type maps to the A2UI component the table names with nothing lost | Read against A2UI 1.0's basic catalog on 2026-12-05; no translator is written. The app's design writes one if it adopts A2UI |

## Later

- An A2UI renderer for the app's toolkit, as a contribution to it, if A2UI is adopted and the toolkit has none.
- A diff drawn in the client, with coloured code.
- A card with no button on a role's report: a comparison or a table to read.
- An approval that names one exact command and runs it once, as approved.

## Owner's steps

- None.
  No credential, permission, spend or build tool is added.
