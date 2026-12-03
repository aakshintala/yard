# Console API

Status: slices 1 to 5 below are served; the rest is a proposal, 2026-12-02. The front end in `yard/console/` reads this API, and runs today against `yard/console/fixtures/` (open `index.html?fixtures=1` from any static file server). Spec 4.7 and 4.8 say what the console is; this page says what it reads and writes, and where yardd finds each field.

## Rules

- `yardd` serves the console's static files and this API on the tailnet, under one origin: `/` for the files, `/api/` for the endpoints.
- `yardd` answers only a request whose `Host` names the console: the listen address, `localhost` on its port, or the host of `[console] origin`. Anything else gets 421, so a page on another name that rebinds its DNS to the console's address reads nothing; to the browser such a request is same-origin, so CORS and the content-type rule below do not stop it. A write also needs `Origin` to be one of those origins, or it gets 403. A client has 5 seconds to send its whole request and 5 more to read the answer, so slow clients cannot hold the 16 connections (#115).
- Every response is one JSON object. Every field in the tables below is always present; an empty value is `null` or `[]`, never a missing key. `yard/console/check.sh` holds the fixtures to this.
- Times are Unix milliseconds, as in the store (`Timestamp`). The app shows them as `HH:MM` in the phone's time zone.
- A ticket id is the string `t-<tickets.id>`. A topic id is the post id of its root, a question or a note (an integer); the app shows a question's as `Q-<id>` and a note's as `N-<id>`. A decision id is `D-<ticket number>-<n>` from the `decisions` table.
- `repo` in a response is the name part of `tickets.repo` (`owner/name` → `name`).
- "Today" means since 00:00 on `yardd`'s clock.
- Lists come newest first, except where a table says otherwise.
- Refresh: the app polls every 10 seconds, and every 5 seconds while a topic is open on screen, so a role's reply shows without a reload. It fetches the endpoints behind what is on screen (the current tab, or the open ticket, role, topic or archive) and `needs-you` for the tab badge. It stops while the page is hidden or a confirm sheet is open, and fetches at once when the page shows again or the owner changes tab. It redraws only when a response changed, and never over text the owner is typing: in a topic it redraws the posts and leaves the reply box alone. Rejected: server-sent events or a websocket. They need a second code path in `yardd` for a page one person reads; polling a handful of small reads is cheap.
- Text entry: every place the owner writes is a plain `<textarea>`, with no key handlers of its own, autocorrect overrides or custom input of any kind, so the system's dictation and dictation tools that paste text work in it. A half-written reply is kept in `localStorage` under `yard.draft.<topic id>` (a new note under `yard.draft.note.<role>`) on every `input` event, restored when the topic opens again, and cleared when yardd accepts the write. Rejected: a chat stream. A topic view is a list of posts and one reply box.
- Source words used below: "tickets", "events", "claims", "jobs", "runs", "slots", "reviews", "decisions" are the store tables of those names. "posts" is the board's table from issue #50 (`id`, `at`, `sender`, `addressee`, `kind`, `ticket`, `reply_to`, `body`). "memory" is state `yardd` holds only in memory (see contracts.md, Service). "not stored yet" means nothing holds it today; the ticket that adds it is in Tickets below.

## Layout and keys

One page, one code path for data and rendering; the width picks the layout in CSS, plus the little JS the two-pane selection needs. No framework and no build step.

- Under 900px, the phone layout: one column at most 480px wide, the tabs in a bottom bar, and a detail view that covers the screen with a Back button. Hit targets stay at least 44px.
- From 900px, the laptop layout: the tabs in a left sidebar with labels and the needs-you count; the list in a middle pane; the open item's detail in a right pane. Both panes show at once and scroll on their own. Opening a row leaves the list in place and marks that row (`aria-current="true"`). With nothing open the right pane says so in one line.
- Measure: in the right pane the detail is capped at 72 characters plus padding, so prose stays readable on a wide screen.
- Routing: the URL hash names the tab and the open item, `#<tab>` or `#<tab>/<kind>/<id>`, where kind is `t` (ticket), `r` (role), `topic` or `archive`: `#tickets/t/t-49`, `#needs/topic/1`. Every change of tab or open item goes through the hash, at both widths, so a reload or a pasted link restores the view and Back steps through what was opened. A hash naming no known tab shows Needs you.
- Keys, read by one `keydown` handler on the document: `j` or Down and `k` or Up move focus through the list's rows (on the phone, only while no detail covers the list); `Enter` opens the focused row; `Esc` closes a sheet, or clears the open item; `g` then `n`, `t`, `r`, `a` or `s` switches to Needs you, Tickets, Roles, Activity or System; `r` focuses the open topic's reply box; Cmd-Enter or Ctrl-Enter in the reply box sends it, and in a note sheet sends the note; `?` lists the keys. While a text field has focus only `Esc` and the send chord do anything, so typing and dictation reach the field unchanged.
- Drafts: a reply's draft is keyed by its topic, so switching to another topic and back keeps it (see Text entry above).

## Read endpoints

### GET /api/needs-you

Open topics in which the owner owes the next post, then alerts. Fixture: `fixtures/needs-you.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `topics[].id` | integer | The topic's id: its root post's id | posts.id |
| `topics[].kind` | `question` or `note` | The root's kind | posts.kind |
| `topics[].at` | ms | When the root was written | posts.at |
| `topics[].last_at` | ms | When the newest post in the topic was written | posts.at |
| `topics[].from` | string | The root's sender | posts.sender |
| `topics[].to` | string | The root's addressee | posts.addressee |
| `topics[].ticket` | string or null | The ticket it is about | posts.ticket of the root |
| `topics[].label` | string | Short label: the repo when there is a ticket, else a few words | question body `topic`; for a note, the ticket's repo or `note` |
| `topics[].keep_list` | bool | It asks approval for a keep-list matter | question body; `false` for a note |
| `topics[].title` | string | The question in one sentence, or the note's first line | question body `title`; note body |
| `topics[].state` | `open` or `closed` | Whether more may be written | an `answer` or `closed` post in the topic closes it |
| `topics[].owes` | string or null | Who writes next while open; `null` once closed | contracts.md, Board |
| `topics[].replies` | integer | Posts after the root | posts with topic = id |
| `topics[].last` | string | First line of the newest post | posts.body |
| `topics[].closed_at` | ms or null | When it was closed | the `answer` or `closed` post |
| `topics[].closed_by` | string or null | Who closed it | that post's sender |
| `alerts[].at` | ms | When it was raised | posts.at, or the note's last post |
| `alerts[].kind` | `alert` or `note` | An alert post, or the owner's note a role has owed a reply to for over an hour | posts.kind; `note`: the topic's owes and last post |
| `alerts[].state` | `open`, `info`, `clear` | Whether it still needs attention | not stored yet: an alert post has no state. Until it is, every alert post of the last 24 hours is `open` |
| `alerts[].text` | string | One line | posts.body; for `note`, written by yardd |
| `alerts[].ticket` | string or null | Ticket the alert names; the row opens it | posts.ticket |
| `alerts[].topic` | integer or null | For `note`: the note's topic; the row opens it | posts.id of the note |

`topics` holds every open topic whose `owes` is `owner`: a question to the owner, or the owner's note a role has replied to. Its rows are topic summaries, the shape `GET /api/topics` lists. Topics come oldest first by `last_at`, so the one that has waited longest on the owner is on top. A topic stays here until the owner replies, answers or closes it, however long the asker has been doing other things. Alerts are alert posts addressed to `owner` or `all` from the last 24 hours, plus yardd's own: a ticket whose next round is round 4 or later (the round `position` says is starting, so a ticket stopped before its round shows too) and notes a role has owed a reply to for over an hour.

The question body. Issue #50 stores a post body as text. The console needs the parts of a question's root, so a question's body is a JSON object with the fields `topic`, `keep_list`, `title`, `context`, `options` and `recommendation` (see `GET /api/topics/{id}`, `question`), checked by `yard post --kind question` (slice 3 below). Replies, answers, closes and notes are plain text. Rejected: parsing headings out of free text, which breaks on the first role that writes them differently.

### GET /api/topics/{id}

One topic: its root, every post after it, and who owes the next. Fixture: `fixtures/topics/*.json`. `{id}` may be any post in the topic, as with `yard read --topic`; the reply names the root. A post in no topic, or a topic the owner takes no part in: 404.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `kind`, `at`, `last_at`, `from`, `to`, `ticket`, `label`, `keep_list`, `title`, `state`, `owes`, `closed_at`, `closed_by` | | As in a topic summary | As in a topic summary |
| `live_session` | bool | A role's live session is attached to the topic | nothing attaches one yet: always `false` |
| `question` | object or null | The structured body of a question's root; `null` for a note | the root's body |
| `question.context` | string[] | Facts the owner needs | question body |
| `question.options[].key` | string | `A`, `B`, … | question body |
| `question.options[].label` | string | The option in a few words | question body |
| `question.options[].recommended` | bool | The asking role recommends it | question body |
| `question.options[].for` | string[] | Arguments for | question body |
| `question.options[].against` | string[] | Arguments against | question body |
| `question.recommendation` | string | The recommendation and why | question body |
| `posts[].id` | integer | Post id | posts.id |
| `posts[].at` | ms | When | posts.at |
| `posts[].sender` | string | Who wrote it | posts.sender |
| `posts[].kind` | `question`, `note`, `reply`, `answer`, `closed` | Kind | posts.kind |
| `posts[].text` | string | The post. For a question's root, its title; for a `closed` post, the closing text, which may be empty | posts.body |

`posts` is the root and then every post in the topic, oldest first. The question body's `topic`, `keep_list` and `title` are the summary's `label`, `keep_list` and `title`.

### GET /api/topics

Lists of topic summaries for the Roles and Tickets tabs and the archive. Fixture: `fixtures/topics.json` (every topic; in fixtures mode the app applies the query itself). So that it can page by the closing post's id, as `yardd` does, each fixture summary also has a `closed_post`: that id for a closed topic, `null` for an open one. The API does not return it.

Query: `state=open|closed` (default `open`), `role=<name>` (topics between the owner and that role), `ticket=t-<n>` (topics about that ticket), `before=<id>` (closed only: the next page). Filters combine. An unknown role or ticket gives an empty list, not 404.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `topics[].id`, `topics[].kind`, `topics[].at`, `topics[].last_at`, `topics[].from`, `topics[].to`, `topics[].ticket`, `topics[].label`, `topics[].keep_list`, `topics[].title`, `topics[].state`, `topics[].owes`, `topics[].replies`, `topics[].last`, `topics[].closed_at`, `topics[].closed_by` | | A topic summary, as in needs-you | As in needs-you |
| `next_before` | integer or null | Pass as `before` for the next page of closed topics; `null` on the last page and for open lists | the id of the post that closed the page's last topic |

Open topics come oldest first by `last_at`, unpaged: the owner has few open at a time. Closed topics are the archive: newest first by the post that closed them, 20 to a page; `before=<id>` returns those closed by a post with a smaller id.

The console shows only topics the owner takes part in: the owner wrote the root, is its addressee, or wrote in a topic for `all`. Topics between roles stay off it; the roles' own posts reach the console through activity.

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
| `problem` | string or null | The text under the body's `## Problem` heading (descriptions.md); `null` when the heading is absent | tickets.body |
| `after` | string or null | The text under the body's `## After this` heading; `null` when the heading is absent | tickets.body |
| `intro` | string or null | The body's text before `## Done when` (all of it without that heading); `null` when blank. The page shows it when `problem` and `after` are both `null` | tickets.body |
| `review` | object or null | The review, once one is recorded; `null` before | see below |
| `review.tier` | `small`, `standard`, `deep` | The review's tier | tickets.tier, `tier.raised` |
| `review.tier_words` | string | The tier as the page shows it: `quick`, `standard`, `thorough` | fixed map |
| `review.reviewers` | string[] | Each review job's model, by its entry's `display` (models.md), else the model id; the family where no model is recorded | jobs.model, jobs.family, `[models]` |
| `review.round` | integer | The newest round: 1 for the first review, one more for each fix round | events |
| `review.findings_open` | integer | Findings still open, across rounds | findings |
| `review.findings_closed` | integer | Findings no longer open, across rounds | findings |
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
| `question` | integer or null | The open question topic about this ticket, if any | posts (as in needs-you) |
| `decisions[].id` | string | `D-<n>-<k>` | decisions.ticket_id, decisions.n |
| `decisions[].text` | string | The decision in one sentence | decisions.text |
| `decisions[].kind` | `owner`, `team`, `role` | Kind | decisions.kind |
| `decisions[].decided_by` | string or null | Role that decided | decisions.decided_by; `null` for a decision recorded before the column |
| `decisions[].ratified_by` | string or null | Role that ratified | decisions.ratified_by |
| `decisions[].at` | ms | When it was recorded | decisions.at |
| `decisions[].replaced_by` | string or null | `D-<n>-<k>` of the decision that replaced it | not stored yet: always `null` |

The ticket's page reads, in order: title; position, and the park when parked; Problem; After this (or the intro when the body has neither); Done when; Review; Decisions, one a row, a replaced one behind "Show replaced"; Topics; then Steps, a `<details>` closed except while the ticket is parked. It lists its topics with the owner, open first, from `GET /api/topics?state=open&ticket=<id>` and then `GET /api/topics?state=closed&ticket=<id>`; with none, the Topics section and its heading are absent.

### GET /api/roles

Fixture: `fixtures/roles.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `roles[].name` | string | Role name | the keys of the config's `[roles]` tables, or surveyor, flywheel and switchyard without one (`Config::role_names`) |
| `roles[].doing` | string or null | The one line the role sets; `null` until it sets one | role_status.doing, set by `yard status --role <name> --doing <s> [--waiting <s>]...` |
| `roles[].since` | ms or null | When it set that line; setting the same line again keeps the time | role_status.since |

### GET /api/roles/{name}

A role's status sheet. Fixture: `fixtures/roles/*.json`. Unknown role: 404.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `name`, `doing`, `since` | | As in the list | As in the list |
| `waiting` | string[] | What it waits on, as the role wrote it; `[]` until it sets any | role_status.waiting |
| `posts[].id` | integer | Post id | posts.id |
| `posts[].at` | ms | When posted | posts.at |
| `posts[].sender` | string | The role | posts.sender |
| `posts[].kind` | `decision`, `alert`, `report` | Kind | posts.kind |
| `posts[].ticket` | string or null | Ticket it is about | posts.ticket |
| `posts[].lines` | string[] | The body, one entry per line | posts.body split on newlines |
| `posts[].decision` | object or null | For a decision post | |
| `posts[].decision.id` | string or null | Decision id | the first `D-<ticket>-<n>` in the post's body that the decisions table holds; `null` when it names none (a decision with no ticket has no id in the store) |
| `posts[].decision.ratified_by` | string or null | Ratifying role | decisions.ratified_by of that decision |
| `posts[].decision.ratified_at` | ms or null | When ratified | decisions.ratified_at |
| `lessons[].id` | string | `L-<id>` | lessons.id; live lessons only, by id |
| `lessons[].kind` | `command`, `quirk`, `fact` | Kind | lessons.kind |
| `lessons[].scope` | string[] | Its scopes as written, sorted: `always`, `repo:<owner/name>`, `tool:<name>`, `kind:<subject kind>`, `ticket:t-<n>` | lesson_scopes.scope |
| `lessons[].text` | string | The lesson | lessons.text |
| `lessons[].evidence` | string | What it was learned from: `P-<id>`, `E-<seq>` or `M-<id>` | lessons.evidence |
| `lessons[].created_at` | ms | When added | lessons.created_at |
| `lessons[].last_applied_at` | ms or null | When last loaded into a brief | lessons.last_applied_at |
| `lessons[].replaces` | string or null | `L-<id>` of the lesson it replaced | lessons.replaces |
| `lessons_changed_7d` | integer | Lessons added, rescoped or retired in the last 7 days; a rescope counts once | lessons.created_at, lessons.retired_at |
| `commitments[].id` | string | `C-<id>`; open and fired commitments only, oldest first | commitments.id |
| `commitments[].trigger` | string | The trigger as written | commitments.trigger |
| `commitments[].text` | string | What to do | commitments.text |
| `commitments[].state` | `open`, `fired` | State | commitments.state |
| `commitments[].fired_at` | ms or null | When it fired | commitments.fired_at |

The owner changes lessons and commitments only by a note to the role (`docs/design/roles.md`, section 2).

Posts are today's posts sent by the role, of kinds `decision`, `alert` and `report`. The sheet's open topics with the owner come from `GET /api/topics?state=open&role=<name>`, each showing who owes the next post; they take the place of separate lists of questions and notes.

### GET /api/activity

Today's record: yardd's events and every role's posts, newest first, without pushes and CI results; `?all=1` returns those too, for debugging. Fixture: `fixtures/activity.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `items[].at` | ms | When | events.at or posts.at |
| `items[].source` | string | `yardd` for its own record, else the posting role | posts.sender |
| `items[].kind` | `merge`, `park`, `main`, `button`, `decision`, `alert`, `report`; `ci` only with `?all=1` | Row label and filter | see below |
| `items[].ticket` | string or null | The row opens this ticket | events.ticket_id or posts.ticket |
| `items[].text` | string or null | One line, for a yardd row | written by yardd from the event |
| `items[].post` | object or null | For a role's post: the post, as in `roles/{name}`.posts | posts |

yardd rows come from: `merge.done` (merge); `parked`, `unparked`, `spend.stopped` (park); main turning red or green (main; from the `main_states` record, so it survives a restart); `push.done`, `wait_ci.done`, `wait_ci.rerun` (ci, with `?all=1` only); and the owner's own writes: replies, answers, closes, notes and button presses (button; presses are not stored yet, see the Actions ticket).

A role's row is one of its `decision`, `alert` or `report` posts, and yardd's own alert posts to `owner` show the same way, with source `yardd`; other posts by roles are not in the activity. A decision post's `decision` is the first `D-<ticket>-<n>` its body names that the store has, with every field `null` when it names none.

### GET /api/status

The whole `yard status` payload (contracts.md, Service): `host`, `paused`, `red`, `running`, `parked` (the ids this host holds that are stopped), `parks` (every parked ticket as `{ticket, reason, taker, since}`) and `builds`. A signed-in session only: without one, 401 `sign_in`. Fixture: `fixtures/status.json`.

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

Every topic write is a post from `owner`, made under the board's rules (contracts.md, Board), so the console and `yard post` can never disagree about who may write.

| Endpoint | Body | Effect |
|---|---|---|
| `POST /api/topics/{id}/reply` | `{"text": "..."}` | Writes a `reply` from `owner` in the topic of post `{id}`, to the other party. The app sends a reply without a confirm sheet; an answer or a close asks first. Replies `{"ok": true, "text": ..., "post": <id>}` |
| `POST /api/topics/{id}/close` | `{}` or `{"text": "..."}` | Closes the topic: writes a `closed` post from `owner` with the text, empty when none |
| `POST /api/questions/{id}/answer` | `{"option": "A"}` | Answers a question with one of its options: writes an `answer` from `owner` to the asker whose text is the option's key and label, which closes the topic. The role records the decision (`yard answer`), which unparks the ticket. An answer in words is a reply, then a close |
| `POST /api/roles/{name}/notes` | `{"text": "..."}` | Writes a `note` from `owner` to `{name}`, which opens a topic. Replies `{"ok": true, "text": ..., "topic": <id>}` |
| `POST /api/actions/pause` | `{}` | Pauses launching (memory) |
| `POST /api/actions/resume` | `{}` | Resumes launching |
| `POST /api/actions/restart-role` | `{"role": "..."}` | Restarts the role's process |
| `POST /api/actions/restart-workers` | `{}` | Restarts the worker on each lane host |
| `POST /api/actions/stop-lane` | `{"ticket": "t-<n>"}` | Cancels the ticket's running job and parks it with reason `stopped` |
| `POST /api/tickets/{id}/unpark` | `{}` or `{"note": "..."}` | Signed. `yard unpark` by `owner`, with the note when given (parks.md section 2). Refused with 409 when the ticket is not parked. Parked is what the position fold says, not the last record: a `tier.set` or `park.moved` after the park leaves it parked (contracts.md, `unparked`) |
| `POST /api/tickets/{id}/park-move` | `{"to": "<role>", "why": "..."}` | Signed. `yard park move` by `owner` |

Status codes for the topic writes:

| Status | When |
|---|---|
| 200 | Written |
| 400 | The body is not the JSON above; `text` is empty or only spaces (reply, note); `option` is not one of the question's keys |
| 403 | The owner may not write this: not a party to the topic, or closing a topic for `all` someone else opened; or `Origin` is not the console's |
| 404 | No such post or topic; for an answer, `{id}` is not in a question's topic; no such role |
| 409 | The topic is closed. Nothing is written |
| 413 | The body is over the size limit |
| 415 | Not `application/json` |

Each button press is recorded on the board as a post from `owner`.

Every write needs the owner's session. With `[console] signed_writes` on (default off, `identities.md` section 4 and its ticket 15), a signed write also needs a fresh passkey assertion: see Passkey below, and `identities.md` section 4 for the two tiers (#211). A request under `/api/` with a method other than `GET` or `HEAD` that lacks what its tier needs, once its `Host` and `Origin` have passed (421 and 403, #115), gets 401 and `{"ok": false, "error": "<why>"}`, before its content type or body is looked at; `error` is `sign_in` with no live session and `assertion_required` for a signed write with no valid assertion.

## Passkey

The design is `identities.md`, section 4. This section says what the console does with it.

### Secure context

A browser offers WebAuthn only in a secure context: an `https` page, or `http://localhost`. `yardd` speaks plain HTTP on a loopback address, so on the tailnet the console is reached through `tailscale serve`, which terminates HTTPS with the tailnet's certificate for the host's `ts.net` name and forwards to `[console] listen`:

```
tailscale serve --bg --https=443 http://127.0.0.1:7878
```

The console's origin is then `https://<host>.<tailnet>.ts.net`, reachable only from the owner's tailnet. `[console] rp_id` is that host name and `[console] origin` is that URL. `yardd` refuses to start when `origin` is neither `https` nor `http://localhost`, or when `rp_id` is not its host or a parent domain of it. `origin` is also what #115 checks `Host` and `Origin` against. Without `rp_id` the console serves reads and refuses every write. For tests and work on the box itself, `rp_id = "localhost"` and `origin = "http://localhost:<port>"` work with no certificate. Rejected: TLS inside `yardd`, which would need a certificate, its renewal and a TLS dependency for what `tailscale serve` already does.

### Enrol

1. Admin runs `yard owner enroll --label phone` on the box. It prints a one-time code, good for 10 minutes; `yardd` stores its SHA-256. `yard owner list` prints the live passkeys and `yard owner revoke <id>` ends one.
2. The owner opens `/enrol` on the phone and types the code. The page posts `{"code"}` to `POST /auth/enrol/options`, which answers with WebAuthn creation options (user verification required), and calls `navigator.credentials.create`.
3. The page posts `{"code", "credential"}` to `POST /auth/enrol`. `yardd` verifies the credential and, in one transaction, marks the code used and stores the credential: its id, its COSE public key, its counter and the label.

A code that is unknown, used or expired gets 401. A credential that does not verify gets 400 and leaves the code good.

### Sign in

Reads need no sign-in. The app shows a sign-in sheet when a write answers 401 `sign_in`. It posts to `POST /auth/login/options`, calls `navigator.credentials.get`, and posts the credential to `POST /auth/login`, which sets the session cookie for `[console] session_days` (default 7). With `signed_writes` off, every write then goes out with no prompt. With it on, a reply, a note, a close and an answer to a question without `keep_list` do. `POST /auth/logout` ends the session.

### Each signed write

An answer to a question whose `keep_list` is set, and each action button. With `[console] signed_writes` off, step 1 answers `{"id", "assertion": false}`, step 2 is skipped, step 3 sends the id in `X-Yard-Challenge`, and step 4 checks everything but the assertion. With it on:

1. The app posts `{"method": "POST", "path": "/api/...", "body": "<the body as text>"}` to `POST /auth/challenge`. `yardd` stores a challenge with the SHA-256 of `method`, `path` (the request target, query included) and `body`, for 2 minutes, and answers with WebAuthn request options. At most 64 challenges wait at once; over that the answer is 503. With no passkey registered it is 409.
2. The app calls `navigator.credentials.get` with those options: the device asks for the owner's face, finger or PIN.
3. The app sends the write with the header `X-Yard-Assertion`: the credential's `toJSON()` as JSON, in base64. The body is the write's own, unchanged.
4. One guard in `yardd` checks every signed write: the request carries a live session, the challenge was issued to that session, is waiting and not expired, the request hashes to the challenge's action, and the assertion verifies (signature against the stored public key, origin, relying party, user verification, and a counter that does not go backwards). It then, in the write's own transaction, deletes the challenge and records the use on the credential, and only if the assertion's signature counter is above the stored `sign_count` (or both are 0, for an authenticator that keeps none): the library checks the counter against the one the challenge was issued with, which two challenges issued together share. Only the request whose delete removed the row runs; a second submission of the same assertion gets 401.

The guard hands the write the credential that signed, so slices 4 and 7 can record its label on the board.

The `/auth/` routes take `POST` with `Content-Type: application/json` only (415 otherwise), for the reason the write endpoints do.

Sign-in, the session cookie, the session tier and binding a challenge to a session are built (#211). `POST /auth/challenge` needs a live session (401 `sign_in` otherwise). A write's refusal is `{"ok": false, "error": "sign_in" | "assertion_required" | "<why>", "detail": "<why>"}`; the app signs in on `sign_in` and sends the write once more.

## Tickets

Rust slices that serve this API from `yardd`. Each depends on issue #50 (posts) unless it says otherwise.

### 1. HTTP server and static files

Built (#63).

Done when:
- [ ] `yardd` listens on a configured tailnet address and serves `yard/console/` at `/`, with no new runtime dependency unless the PR body gives a reason (std `TcpListener` and a small HTTP/1.1 reader are enough for one reader).
- [ ] `GET /api/system` returns the table above from slots and memory, with `quota: []`, and a test reads it through a socket.
- [ ] Unknown paths get 404; a request body over a set size gets 413; `..` in a path gets 400.
- [ ] Every response sets `Content-Security-Policy: default-src 'self'` and `Cache-Control: no-store` for `/api/`.

### 2. Ticket reads

Built (#70).

Done when:
- [ ] `GET /api/tickets` and `GET /api/tickets/{id}` return the tables above, with every field present.
- [ ] `group`, `position`, `tone` and `steps` come from `position()` and the events, with a test per group.
- [ ] `done_when` is parsed from the body's `## Done when` list; a body without one gives `[]`.
- [ ] The fixture files for t-41, t-49 and t-39 are rebuilt from a store seeded in a test, and the test compares field names with the fixtures.

### 3. Needs you and topic reads

Done when:
- [ ] `yard post --kind question` fails, writing nothing, unless the body is a JSON object with `topic` (string), `keep_list` (bool), `title` (string), `context` (string[]), `options` (objects with `key`, `label`, `recommended`, `for`, `against`) and `recommendation` (string). Every other kind keeps a plain-text body.
- [ ] `GET /api/needs-you` returns `topics[]` with `id`, `kind`, `at`, `last_at`, `from`, `to`, `ticket`, `label`, `keep_list`, `title`, `state`, `owes`, `replies`, `last`, `closed_at`, `closed_by`: every open topic the owner takes part in whose `owes` is `owner`, oldest first by `last_at`. A test shows a question leave the list when the owner replies and come back when the role replies.
- [ ] `GET /api/needs-you` returns `alerts[]` with `at`, `kind`, `state`, `text`, `ticket`, `topic`: alert posts to `owner` or `all` from the last 24 hours, tickets whose next round is 4 or more, and note topics the role has owed a reply to for over an hour.
- [ ] `GET /api/topics/{id}` returns the summary fields plus `live_session` (`false`), `question` (`context`, `options[]` with `key`, `label`, `recommended`, `for`, `against`, and `recommendation`; `null` for a note) and `posts[]` (`id`, `at`, `sender`, `kind`, `text`), for any post id in the topic; 404 for a post in no topic or a topic without the owner.
- [ ] `GET /api/topics` takes `state`, `role`, `ticket` and `before`, and returns `topics[]` and `next_before`: open oldest first, unpaged; closed newest first by the closing post, 20 to a page. A test pages through 45 closed topics.
- [ ] `needs-you.json`, `topics.json` and one fixture under `topics/` for each kind are rebuilt from a store seeded in a test, as slice 2 does for tickets.

### 4. Topic writes

Depends on 3.

Done when:
- [ ] `POST /api/topics/{id}/reply` with `{"text"}` writes a `reply` from `owner` to the other party and returns its `post` id.
- [ ] `POST /api/topics/{id}/close` with `{}` or `{"text"}` writes a `closed` post from `owner`.
- [ ] `POST /api/questions/{id}/answer` with `{"option"}` writes an `answer` from `owner` whose text is the option's key and label, closing the topic.
- [ ] `POST /api/roles/{name}/notes` with `{"text"}` writes a `note` from `owner` and returns its `topic` id.
- [ ] Each endpoint returns the status codes in the table above, with a test per code, including 409 on a closed topic for reply, close and answer, and 403 on closing a topic for `all` the owner did not open.
- [ ] Each write goes through the same store calls as `yard post` and `yard close`, so the board's checks are not written twice.

### 5. Role sheets

Built (#101).

Done when:
- [ ] A migration adds role status: `doing`, `since`, `waiting`, set by a new `yard status --role <name> --doing <s> [--waiting <s>]...`.
- [ ] `GET /api/roles` returns `roles[]` with `name`, `doing`, `since`.
- [ ] `GET /api/roles/{name}` returns `name`, `doing`, `since`, `waiting` and `posts[]` (`id`, `at`, `sender`, `kind`, `ticket`, `lines`, `decision` with `id`, `ratified_by`, `ratified_at`); 404 for an unknown role.
- [ ] The role sheet lists `GET /api/topics?state=open&role=<name>`; nothing in `roles/{name}` repeats it.

### 6. Activity

Done when:
- [ ] `GET /api/activity` merges today's events and posts, newest first, with the kind mapping above.
- [ ] A red main on a repo is appended as an event-like record that survives a restart (it is memory only today).
- [ ] Decisions get `decided_by` and `ratified_at` columns in a new migration, and the activity and ticket reads use them.

### 7. Action buttons

Done when:
- [ ] The five action endpoints work and each press writes an owner post of a new kind `action` (contracts.md updated in the same PR).
- [ ] `stop-lane` adds the park reason `stopped` (contracts.md updated) and cancels the job through the job runner.
- [ ] `restart-role` and `restart-workers` restart through the service manager on the box and the worker's connection on a lane host; a test with fakes shows the order of calls.
- [ ] `launching.paused_by` reports `owner` after a pause.

### 8. Passkey

Built (#88), ahead of 4 and 7: the guard covers every write they add.

Done when:
- [ ] The owner registers one passkey from a phone; its public key is in the store.
- [ ] Every write endpoint refuses a request without a valid assertion with 401.
- [ ] The confirm sheet asks for the passkey and the "comes in a later slice" line is gone.

### 9. Quota and nightly push

Done when:
- [ ] `yardd` stores the last quota reading per subscription and the last nightly push time and result.
- [ ] `GET /api/system` returns them; the System tab shows them.

### 10. The owner ends or moves a park

Depends on: parks.md P1; identities ticket 8.

Done when:
- [ ] `POST /api/tickets/{id}/unpark` and `POST /api/tickets/{id}/park-move` exist as signed writes and do what the CLI commands do, by `owner`.
- [ ] A park topic the owner owes shows both as buttons, each behind a confirm sheet.
- [ ] Tests through a socket: each write with a valid assertion changes the record; each without one is refused and writes nothing; unpark on a ticket that is not parked returns 409; unpark on a parked ticket whose last record is `park.moved` succeeds.

## Amendment 2026-12-03: after the first day of use

What the first reader of the console could not use, and what changes. Whether the tabs stay as the console's shape is not decided here; every change below holds under either answer.

| Seen | Change |
|---|---|
| System has no list, yet sits in the three-pane layout with an empty pane | A tab with no list uses one pane across the list and detail panes. Its content is laid out as cards in a grid that wraps, not capped at the 72-character measure |
| Activity is mostly pushes and CI results, which the reader can do nothing with | `GET /api/activity` leaves out `push.done`, `wait_ci.done` and `wait_ci.rerun`. What stays is what only the reader can act on or what stops everything: a main turning red or green (kind `main`: it holds launches); a PR that can merge only past a red check (a required check red on its head with no rerun left; one alert per head sha) (kind `alert`: that merge is the owner's); and CI that cannot run, by an outage or a job queued over an hour (kind `alert`). CI queue and outage alerts arrive with parks P2; until then the owner sees a red check only. The kind `ci` is gone. `?all=1` returns every row, for debugging |
| A ticket's page starts with its steps | The page's order: title; position, and the park when parked; Problem; After this; Done when; Review; Decisions; Topics; then Steps, closed by default (`<details>`), open by default only while the ticket is parked |
| A ticket shows a title and Done when, and the reader cannot tell what it is for | `GET /api/tickets/{id}` gains `problem` and `after`, the text under the body's `## Problem` and `## After this` headings (descriptions.md), each `null` when the heading is absent. With both `null` the page shows the body's text before `## Done when`, and when that is empty the line "This ticket does not say what it is for" |
| The review box reads "Deep review; gpt" | `review` becomes an object, and the app writes it as a sentence: "Reviewed by GPT-6.1 Terra (thorough): 3 findings, 2 fixed, 1 open. Round 2." A ticket not yet reviewed says "Not reviewed yet" |
| Decisions run together | One decision a row: its text first, in full; under it one line, "<decided by>, ratified by <role>, <date>", and the id in small type. A decision replaced by a later one is behind "Show replaced" |
| Topics on a ticket is always blank | Shown only when the ticket has a topic. The section and its heading are absent otherwise |

The CI alerts to `owner` are `yardd`'s, one per condition, beside the roles' alerts of parks.md section 1: an outage after `[waits] alert_after_minutes`, a queued job at one hour, each with a clearing note when it ends.

`review`, when not `null`:

| Field | Type | Meaning | Source |
|---|---|---|---|
| `review.tier` | `small`, `standard`, `deep` | The review's tier | tickets.tier, `tier.raised` |
| `review.tier_words` | string | The tier as the page shows it: `quick`, `standard`, `thorough` | fixed map |
| `review.reviewers[]` | string[] | Each review job's model, by its entry's `display` (models.md), else the model id; the family where the model is not recorded | jobs.model, jobs.family |
| `review.round` | integer | The newest round | events |
| `review.findings_open`, `review.findings_closed` | integer | Counts across rounds | findings |

`decisions[]` gains `at` (ms, when it was recorded) and `replaced_by` (`D-<n>-<k>` or `null`).

Two things the first day showed that are not console faults. Needs you was empty because questions reached their reader by other channels; a role's question to the owner is a `question` post, and the roles' charters say so. The Topics tab was empty because roles not yet run by yard do not post to its board.

### 11. Fixes after the first day of use

Done when:
- [ ] System spans both panes at 900px and wider, as a grid of cards; under 900px it is unchanged.
- [ ] `GET /api/activity` omits the three CI rows and gives main's turns the kind `main`; a PR whose only way to merge is past a red check, and a CI job queued over an hour or an outage the adapter reports, each write one alert post to `owner`; `?all=1` returns every row. The fixture and the filter chips follow.
- [ ] The ticket page has the order above; Steps is a closed `<details>` except while the ticket is parked.
- [ ] `GET /api/tickets/{id}` returns `problem`, `after`, the `review` object, and `at` and `replaced_by` on each decision; fixtures cover a ticket with both parts, with neither, and not yet reviewed.
- [ ] The review sentence and the decision rows render as above; a replaced decision is hidden until "Show replaced".
- [ ] A ticket with no topic shows no Topics section.
- [ ] Tests through the HTTP server for each new field, and a DOM test for the page order.

