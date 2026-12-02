# Console API

Status: proposal, 2026-12-02. Nothing here is served yet. The front end in `yard/console/` reads this API, and runs today against `yard/console/fixtures/` (open `index.html?fixtures=1` from any static file server). Spec 4.7 and 4.8 say what the console is; this page says what it reads and writes, and where yardd finds each field.

## Rules

- `yardd` serves the console's static files and this API on the tailnet, under one origin: `/` for the files, `/api/` for the endpoints.
- Every response is one JSON object. Every field in the tables below is always present; an empty value is `null` or `[]`, never a missing key. `yard/console/check.sh` holds the fixtures to this.
- Times are Unix milliseconds, as in the store (`Timestamp`). The app shows them as `HH:MM` in the phone's time zone.
- A ticket id is the string `t-<tickets.id>`. A question id is the post id of the question (an integer); the app shows it as `Q-<id>`. A decision id is `D-<ticket number>-<n>` from the `decisions` table.
- `repo` in a response is the name part of `tickets.repo` (`owner/name` → `name`).
- "Today" means since 00:00 on `yardd`'s clock.
- Lists come newest first, except where a table says otherwise.
- Refresh: the app polls every 10 seconds. It fetches the endpoint behind what is on screen (the current tab, or the open ticket or role) and `needs-you` for the tab badge. It stops while the page is hidden or a confirm sheet is open, and fetches at once when the page shows again or the owner changes tab. It redraws only when a response changed, and never over text the owner is typing. Rejected: server-sent events or a websocket. They need a second code path in `yardd` for a page one person reads; polling a handful of small reads is cheap.
- Source words used below: "tickets", "events", "claims", "jobs", "runs", "slots", "reviews", "decisions" are the store tables of those names. "posts" is the board's table from issue #50 (`id`, `at`, `sender`, `addressee`, `kind`, `ticket`, `reply_to`, `body`). "memory" is state `yardd` holds only in memory (see contracts.md, Service). "not stored yet" means nothing holds it today; the ticket that adds it is in Tickets below.

## Read endpoints

### GET /api/needs-you

Open questions to the owner and alerts. Fixture: `fixtures/needs-you.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `questions[].id` | integer | Question id | posts.id, kind `question`, addressee `owner`, with no `answer` post replying to it |
| `questions[].at` | ms | When it was asked | posts.at |
| `questions[].from` | string | The asking role | posts.sender |
| `questions[].ticket` | string or null | The ticket it is about | posts.ticket |
| `questions[].topic` | string | Short label: the repo when there is a ticket, else a few words | question body (format not stored yet, see below) |
| `questions[].keep_list` | bool | It asks approval for a keep-list matter | question body |
| `questions[].title` | string | The question in one sentence | question body |
| `questions[].context` | string[] | Facts the owner needs | question body |
| `questions[].options[].key` | string | `A`, `B`, … | question body |
| `questions[].options[].label` | string | The option in a few words | question body |
| `questions[].options[].recommended` | bool | The asking role recommends it | question body |
| `questions[].options[].for` | string[] | Arguments for | question body |
| `questions[].options[].against` | string[] | Arguments against | question body |
| `questions[].recommendation` | string | The recommendation and why | question body |
| `alerts[].at` | ms | When it was raised | posts.at, or the note's posts.at |
| `alerts[].kind` | `alert` or `note` | An alert post, or the owner's note a role has not read for over an hour | posts.kind; `note`: posts plus read state (not stored yet) |
| `alerts[].state` | `open`, `info`, `clear` | Whether it still needs attention | not stored yet: an alert post has no state. Until it is, every alert post of today is `open` |
| `alerts[].text` | string | One line | posts.body; for `note`, written by yardd |
| `alerts[].ticket` | string or null | Ticket the alert names; the row opens it | posts.ticket |
| `alerts[].role` | string or null | For `note`: the role it was sent to; the row opens it | posts.addressee |

Questions come oldest first. Alerts are alert posts addressed to `owner` or `all` from today, plus yardd's own: round 4 or later on a ticket (from the events, as `position` counts rounds) and notes unread after an hour.

The question body. Issue #50 stores a post body as text. The console needs the parts above, so a question's body is a JSON object with the fields `topic`, `keep_list`, `title`, `context`, `options` and `recommendation`, checked by `yard post --kind question` (ticket "Question bodies" below). Rejected: parsing headings out of free text, which breaks on the first role that writes them differently.

### GET /api/tickets

Every open ticket plus the tickets closed today. Fixture: `fixtures/tickets.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `tickets[].id` | string | `t-<n>` | tickets.id |
| `tickets[].repo` | string | Repo name | tickets.repo |
| `tickets[].title` | string | Title | tickets.title |
| `tickets[].group` | `flight`, `parked`, `ready`, `done` | The tab's segment | `done`: tickets.state `closed` with `after_merge.done` or `close.requested` today. `parked`: live claim and last record `parked` or `spend.stopped`. `flight`: live claim otherwise. `ready`: `ready_list` |
| `tickets[].position` | string | Where it is, in a few words | `position()` over events, plus the last event's payload; for `done`, `merge.done`.pr |
| `tickets[].tone` | `normal`, `warn`, `bad`, `good` | Colour of the position | `bad`: parked for a reason other than an edge wait; `warn`: parked on an edge (questions, surveyor); `good`: done |

An open ticket that is blocked and unclaimed is in none of the groups and is left out.

### GET /api/tickets/{id}

One ticket. Fixture: `fixtures/tickets/*.json`. Unknown id: 404. Every ticket the store has gets a detail, listed or not: one closed before today has `group` `done`, and an open ticket that is blocked and unclaimed has `group` `null` and `position` `blocked by t-<n>`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `repo`, `title`, `group`, `position`, `tone` | | As in the list | As in the list |
| `host` | string or null | Host running it | runs.host of the newest run |
| `pr` | integer or null | PR number | `open_pr.done`.pr |
| `pr_url` | string or null | PR link | built from tickets.repo and `pr` |
| `issue` | integer or null | GitHub issue number | tickets.github_issue |
| `issue_url` | string or null | Issue link | built from tickets.repo and `issue` |
| `review` | string or null | Review tier and reviewer family, once reviewed | tickets.tier, `tier.raised`, jobs.family of the review jobs |
| `note` | string or null | Why a ready ticket waits, such as a hold | not stored yet (a hold is a flywheel post today); `null` until it is |
| `done_when` | string[] | The ticket's done-when list | the `## Done when` list in tickets.body |
| `steps[].at` | ms or null | When the step happened; `null` for a step still to come | events.at |
| `steps[].text` | string | The step in a few words | events.name and payload, written by yardd |
| `steps[].state` | `done`, `now`, `bad`, `todo` | `bad` for a park; `now` for where the ticket is; `todo` for the steps after it | events and `position()` |
| `park` | object or null | The last park, while parked | the last `parked` event |
| `park.step` | string | Step it parked on | `parked`.step |
| `park.reason` | string | Why | `parked`.reason, in words |
| `park.seen` | string | What the conductor saw | `parked`.seen |
| `park.who` | string or null | Who has it: the owner, a role, or a lane agent | not stored yet: no record names the lane agent |
| `question` | integer or null | Open question about this ticket, if any | posts (as in needs-you) |
| `decisions[].id` | string | `D-<n>-<k>` | decisions.ticket_id, decisions.n |
| `decisions[].text` | string | The decision in one sentence | decisions.text |
| `decisions[].kind` | `owner`, `team`, `role` | Kind | decisions.kind |
| `decisions[].decided_by` | string or null | Role that decided | not stored yet: decisions has no decider column |
| `decisions[].ratified_by` | string or null | Role that ratified | decisions.ratified_by |

### GET /api/roles

Fixture: `fixtures/roles.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `roles[].name` | string | Role name | configuration (the three roles) |
| `roles[].doing` | string or null | The one line the role sets | not stored yet |
| `roles[].since` | ms or null | When it set that line | not stored yet |

### GET /api/roles/{name}

A role's status sheet. Fixture: `fixtures/roles/*.json`. Unknown role: 404.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `name`, `doing`, `since` | | As in the list | As in the list |
| `waiting` | string[] | What it waits on, as the role wrote it | not stored yet |
| `questions[].id` | integer | Its open questions to the owner | posts, as in needs-you |
| `questions[].at` | ms | When asked | posts.at |
| `questions[].title` | string | The question | question body |
| `posts[].id` | integer | Post id | posts.id |
| `posts[].at` | ms | When posted | posts.at |
| `posts[].sender` | string | The role | posts.sender |
| `posts[].kind` | `decision`, `alert`, `report` | Kind | posts.kind |
| `posts[].ticket` | string or null | Ticket it is about | posts.ticket |
| `posts[].lines` | string[] | The body, one entry per line | posts.body split on newlines |
| `posts[].decision` | object or null | For a decision post | |
| `posts[].decision.id` | string or null | Decision id | decisions, when the post names a ticket decision; a decision with no ticket has no id in the store (not stored yet) |
| `posts[].decision.ratified_by` | string or null | Ratifying role | decisions.ratified_by |
| `posts[].decision.ratified_at` | ms or null | When ratified | not stored yet: decisions has no ratification time |
| `notes[].id` | integer | The owner's note to this role | posts.id, sender `owner`, kind `note` |
| `notes[].at` | ms | When sent | posts.at |
| `notes[].text` | string | The note | posts.body |
| `notes[].state` | `delivered`, `read`, `done` | Spec 4.8 | `done`: a post by the role with reply_to this note. `read`: not stored yet (needs a read mark when the role's `yard read` or `yard wait` returns the note). Otherwise `delivered` |
| `notes[].read_at` | ms or null | When read | not stored yet |
| `notes[].led_to` | object or null | The post the note led to | the replying post |
| `notes[].led_to.id` | integer | Its id | posts.id |
| `notes[].led_to.at` | ms | When | posts.at |
| `notes[].led_to.kind` | string | Its kind | posts.kind |
| `notes[].led_to.text` | string | Its first line | posts.body |

Posts are today's posts sent by the role, of kinds `decision`, `alert` and `report`. Notes are every note to the role from today, plus older ones not yet done.

### GET /api/activity

Today's record: yardd's events and every role's posts, newest first. Fixture: `fixtures/activity.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `items[].at` | ms | When | events.at or posts.at |
| `items[].source` | string | `yardd` for its own record, else the posting role | posts.sender |
| `items[].kind` | `merge`, `park`, `ci`, `button`, `decision`, `alert`, `report` | Row label and filter | see below |
| `items[].ticket` | string or null | The row opens this ticket | events.ticket_id or posts.ticket |
| `items[].text` | string or null | One line, for a yardd row | written by yardd from the event |
| `items[].post` | object or null | For a role's post: the post, as in `roles/{name}`.posts | posts |

yardd rows come from: `merge.done` (merge); `parked`, `unparked`, `spend.stopped` (park); `push.done`, `wait_ci.done`, `wait_ci.rerun`, a red main (ci; red main is memory only, so it is not stored yet and shows only while yardd runs); and the owner's own writes: answers, notes and button presses (button; presses are not stored yet, see the Actions ticket).

### GET /api/system

Fixture: `fixtures/system.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `hosts[].name` | string | Lane host | slots.host |
| `hosts[].lanes` | integer | Lane cap | slots.lane_cap |
| `hosts[].lanes_busy` | integer | Lanes in use | live claims on that host (the lane cap's count, contracts.md Service) |
| `hosts[].builds` | integer | Build slot cap | slots.build_cap |
| `hosts[].builds_busy` | integer | Build slots in use | memory: the build cap's count |
| `launching.on` | bool | Launching is on | memory (pause state) |
| `launching.paused_by` | string or null | Who paused it: `owner` for the button, `red-main` for a hold | memory |
| `mains[].repo` | string | Configured repo | configuration |
| `mains[].state` | `green`, `red`, `running` | Main's CI | memory (red-main state) |
| `mains[].note` | string or null | The last red spell today | not stored yet |
| `quota[].name` | string | Subscription | not stored yet |
| `quota[].left` | integer | Percent left | not stored yet |
| `quota[].reset` | string | When it resets, in words | not stored yet |
| `backup.last_at` | ms or null | Newest `VACUUM INTO` copy | the backup directory's newest file |
| `backup.target` | string | Where copies go, in words (no path) | configuration |
| `backup.nightly_at` | ms or null | Last nightly push | not stored yet |
| `backup.nightly_ok` | bool or null | Whether it worked | not stored yet |

Until quota is stored, `quota` is `[]` and the app shows "Not known".

## Write endpoints

Every write is `POST` with `Content-Type: application/json`. `yardd` refuses any other content type with 415, so a page on another origin cannot send one without a CORS preflight, which `yardd` never grants. The reply is `{"ok": true, "text": "<what happened>"}` or `{"ok": false, "error": "<why>"}` with a 4xx status. The app shows `text` or `error` in a toast and refetches. In fixtures mode the app sends nothing and shows "fixtures: nothing was sent".

| Endpoint | Body | Effect |
|---|---|---|
| `POST /api/questions/{id}/answer` | `{"option": "A"}` or `{"text": "..."}` | Writes an `answer` post from `owner` to the asker with `reply_to` = `{id}`. The text is the option's key and label, or the words. Fails when the question is already answered. The role records the decision (`yard answer`), which unparks the ticket |
| `POST /api/roles/{name}/notes` | `{"text": "..."}` | Writes a `note` post from `owner` to `{name}`. Fails on an empty text or unknown role |
| `POST /api/actions/pause` | `{}` | Pauses launching (memory) |
| `POST /api/actions/resume` | `{}` | Resumes launching |
| `POST /api/actions/restart-role` | `{"role": "..."}` | Restarts the role's process |
| `POST /api/actions/restart-workers` | `{}` | Restarts the worker on each lane host |
| `POST /api/actions/stop-lane` | `{"ticket": "t-<n>"}` | Cancels the ticket's running job and parks it with reason `stopped` |

Each button press is recorded on the board as a post from `owner`. Later: each press, and each answer, needs a passkey assertion (WebAuthn) in the request; `yardd` checks it before acting. This slice sends none, and the confirm sheet says so.

## Tickets

Rust slices that serve this API from `yardd`. Each depends on issue #50 (posts) unless it says otherwise.

### 1. HTTP server and static files

Done when:
- [ ] `yardd` listens on a configured tailnet address and serves `yard/console/` at `/`, with no new runtime dependency unless the PR body gives a reason (std `TcpListener` and a small HTTP/1.1 reader are enough for one reader).
- [ ] `GET /api/system` returns the table above from slots and memory, with `quota: []`, and a test reads it through a socket.
- [ ] Unknown paths get 404; a request body over a set size gets 413; `..` in a path gets 400.
- [ ] Every response sets `Content-Security-Policy: default-src 'self'` and `Cache-Control: no-store` for `/api/`.

### 2. Ticket reads

Done when:
- [ ] `GET /api/tickets` and `GET /api/tickets/{id}` return the tables above, with every field present.
- [ ] `group`, `position`, `tone` and `steps` come from `position()` and the events, with a test per group.
- [ ] `done_when` is parsed from the body's `## Done when` list; a body without one gives `[]`.
- [ ] The fixture files for t-41, t-49 and t-39 are rebuilt from a store seeded in a test, and the test compares field names with the fixtures.

### 3. Question bodies

Done when:
- [ ] `yard post --kind question` fails, writing nothing, unless the body is a JSON object with the fields in the needs-you table.
- [ ] `GET /api/needs-you` returns open questions and alerts; a question with an `answer` post is gone from it.
- [ ] `POST /api/questions/{id}/answer` writes the answer post, and refuses a second answer with 409.

### 4. Role sheets and notes

Done when:
- [ ] A migration adds role status: `doing`, `since`, `waiting`, set by a new `yard status --role <name> --doing <s> [--waiting <s>]...`.
- [ ] A note gets a read time when `yard read` or `yard wait` first returns it to its addressee.
- [ ] `GET /api/roles`, `GET /api/roles/{name}` and `POST /api/roles/{name}/notes` match the tables, and a test walks a note through delivered, read and done.
- [ ] needs-you lists a note unread after an hour as an alert.

### 5. Activity

Done when:
- [ ] `GET /api/activity` merges today's events and posts, newest first, with the kind mapping above.
- [ ] A red main on a repo is appended as an event-like record that survives a restart (it is memory only today).
- [ ] Decisions get `decided_by` and `ratified_at` columns in a new migration, and the activity and ticket reads use them.

### 6. Action buttons

Done when:
- [ ] The five action endpoints work and each press writes an owner post of a new kind `action` (contracts.md updated in the same PR).
- [ ] `stop-lane` adds the park reason `stopped` (contracts.md updated) and cancels the job through the job runner.
- [ ] `restart-role` and `restart-workers` restart through the service manager on the box and the worker's connection on a lane host; a test with fakes shows the order of calls.
- [ ] `launching.paused_by` reports `owner` after a pause.

### 7. Passkey

Depends on 1, 3, 4 and 6.

Done when:
- [ ] The owner registers one passkey from a phone; its public key is in the store.
- [ ] Every write endpoint refuses a request without a valid assertion with 401.
- [ ] The confirm sheet asks for the passkey and the "comes in a later slice" line is gone.

### 8. Quota and nightly push

Done when:
- [ ] `yardd` stores the last quota reading per subscription and the last nightly push time and result.
- [ ] `GET /api/system` returns them; the System tab shows them.
