# Console API

Status: slices 1 to 5 below are served; the rest is a proposal, 2026-12-02. The front end in `yard/console/` reads this API, and runs today against `yard/console/fixtures/` (open `index.html?fixtures=1` from any static file server). Spec 4.7 and 4.8 say what the console is; this page says what it reads and writes, and where yardd finds each field.

## Rules

- `yardd` serves the console's static files and this API on the tailnet, under one origin: `/` for the files, `/api/` for the endpoints.
- `yardd` answers only a request whose `Host` names the console: the listen address, `localhost` on its port, or the host of `[console] origin`. Anything else gets 421, so a page on another name that rebinds its DNS to the console's address reads nothing; to the browser such a request is same-origin, so CORS and the content-type rule below do not stop it. One path is the exception: `GET` and `HEAD` of `/.well-known/apple-app-site-association` are also answered when `Host` is the `[console] rp_id` host, bare or on port 443. A device fetches that file from the `rp_id` host on port 443, since an associated domain cannot name a port, so when `origin` names another port the owner forwards that one path from 443 and it arrives with that `Host` (`app.md`, Sign-in). The file is public and read-only, so the rebinding guard protects nothing on it; every other path, and any other method on this one, keeps the check. A write also needs `Origin` to be one of those origins, or it gets 403. A client has 5 seconds to send its whole request and 5 more to read the answer, so slow clients cannot hold the 16 connections (#115).
- Every response is one JSON object. Every field in the tables below is always present; an empty value is `null` or `[]`, never a missing key. `yard/console/check.sh` holds the fixtures to this.
- A table row whose Meaning or Source says "not built (t-<n>)" names a field ahead of its code: `check.sh` skips it, so neither the fixture nor the response has it yet, and ticket t-<n> removes the mark and adds the field to the fixture.
- Times are Unix milliseconds, as in the store (`Timestamp`). The app shows them as `HH:MM` in the phone's time zone.
- A ticket id is the string `t-<tickets.id>`. A topic id is the post id of its root, a question or a note (an integer); the app shows a question's as `Q-<id>` and a note's as `N-<id>`. A decision id is `D-<ticket number>-<n>` from the `decisions` table.
- `repo` in a response is the name part of `tickets.repo` (`owner/name` → `name`).
- "Today" means since 00:00 on `yardd`'s clock.
- Lists come newest first, except where a table says otherwise.
- Refresh: the app polls every 10 seconds, and every 5 seconds while a topic is open on screen, so a role's reply shows without a reload. It fetches the endpoints behind what is on screen (the current tab, or the open ticket, role, topic or archive) and `needs-you` for the tab badge. It stops while the page is hidden or a confirm sheet is open, and fetches at once when the page shows again or the owner changes tab. It redraws only when a response changed, and never over text the owner is typing: in a topic it redraws the posts and leaves the reply box alone. Rejected: server-sent events or a websocket. They need a second code path in `yardd` for a page one person reads; polling a handful of small reads is cheap.
- Text entry: every place the owner writes is a plain `<textarea>`, with no key handlers of its own, autocorrect overrides or custom input of any kind, so the system's dictation and dictation tools that paste text work in it. A half-written reply is kept in `localStorage` under `yard.draft.<topic id>` (a new note under `yard.draft.note.<role>`) on every `input` event, restored when the topic opens again, and cleared when yardd accepts the write. Rejected: a chat stream. A topic view is a list of posts and one reply box.
- Source words used below: "tickets", "events", "claims", "jobs", "runs", "slots", "reviews", "decisions" are the store tables of those names. "posts" is the board's table from issue #50 (`id`, `at`, `sender`, `addressee`, `kind`, `ticket`, `reply_to`, `body`, and `detail` from Amendment (14)). "memory" is state `yardd` holds only in memory (see contracts.md, Service). "not stored yet" means nothing holds it today; the ticket that adds it is in Tickets below.

## Layout and keys

One page, one code path for data and rendering; the width picks the layout in CSS, plus the little JS the two-pane selection needs. No framework and no build step.

- Under 900px, the phone layout: one column at most 480px wide, the tabs in a bottom bar, and a detail view that covers the screen with a Back button. Hit targets stay at least 44px.
- From 900px, the laptop layout: the tabs in a left sidebar with labels and the needs-you count; the list in a middle pane; the open item's detail in a right pane. Both panes show at once and scroll on their own. Opening a row leaves the list in place and marks that row (`aria-current="true"`). With nothing open the right pane says so in one line.
- Measure: in the right pane the detail is capped at 72 characters plus padding, so prose stays readable on a wide screen.
- Width: the Yard screens (Tickets, a ticket, System, Reports) put their content in one column centred in the pane, at most 1000px for a list and 720px for reading; the title bar stays the pane's full width. A full-width list puts a row's state far from its title on a wide screen. Rejected: columns aligned to the sidebar's edge, which leave a growing empty band on the right.
- Routing: the URL hash names the tab and the open item, `#<tab>` or `#<tab>/<kind>/<id>`, where kind is `t` (ticket), `r` (role), `topic` or `archive`: `#tickets/t/t-49`, `#needs/topic/1`. Every change of tab or open item goes through the hash, at both widths, so a reload or a pasted link restores the view and Back steps through what was opened. A hash naming no known tab shows Needs you.
- Keys, read by one `keydown` handler on the document: `j` or Down and `k` or Up move focus through the list's rows (on the phone, only while no detail covers the list); `Enter` opens the focused row; `Esc` closes a sheet, or clears the open item; `g` then `n`, `t`, `r`, `a` or `s` switches to Needs you, Tickets, Roles, Activity or System; `r` focuses the open topic's reply box; Cmd-Enter or Ctrl-Enter in the reply box sends it, and in a note sheet sends the note; `?` lists the keys. While a text field has focus only `Esc` and the send chord do anything, so typing and dictation reach the field unchanged.
- Drafts: a reply's draft is keyed by its topic, so switching to another topic and back keeps it (see Text entry above).

## Read endpoints

### GET /api/needs-you

Open topics in which the owner owes the next post, then alerts. Fixture: `fixtures/needs-you.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `topics[].id` | integer | The topic's id: its root post's id | posts.id |
| `topics[].kind` | `question`, `note` or `alert` | The root's kind; an alert to the owner is a root | posts.kind |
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
| `topics[].asked_by` | string | Who wrote the oldest post the owner still owes in it: the role that asked or tagged, the parked role, or `yardd` for its own alert (Amendment 2026-12-05 (5)) | posts.sender |
| `topics[].work` | string or null | The slug of the piece of work or stream the topic's root is placed in; `null` for General. As `topics[].work` in the thread list (D-297-3) | works, posts.work |
| `topics[].closed_at` | ms or null | When it was closed | the `answer` or `closed` post |
| `topics[].closed_by` | string or null | Who closed it | that post's sender |
| `topics[].activity` | array | One entry per role that is working on the thread or has it (Whether anything is being done; D-271-1, P-809), `working` first, then the earliest `since`, a tie going to the role the owner's newest post names first; `[]` when no role is in either state | activations, post_pickups |
| `topics[].activity[].role`, `topics[].activity[].since` | string, ms | The role, and when its state began: its job's start for `working`, its pick-up for `has_it` | as above |
| `topics[].activity[].state` | `working` or `has_it` | `working` while a job of the role started by this thread (or by a post in its park thread) runs; else `has_it` | as above |
| `alerts[].at` | ms | When it was raised | posts.at, or the note's last post |
| `alerts[].kind` | `alert` or `note` | An alert post, or the owner's note a role has owed a reply to for over an hour | posts.kind; `note`: the topic's owes and last post |
| `alerts[].state` | `open`, `info`, `clear` | Whether it still needs attention | not stored yet: an alert post has no state. Until it is, every alert post of the last 24 hours is `open` |
| `alerts[].text` | string | One line | posts.body; for `note`, written by yardd |
| `alerts[].ticket` | string or null | Ticket the alert names; the row opens it | posts.ticket |
| `alerts[].topic` | integer or null | For `note`: the note's topic; the row opens it | posts.id of the note |

`topics` holds every open topic whose `owes` is `owner`: a question to the owner, a post that tags the owner, a park the owner takes, or an alert to the owner that is the topic's root (the amendment's "Who owes" row; a role's plain reply to the owner's note no longer counts). Its rows are topic summaries, the shape `GET /api/topics` lists. Topics come oldest first by `last_at`, so the one that has waited longest on the owner is on top. A topic stays here until what the owner owes ends, however long the asker has been doing other things: a question when the owner answers it, a tag or an alert when the owner next writes in the topic, a park when it is released, and any of them when the topic is closed. Alerts are alert posts addressed to `owner` or `all` from the last 24 hours that are not a topic's root, plus yardd's own: a ticket whose next round is round 4 or later (the round `position` says is starting, so a ticket stopped before its round shows too) and notes a role has owed a reply to for over an hour. An alert to the owner is a topic root (ticket 12): it is listed in `topics` and not again in `alerts`, so `nav.needs_you` counts it once.

The question body. Issue #50 stores a post body as text. The console needs the parts of a question's root, so a question's body is a JSON object with the fields `topic`, `keep_list`, `title`, `context`, `options` and `recommendation` (see `GET /api/topics/{id}`, `question`), checked by `yard post --kind question` (slice 3 below). Replies, answers, closes and notes are plain text. Rejected: parsing headings out of free text, which breaks on the first role that writes them differently.

### GET /api/topics/{id}

One topic: its root, every post after it, and who owes the next. Fixture: `fixtures/topics/*.json`. `{id}` may be any post in the topic, as with `yard read --topic`; the reply names the root. A post in no topic: 404. Any topic is readable, the owner a member or not.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `kind`, `at`, `last_at`, `from`, `to`, `ticket`, `label`, `keep_list`, `title`, `state`, `owes`, `closed_at`, `closed_by` | | As in a topic summary | As in a topic summary |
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

Each summary has the fields of the thread list below, with `owes` a string array. Open topics come oldest first by `last_at`, unpaged: the owner has few open at a time. Closed topics are the archive: newest first by the post that closed them, 20 to a page; `before=<id>` returns those closed by a post with a smaller id.

By default the console lists only topics the owner takes part in: the owner wrote the root, is its addressee, or wrote in a topic for `all`. Topics between roles are listed only under `all=1` (and a stream's under `work=<slug>`); the roles' own posts reach the console through activity.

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
| `tickets[].labels` | string array | The ticket's labels; `improve` marks one a self-improvement run filed (roles.md section 4) | tickets.labels |
| `tickets[].priority` | `urgent`, `normal`, `low` | The ticket's own level (order.md section 2) | tickets.priority |
| `tickets[].priority_effective` | `urgent`, `normal`, `low` | The level in effect: the highest of its own, its `fixes_main` mark's while its repo's main or release run is red, and that of every open ticket it blocks (order.md sections 3 and 4); its own for a closed ticket | `Store::effective_priorities` |
| `tickets[].priority_by` | string or null | Who set its own level; `null` for a level nobody set | tickets.priority_by |
| `tickets[].priority_why` | string or null | Why, in one line; `null` when none was given | tickets.priority_why |
| `tickets[].priority_from` | string or null | The ticket, `t-<n>`, whose level is in effect when it is neither the ticket's own nor its mark's; `null` otherwise | `Store::effective_priorities` |
| `tickets[].fixes_main` | boolean | Marked as the fix for its repo's red main (order.md section 4); the mark makes it urgent only while main or the release run is red | tickets.fixes_main_at not NULL |
| `tickets[].fixes_main_by` | string or null | Who marked it; `null` when unmarked | tickets.fixes_main_by |
| `tickets[].fixes_main_why` | string or null | Why, in one line; `null` when unmarked | tickets.fixes_main_why |

An open ticket that is blocked and unclaimed is in none of the groups and is left out.

Priority is shown in one place: the "urgent" chip on a Tickets row while `priority_effective` is `urgent` (Amendment 23, "Chips"). Its tooltip and accessible name say why, first that applies: the ticket's own `urgent`, "set by <by>: <why>"; its mark, "marked as the fix for main by <role>: <why>"; or the ticket in `priority_from` (D-138-1). No "low" or "fixes main" chip is drawn, and the console has no priority write: a role sets it with `yard ticket priority` (order.md, Amendment 2026-12-10).

### GET /api/tickets/{id}

One ticket. Fixture: `fixtures/tickets/*.json`. Unknown id: 404. Every ticket the store has gets a detail, listed or not: one closed before today has `group` `done`, and an open ticket that is blocked and unclaimed has `group` `null` and `position` `blocked by t-<n>`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `repo`, `title`, `group`, `position`, `tone`, `labels`, `priority`, `priority_effective`, `priority_by`, `priority_why`, `priority_from`, `fixes_main`, `fixes_main_by`, `fixes_main_why` | | As in the list | As in the list |
| `host` | string or null | Host running it | runs.host of the newest run |
| `pr` | integer or null | PR number | `open_pr.done`.pr |
| `pr_url` | string or null | PR link | built from tickets.repo and `pr` |
| `issue` | integer or null | GitHub issue number | tickets.github_issue |
| `issue_url` | string or null | Issue link | built from tickets.repo and `issue` |
| `problem` | string or null | The text under the body's `## Problem` heading (descriptions.md); `null` when the heading is absent | tickets.body |
| `after` | string or null | The text under the body's `## After this` heading; `null` when the heading is absent | tickets.body |
| `intro` | string or null | The body's text before `## Done when` (all of it without that heading); `null` when blank. The page shows it when `problem` and `after` are both `null` | tickets.body |
| `revision` | integer | The ticket's revision: 1 when filed, raised by each `yard ticket edit`, which names it in `--at` | tickets.revision |
| `review` | object or null | The review, once one is recorded; `null` before | see below |
| `review.tier` | `small`, `standard`, `deep` | The review's tier | tickets.tier, `tier.raised` |
| `review.tier_words` | string | The tier as the page shows it: `quick`, `standard`, `thorough` | fixed map |
| `review.reviewers` | string[] | Each review job's model, by the `display` of its own entry (models.md: the job's step, at the tier it ran under), else the model id; the family where no model is recorded | jobs.model, jobs.family, `[models]` |
| `review.round` | integer | The newest round: 1 for the first review, one more for each fix round | events |
| `review.findings_open` | integer | Findings still open, across rounds | findings |
| `review.findings_closed` | integer | Findings no longer open, across rounds | findings |
| `rounds` | integer | Fix rounds so far: one per `fix.done` (review-rounds.md, section 1e) | `position()`'s round count |
| `findings[].id` | integer | Finding id, oldest first | findings.id |
| `findings[].cause` | `implementation`, `regression`, `spec_gap`, `test_gap`, `environment`, `older`, `disputed` | Current cause; `implementation` for a finding recorded before causes | findings.cause |
| `findings[].state` | `open`, `closed` | | findings.state |
| `findings[].text` | string | First line of the finding | findings.body |
| `findings[].raised` | integer | Round it was raised in: 0 for a finding of a review before any fix, `n` for one the verify of round `n` added | the first `review.done` or `verify.done` that names it |
| `findings[].closed` | integer or null | Round whose verify closed it (a verify is sent every finding open when it starts, so a retried verify can close one an earlier verify added), or the round in which a settle closed it; `null` while open | `verify.done`, `findings.settled` |
| `round_causes[].round` | integer | The fix round, from 1 | `fix.done`, in order |
| `round_causes[].causes[]` | `{cause, share}` | Each cause of the findings the round's fix was sent, with the fraction of the round it takes: 1/`n` per finding of `n`, by the cause the store holds now. The shares of a round sum to 1; a round sent no findings (a CI fix) has none | `fix.done`.findings, findings.cause |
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
| `spend` | object | What the ticket's jobs used: the sum of the values they recorded | jobs of the ticket's runs, every one but a check, ended or running; a running job has given nothing yet |
| `spend.jobs` | integer | How many jobs the sums are over | as above |
| `spend.cost_usd` | number | Cost in USD, estimated or not | jobs.cost_usd |
| `spend.cost_jobs` | integer | How many of `spend.jobs` gave a cost; fewer means the cost is partial ("3 of 5 jobs") | jobs.cost_usd not NULL |
| `spend.estimated_usd` | number | How much of `spend.cost_usd` is the runner's estimate; a cost with no flag counts as estimated | jobs.cost_estimated |
| `spend.tokens[].kind` | `input`, `output`, `cache_read`, `cache_write` | Kind of token, in that order | |
| `spend.tokens[].total` | integer | Tokens of that kind | jobs.input_tokens, output_tokens, cache_read_tokens, cache_write_tokens |
| `spend.tokens[].jobs` | integer | How many of `spend.jobs` gave that kind; fewer means the total is partial | that column not NULL |
| `waiting` | object or null | Why the ticket waits now: its open row of `ticket_waits` (worker.md, section 6b); null with none | ticket_waits |
| `waiting.reason` | string | The reason | ticket_waits.reason |
| `waiting.host` | string or null | The host in question | ticket_waits.host |
| `waiting.cause` | string or null | What within the reason held it, such as `t-12 priority` or `memory` | ticket_waits.cause |
| `waiting.detail` | string or null | The refusal's own words | ticket_waits.detail |
| `waiting.since` | ms | When the row opened | ticket_waits.started_at |
| `merge_hold` | object or null | The ticket's merge hold (move.md, section 3), `{by, why, since}` with `since` in ms; `null` with none. The page does not draw it yet | merge_holds |

The ticket's page reads, in order: title; position, and the park when parked; Problem; After this (or the intro when the body has neither); Done when; Review, with the fix-round count (`rounds`, apart from the review round) and each finding's first line, its cause and the round it was raised in, and the round it closed in or "open"; Spend; Decisions, one a row, a replaced one behind "Show replaced"; Topics; then Steps, a `<details>` closed except while the ticket is parked. It lists its topics with the owner, open first, from `GET /api/topics?state=open&ticket=<id>` and then `GET /api/topics?state=closed&ticket=<id>`; with none, the Topics section and its heading are absent.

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
| `lessons[].scope` | string[] | Its scopes as written, sorted: `always`, `repo:<owner/name>`, `tool:<name>`, `kind:<subject kind>`, `park:<reason>`, `ticket:t-<n>` | lesson_scopes.scope |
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
| `commitments[].fired_at` | ms or null | When it last fired | commitments.fired_at |
| `commitments[].repeat` | boolean | Added with `--repeat`: it fires on every match and stays `open` (`docs/design/roles.md`, section 2a) | commitments.repeat |
| `commitments[].fires` | integer | How many times it has fired | commitments.fires |
| `commitments[].tokens` | integer | The sum of `tokens_in`, `cache_read`, `cache_write` and `tokens_out` over the activations its fires started | activations |
| `repo_decisions[].id` | string | `P-<id>`; the role's live `repo` decisions (`docs/design/roles.md`, section 2b), oldest first | posts.id |
| `repo_decisions[].repo` | string | `owner/name` | posts.repo |
| `repo_decisions[].doc` | string | The document the rule belongs in | posts.doc |
| `repo_decisions[].doc_ticket` | string | `t-<n>`: the ticket whose PR writes it | posts.doc_ticket |
| `repo_decisions[].state` | `pending`, `lapsed` | `lapsed` once the document ticket closed unmerged | derived |
| `repo_decisions[].text` | string | The decision | posts.body |
| `repo_decisions[].at` | ms | When posted | posts.at |

The owner changes lessons and commitments only by a note to the role (`docs/design/roles.md`, section 2).

Posts are today's posts sent by the role, of kinds `decision`, `alert` and `report`. The sheet's open topics with the owner come from `GET /api/topics?state=open&role=<name>`, each showing who owes the next post; they take the place of separate lists of questions and notes.

### GET /api/roles/{name}/activations

A role's usage per UTC day and its activations in those days (`docs/design/roles.md`, section 6). Fixture: `fixtures/roles/*/activations.json`. Query `days`, 1 to 90, default 7; anything else is 400. Unknown role: 404. Cost and unprompted notes are in `yard activation cost` only (D-170-1, 3).

| Field | Type | Meaning | Source |
|---|---|---|---|
| `days[].day` | string | `YYYY-MM-DD`, UTC; every day of the range, newest first | |
| `days[].activations` | integer | Activations that ended that day | activations.ended_at |
| `days[].tokens_in`, `days[].cache_read`, `days[].cache_write`, `days[].tokens_out` | integer or null | Sums over those activations; `null` when none recorded it | activations |
| `days[].wall_ms` | integer or null | Sum of their wall times | activations.wall_ms |
| `days[].misses_by_role`, `days[].misses_by_others` | integer | Misses marked that day against the role's posts, by the role itself and by anyone else | misses.by, posts.sender |
| `days[].session` | object or null | The long session's recorded day | session_days |
| `days[].session.tokens_in`, `days[].session.cache_read`, `days[].session.cache_write`, `days[].session.tokens_out`, `days[].session.wall_ms`, `days[].session.turns` | integer | As recorded | session_days |
| `rows[].id` | string | `A-<id>`; each activation queued or ended in the range, newest first, so every activation a day's totals count is listed | activations.id |
| `rows[].subject` | string | Its subject as `yard activation list` prints it: `<kind>` or `<kind>:<id>` | activations.subject_kind, subject_id |
| `rows[].ticket` | string or null | `t-<n>` | activations.ticket |
| `rows[].end_reason` | string or null | `settled`, `waiting`, `unsettled`, `timeout`, `failed`, `stopped`; `null` until it ends | activations.end_reason |
| `rows[].resumed` | bool | Whether it resumed an earlier harness session | activations.resumed |
| `rows[].started_at` | ms or null | When it started | activations.started_at |
| `rows[].tokens_in`, `rows[].cache_read`, `rows[].cache_write`, `rows[].tokens_out`, `rows[].wall_ms` | integer or null | From its job record; `null` when the record lacks it | activations |
| `rows[].stable_hash` | string or null | First 8 hex of its stable part's hash | activations.stable_hash |

The System tab reads `days=7` of this endpoint for each role (not `owner`) and shows one table, "Misses marked, last 7 days": a row per role with the sums of `misses_by_role` and `misses_by_others`. A role whose read failed is left out of the table.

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

yardd rows come from: `merge.done` (merge); `parked`, `unparked`, `spend.stopped` (park); main turning red or green (main; from the `main_states` record, so it survives a restart); `push.done`, `wait_ci.done`, `wait_ci.rerun` (ci, with `?all=1` only); and the owner's own writes: replies, answers, closes, notes and button presses (button; the `action` posts).

A role's row is one of its `decision`, `alert` or `report` posts, and yardd's own alert posts to `owner` show the same way, with source `yardd`; other posts by roles are not in the activity. A decision post's `decision` is the first `D-<ticket>-<n>` its body names that the store has, with every field `null` when it names none.

### GET /api/status

The whole `yard status` payload (contracts.md, Service): `host`, `paused`, `red`, `running`, `parked` (the ids this host holds that are stopped), `parks` (every parked ticket as `{ticket, reason, taker, since}`), `lanes` (`{in_use, cap}`, the lane cap's count) and `builds`. A signed-in session only: without one, 401 `sign_in`. Fixture: `fixtures/status.json`.

### GET /api/system

Fixture: `fixtures/system*.json`: `system.json` a busy day, with a host whose tickets wait for a lane, `system-quiet.json` nothing wrong, `system-paused.json` paused, `system-trouble.json` every trouble System names, a host not connected and a silent role among them, and `system-quota.json` a subscription under `[console] quota_warn_pct` (Amendment 13).

| Field | Type | Meaning | Source |
|---|---|---|---|
| `hosts[].name` | string | Lane host | slots.host |
| `hosts[].lanes` | integer | Lane cap | slots.lane_cap |
| `hosts[].lanes_busy` | integer | Lanes in use | the lane cap's own count (contracts.md Service): running tickets and held ones neither parked nor unparked and waiting for a run |
| `hosts[].lanes_held_parked` | integer | Held tickets that take no lane | live claims on that host stopped by `parked` or `spend.stopped`, or unparked with no run started since |
| `hosts[].builds` | integer | Build slot cap | slots.build_cap |
| `hosts[].builds_busy` | integer | Build slots in use | memory: the build cap's count |
| `hosts[].gauges` | object or null | The host's latest reading of its guarded disks (`disks[]`: `path`, `free_gb`, `min_free_gb`, `lanes`, `unreadable`), its memory (`memory`: `total_mb`, `avail_mb`), `mem_pressure`, and its floors (`min_avail_mem_pct`, `max_mem_pressure`); `null` before its first reading | memory: the worker's heartbeat, or yardd's own reading for a host that runs in process (repos.md section 5) |
| `hosts[].past` | string[] | The guards the host is past by that reading, `disk` and `memory`: it takes no new ticket and starts no build | memory: the reading against its floors |
| `hosts[].connected` | bool | The host can take calls: a host inside `yardd` always, a worker's while it is connected (Amendment 23) | memory: the worker's connection |
| `hosts[].since` | ms or null | Read with `connected`: when it connected, or when it went away. A host inside `yardd` is connected since this run started (`up_since`); a worker that has not connected in this run of `yardd` has none | memory |
| `hosts[].jobs` | integer or null | The host's job slots: its job cap in effect (worker.md section 6a); `null` for no cap | memory: the job slots' cap |
| `hosts[].jobs_busy` | integer | Job slots in use | memory: the job slots' count |
| `hosts[].waiting.lanes`, `hosts[].waiting.builds`, `hosts[].waiting.jobs` | integer, integer, integer | Tickets whose open row of `ticket_waits` names this host with reason `lane_cap`, `build_slot` or `job_cap`. A row with no host counts on no host | ticket_waits |
| `hosts[].worker` | object or null | `{version, threads}`: the worker's version and the `test_threads` its latest `capacity` gave (`threads` null until one does). For a host not connected, the last it sent; `null` if it never sent one in this run. A host inside `yardd` gives `yardd`'s version and its own `test_threads` | memory: the worker's `register` and `capacity`; configuration |
| `hosts[].worker_token` | object or null | The host's worker token, when it needs saying: `state` is `not_issued`, `expires_soon` or `expired`, and `days`, the whole days left, comes with `expires_soon` only. `null` when a token is issued with more than 7 days left, and for a host that runs in process. The System page's host row shows one line: "Worker token not issued", "Worker token expires in <n> days" or "Worker token expired", the last in the warning colour | tokens: the `worker:<host>` rows (identities.md, amendment 2026-12-06) |
| `launching.on` | bool | Launching is on | memory (pause state) |
| `launching.paused_by` | string or null | Who paused: `owner`, a role, `admin` or `red-main`. The console's button is `owner`; `yard pause` is the actor the socket resolves: until tokens are enforced, the `--by` it was given, and `admin` with none | memory |
| `launching.reason` | string or null | The reason the pause was given (`{"reason"}` on the button, `yard pause --reason`): one line, at most 200 bytes. Cleared by a resume and lost on a restart, as the pause is | memory |
| `launching.since` | ms or null | When launching was paused; `null` while it is on. A second pause while paused keeps it. Lost on a restart, as the pause is | memory (pause state) |
| `merging.now` | integer | Tickets at the merge step | the events: in-flight tickets whose position, with no PR read, runs or waits at `merge` |
| `merging.waiting` | integer | Tickets whose reviews all approve and that wait on CI before the merge step | the events: in-flight tickets at the CI wait whose position would be `merge` were CI green on their head |
| `stuck` | integer | Running jobs that started over an hour ago | jobs: no `state` yet, `started_at` over an hour before now |
| `waiting[].ticket` | string | A ticket that waits on someone: parked, or open with a blocker that is not closed; or a ready ticket with no lane (Amendment 23). A ticket parked and blocked appears once, as parked | parks, deps, the ready list |
| `waiting[].title` | string | Its title | tickets.title |
| `waiting[].kind` | `owner`, `role`, `blocker`, `ready` | `owner` when the park's taker is `owner`, `role` when it is a role, `blocker` for a ticket that is not parked and has an open blocker, `ready` for a ready ticket (open, no open blocker, no live claim, no hold) not parked. Ordered `owner` first, then `role`, then `blocker`, then `ready`, oldest first in each; the page counts the kinds itself | parks, deps |
| `waiting[].on` | string or null | The taker's name, or the open blockers' ids joined with ", "; for `ready`, the host its open wait names, null with none | the park topic's addressee, deps, ticket_waits.host |
| `waiting[].since` | ms | When the park was written, or when the ticket was filed for a blocker; for `ready`, when its open wait opened, else when it was filed | the park's run of stops, tickets.created_at, ticket_waits.started_at |
| `waiting[].why` | object or null | Why it has not started: its open row of `ticket_waits`, `{reason, host, cause, detail, since}` as the ticket read's `waiting` gives it; null with none, as for a ready ticket before its first tick ("Not looked at yet") | ticket_waits |
| `mains[].repo` | string | Configured repo | configuration |
| `mains[].state` | `green`, `red`, `running` | Main's CI | memory (red-main state) |
| `mains[].note` | string or null | "main is red, so merges are held" while main is red; "the release run is red, so merges are held" while the repo's release run is red (order.md, Amendment 2026-12-09); "main is red and the release run is red, so merges are held" while both are; `null` while neither is | memory (red-main and release state) |
| `conditions[].name` | string | An open wait condition (parks.md section 1): `github`, `github:<repo>`, `host:<name>`, `host:<name>:disk`, `host:<name>:memory`, `main:<repo>`, `ci:<repo>` or `ci-queued:<repo>` | conditions |
| `conditions[].role` | string | The role its alert goes to | conditions.role |
| `conditions[].since` | ms | When it opened | conditions.opened_at |
| `conditions[].tickets` | string[] | The tickets waiting on it | condition_holders |
| `conditions[].alerted` | bool | Its alert is written | conditions.alert |
| `conditions[].detail` | string or null | What the alert names: a red main's failed checks, the runs a CI wait is stuck on | conditions.detail |
| `quota[].name` | string | Subscription | not stored yet |
| `quota[].left` | integer | Percent left | not stored yet |
| `quota[].reset` | string | When it resets, in words | not stored yet |
| `backup.last_at` | ms or null | Newest `VACUUM INTO` copy | the backup directory's newest file |
| `backup.target` | string | Where copies go, in words (no path) | configuration |
| `backup.nightly_at` | ms or null | Last nightly push | not stored yet |
| `backup.nightly_ok` | bool or null | Whether it worked | not stored yet |
| `passkeys[].id` | integer | The passkey's row id, as `POST /api/passkeys/{id}` takes it; no key material (D-326-3) | owner_credentials.id |
| `passkeys[].label` | string | The passkey's label | owner_credentials.label; live passkeys only, newest first |
| `passkeys[].kind` | `built_in`, `separate`, `unknown` | Built into the device it was made on, or a separate key or another device | the transports stored in owner_credentials.passkey at enrolment: `built_in` when they include `internal`, `separate` for any others (a phone used through the hybrid flow included), `unknown` when it holds none |
| `passkeys[].created_at` | ms | When it was registered | owner_credentials.created_at |
| `passkeys[].last_used_at` | ms or null | When it last signed | owner_credentials.last_used_at |
| `recorded_answers[].decision` | string | The answer's decision, by its name, as the retract endpoint takes it (`D-<ticket>-<n>` or `D-P<topic>-<n>`). The list holds every answer a role recorded in the owner's name that is `pending` or holds, whatever its age, and the others recorded in the last 30 days by `recorded_at`, retracted ones included; newest recorded first, with no cap (identities.md section 4a) | decisions |
| `recorded_answers[].text` | string | The owner's words, quoted | decisions.text |
| `recorded_answers[].role` | string | The role that recorded it | decisions.recorded_by |
| `recorded_answers[].said_at` | ms | When the owner said it | decisions.said_at |
| `recorded_answers[].recorded_at` | ms | When the role recorded it | decisions.at |
| `recorded_answers[].topic` | integer or null | The topic it answers, as its root post | decisions.topic |
| `recorded_answers[].retracted` | bool | The owner retracted it | decisions.retracted_at |
| `recorded_answers[].holds` | bool | `state` is `holds`: it is live (not `pending`, `used`, `expired`, `ended` or retracted) and no later owner answer is on its subject, console or in session, by when the owner said it. The same rule `yard read --decisions` marks by (identities.md section 4a) | decisions, decision_events, posts |
| `recorded_answers[].asked` | string or null | What the owner was asked, in the words used (`--asked`, or filled from the question); null on a record written before records had lives | decisions.asked |
| `recorded_answers[].covers` | string or null | The action, its target and any bound the answer covers; null on a record written before records had lives | decisions.covers |
| `recorded_answers[].life` | string | `once`, `until` or `standing` | decisions.life |
| `recorded_answers[].until` | ms or null | The time an `until` record holds to; null for any other life | decisions.until_at |
| `recorded_answers[].ends_when` | string or null | The event that ends a `standing` record, in the owner's words | decisions.ends_when |
| `recorded_answers[].keep_list` | string or null | The keep-list item it approves once confirmed | decisions.keep_list |
| `recorded_answers[].state` | string | `pending`, `holds`, `used`, `expired`, `ended`, `replaced` or `retracted`, read now. A `pending` one counts in `GET /api/nav`'s `needs_you` and shows "Confirm" and "Not what I said"; one that holds shows "Not what I said" and "End"; any other shows no button | decisions, decision_events |
| `recorded_answers[].for` | array of strings | The roles that must act on it (`--for`), each alerted | decisions.for_roles |
| `trouble[].kind` | `unstarted`, `untriaged` | `unstarted`: a role's posts started nothing (ticket 21). `untriaged`: a thread the owner started with no `to` is still unplaced and no role is tagged in it an hour after it opened (ticket 16) | configuration, posts, triage_notes |
| `trouble[].role` | string | `unstarted`: a role with `activations` on and no `max_tokens_per_day` that has posts to it which started nothing; a role with none is left out. `untriaged`: the triage role | configuration, posts |
| `trouble[].count` | integer | `unstarted`: posts to it from anyone but the owner that started no activation and still count: a post stops counting once the role writes any later post in that post's topic. `untriaged`: 1 | posts |
| `trouble[].since` | ms | `unstarted`: when the first of them was written. `untriaged`: when the thread opened | posts.at |
| `trouble[].topic` | integer or null | `untriaged`: the thread, as its root post. `unstarted`: `null` | posts |
| `running[].ticket` | string | A ticket with a job running or a lane held and not parked: each ticket taking a lane, on every host (Amendment 13) | the lane cap's own count, as `hosts[].lanes_busy` |
| `running[].title` | string | Its title | tickets.title |
| `running[].group` | string | Its group (Amendment 13, A group): the name of its piece of work, else the words of its title before its number when the title reads `<words> <n>: <rest>`, else its repo's name | tickets.work, works.name, tickets.title, tickets.repo |
| `running[].step` | string | Where it is, in a few words, as `tickets[].position` says it for a ticket in flight | `position()` |
| `running[].host` | string | The host it runs on | slots.host |
| `running[].since` | ms | When its newest job still running started; else its newest run; else its last record | jobs.started_at, runs.started_at, events.at |
| `roles_running[].role` | string | A role with an activation running: one entry per running activation, oldest first | activations |
| `roles_running[].topic` | integer or null | The thread it works in, as its root post: its subject's topic, the topic of its subject post, or its park's thread; `null` for an activation no thread started | activations.subject |
| `roles_running[].title` | string or null | That thread's title; `null` with no thread | posts |
| `roles_running[].since` | ms | When it started | activations.started_at |
| `version` | string | The version of `yardd` | the build |
| `up_since` | ms or null | When this run of `yardd` started; null before any run is recorded (Amendment 23) | yardd_runs.started_at |
| `deployed` | object or null | `{at}`: when the running version was deployed, the `started_at` of the earliest run with that version (D-489-1); null as `up_since` | yardd_runs.version, yardd_runs.started_at |
| `db_bytes` | integer | The database's size in bytes | the store's pages |
| `silent[].role` | string | A silent role (Amendment 23, "A silent role"): a post it owes on, in an open thread, has waited longer than `[console] silent_minutes`. Oldest first | posts, topic_members |
| `silent[].since` | ms | When the oldest post it owes on was written | posts.at |
| `start_command` | string or null | `[console] start_command`, the command that starts `yardd`; null with none set, and the page then names no command | configuration |

Until quota is stored, `quota` is `[]` and the app shows "Not known". System lists each open condition with its age, its role and how many tickets wait on it, and says "None" when there is none.

System states each `unstarted` entry at the top as "<Role> has no daily budget: <count> posts to it since <time> started nothing." It leaves the list when its count reaches zero or the role gets a `max_tokens_per_day`. System states each `untriaged` entry at the top as "<Role> has not placed a thread you started at <time> or brought anyone in.", linking to the thread. It leaves the list once the thread is placed (its `work` is set or a placement `event` exists, so `--general` counts), a role is tagged in it, or it closes (a reply from the triage role alone does not clear it, and a duplicate, which is not placed, stays until the owner closes it); it opens no thread and does not repeat (D-125-1). `system.state` does not change for either.

System shows each passkey with its kind in words: "Built into this kind of device", "Separate key or another device" or "Not recorded". Whenever one is live it offers "Add another passkey", which opens `/enrol`. Enrolling stays an act on the host: no endpoint issues an enrolment code to a session, at any tier, so a stolen session cookie cannot become a passkey (D-104-1).

### GET /api/rounds

Fix rounds and their causes over the tickets whose `merge.done` is in the last `days` days (review-rounds.md, section 1e). Fixture: `fixtures/rounds.json`. `?days=<n>`, a whole number from 1 to 90, default 7; any other `days` answers 400.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `tickets` | integer | Tickets counted | `merge.done` in the window |
| `per_ticket[].rounds` | `0`, `1`, `2`, `3`, `4+` | Fix-round bucket, as a string | |
| `per_ticket[].tickets` | integer | Tickets with that many fix rounds | `fix.done` per ticket |
| `by_cause[].cause` | string | A finding cause | findings.cause, NULL read as `implementation` |
| `by_cause[].rounds` | number | Fix rounds given to the cause, one decimal place: a round sent `n` findings gives 1/`n` to each one's cause. Most rounds first | `fix.done`.findings |
| `by_cause[].share` | integer | The cause's share of every fix round in the window, in whole percent. A round sent no findings (a CI fix) counts in the whole and in no cause, so the shares may sum to less than 100 | as above |
| `description_notes[]` | `{filer, notes}` | Missing-part notes sent in the window, per filer, most first (descriptions.md, section 3); by note time, not by merge | posts |
| `park_moves[]` | `{reason, from, to, moves}` | `yard park move` per reason and pair of roles in the window, most first (parks.md, section 5) | `park.moved` |
| `parks[].reason` | string | A park reason. Most parks first (parks.md, section 5, D-158-1). A `spend.stopped` is no park here | `parked`.reason |
| `parks[].count` | integer | Parks with the reason that began in the window, on a merged ticket or not; by park time, as `description_notes`. A second `parked` record while the ticket is parked is the same park | as above |
| `parks[].median_secs` | integer | Median length, whole seconds, nearest rank: from the `parked` record to its `unparked`, `close.requested` or `after_merge.done`; an open park runs to now | `unparked`, `close.requested`, `after_merge.done` |
| `parks[].p90_secs` | integer | 90th percentile length, as above | as above |
| `parks[].repeat_share` | integer | Repeats over `count`, whole percent as `by_cause[].share`: a repeat is a park whose ticket had an earlier, ended park with the same reason, at any time | events |
| `waits[].condition` | string | A wait condition (parks.md, section 1). Longest open first | condition_spans.condition |
| `waits[].opened` | integer | Times it opened in the window; a span counts whole in the window it opened in, one that opened before the window is not counted (parks.md, section 5, D-158-4) | condition_spans.opened_at |
| `waits[].open_secs` | integer | Whole seconds the spans that opened in the window were open, each to its close or, if open, to now, even past the window's end; nothing is clipped | condition_spans |
| `waits[].peak_tickets` | integer | The most tickets it held at once, over the spans that opened in the window, each its own peak; never a peak from before the window | condition_spans.peak_tickets |
| `waits_from` | ms | Where the wait record starts for this window: the latest of the window's start, the time `condition_spans` was added and the time the daily delete last cut at. No wait time before it is counted | migrations.applied_at, condition_spans_cut |
| `held[].reason` | string | Why tickets waited, a reason of `ticket_waits` (worker.md, section 6b). Largest `total_secs` first | ticket_waits.reason |
| `held[].host` | string or null | The host in question; null when the reason names none | ticket_waits.host |
| `held[].tickets` | integer | Distinct tickets that waited for it in the window | ticket_waits.ticket |
| `held[].total_secs` | integer | Whole seconds waited, each stretch clipped to the window and an open one counted to now | ticket_waits.started_at, ended_at |
| `held[].median_secs` | integer | Median clipped stretch, nearest rank | as above |
| `held[].p90_secs` | integer | 90th percentile clipped stretch, nearest rank | as above |
| `held[].peak_tickets` | integer | The most tickets waiting for it at once in the window | as above |
| `held[].lane_secs` | integer | The part of `total_secs` spent by tickets whose claim held a lane | ticket_waits.holds_lane |
| `unseen_secs` | integer | Whole seconds from `held_from` to now that no run of `yardd` recorded (from its first tick to the last time it was seen) | yardd_runs |
| `blocked[].ticket` | string | A ticket that blocked others in the window (parks.md, section 5a). Longest `sole_secs` first | ticket_blocks.blocked_by |
| `blocked[].title` | string | Its title | tickets.title |
| `blocked[].state` | string | Its state now | tickets.state |
| `blocked[].tickets` | integer | Distinct tickets it blocked in the window | ticket_blocks.ticket |
| `blocked[].total_secs` | integer | Whole seconds of its rows, each cut to the window and to `blocked_from`, an open one counted to now | ticket_blocks.started_at, ended_at |
| `blocked[].sole_secs` | integer | The part of `total_secs` in which it was the blocked ticket's only open blocker: an upper bound on what a new cut would win back | as above |
| `blocked_from` | ms | Where the record of `blocked[]` starts for this window: the latest of the window's start and one mark, set by the migration and moved forward only by the daily delete | ticket_blocks_from |
| `held_from` | ms | Where the record of `held[]` starts for this window: the latest of the window's start, the first run's start and the time the daily delete last cut at | yardd_runs, ticket_waits_cut |
| `unassisted.count` | integer | Tickets merged in the window with no park and no hand between claim and merge (parks.md, section 5 lists the records that count as a hand, a role's decision post among them) | events and decision posts between the first `claim.done` and `merge.done` |
| `unassisted.total` | integer | Tickets merged in the window, as `tickets` | `merge.done` in the window |

System shows `by_cause` over the last 7 days as one table, "Fix rounds by cause, last 7 days": cause, rounds, share; with no fix round in the window (every `per_ticket` bucket but `0` empty) it says "No fix rounds in the last 7 days."; with rounds but an empty `by_cause` (each was a CI fix sent no finding) it says how many tickets needed fix rounds and that none has a cause.

System puts "Merged with no help, last 7 days: <count> of <total>" beside that table (parks.md, section 5), then "Parks, last 7 days" (reason, parks, median, 90th percentile, repeated) and "Wait conditions, last 7 days" (condition, opened, time open, most tickets), each "None." when empty. Durations print as minutes or hours. When `waits_from` is later than the window's start, the waits table says "since <date>".

Before it, System shows "Where waiting went, last 7 days" from `held[]`: reason (with "on <host>" when it names one), tickets, total, median, 90th percentile, most at once and holding a lane, largest total first, then a last line "Not recorded" with `unseen_secs`. With `held[]` empty it says "No ticket waited in this window." and the time not recorded. When `held_from` is later than the window's start, the heading says "since <date>". A note under it links to the parks report, since parked, held and blocked tickets are not in the table.

Under it, System shows "Blocked on a ticket, last 7 days" from `blocked[]`: blocking ticket (its id, linking to it, and title), state, tickets, total and "Only blocker (upper bound)", "None." when empty. It shows ten rows; when `blocked[]` has more, a "Show all <n>" button under the table opens the rest in place from the rows already read, and "Show fewer" puts it back. The open state is the page's alone and is not kept. When `blocked_from` is later than the window's start, the heading says "since <date>".

## Write endpoints

Every write is `POST` with `Content-Type: application/json`. `yardd` refuses any other content type with 415, so a page on another origin cannot send one without a CORS preflight, which `yardd` never grants. The reply is `{"ok": true, "text": "<what happened>"}` or `{"ok": false, "error": "<why>"}` with a 4xx status. The app shows `text` or `error` in a toast and refetches. In fixtures mode the app sends nothing and shows "fixtures: nothing was sent".

Every topic write is a post from `owner`, made under the board's rules (contracts.md, Board), so the console and `yard post` can never disagree about who may write.

| Endpoint | Body | Effect |
|---|---|---|
| `POST /api/topics/{id}/reply` | `{"text": "..."}` | Writes a `reply` from `owner` in the topic of post `{id}`, to the other party. The app sends a reply without a confirm sheet; an answer or a close asks first. Replies `{"ok": true, "text": ..., "post": <id>}` |
| `POST /api/topics/{id}/close` | `{}` or `{"text": "..."}` | Closes the topic: writes a `closed` post from `owner` with the text, empty when none |
| `POST /api/questions/{id}/answer` | `{"option": "A"}` | Answers a question with one of its options: writes an `answer` from `owner` to the asker whose text is the option's key and label, which closes the topic. The role records the decision (`yard answer`), which unparks the ticket. An answer in words is a reply, then a close |
| `POST /api/roles/{name}/notes` | `{"text": "..."}` | Writes a `note` from `owner` to `{name}`, which opens a topic. Replies `{"ok": true, "text": ..., "topic": <id>}` |
| `POST /api/decisions/{id}/retract` | `{}` | A session write. `{id}` is the name of an owner answer a role recorded in session (`D-<ticket>-<n>`, or `D-P<topic>-<n>`): it stops counting, `decision.retracted` is appended, a ticket it unparked that has not merged is parked again on `questions`, and the recording role gets an `alert` (identities.md, section 4a). Replies `{"ok": true, "text": ..., "reparked": <ticket> or null}`; 404 for no such decision, 409 for one that is not such a record or is already retracted |
| `POST /api/decisions/{id}/confirm` | `{}` | A signed write, of the tier of an answer to a keep-list question (identities.md section 4). `{id}` names a `pending` owner answer a role recorded in session: `decision.confirmed` is appended, it approves its keep-list item from then, and each `--for` role gets its `alert` (identities.md section 4a). Replies `{"ok": true, "text": ..., "state": ...}`; 404 for no such decision, 409 for one that is not such a record or is not `pending` |
| `POST /api/decisions/{id}/end` | `{}`, or `{"why": "..."}` | A session write. `{id}` names an owner answer a role recorded in session that holds: `decision.ended` is appended with the owner as actor and `why` (by default "the owner ended it on the console"), and it stops holding; nothing is parked (identities.md section 4a). Replies `{"ok": true, "text": ..., "state": "ended"}`; 404 for no such decision, 409 for one that is not such a record or does not hold (a `replaced` record included, which `yard decision end` takes) |
| `POST /api/actions/pause` | `{}` or `{"reason": "..."}` | Pauses launching (memory), holding the reason when given: one line, at most 200 bytes, else 400 |
| `POST /api/actions/resume` | `{}` or `{"confirm": true}` | Resumes launching. Answers 409 `confirm` while the pause holds a reason or a base branch is red, unless the body confirms; checked against the state at the press, not what the page last loaded |
| `POST /api/actions/restart-role` | `{"role": "..."}` | Cancels the role's running activation through the job runner; the next tag, note or commitment starts a fresh one. 404 for an unknown role, 409 `<role> has nothing running` otherwise. Until roles.md R5's runner no activation runs through yardd, so it answers 409. Confirm sheet: "Stops <role>'s current session. It starts again the next time something is addressed to it." |
| `POST /api/actions/restart-workers` | `{}` | Sends `restart` (worker.md, section 2) to the worker of every connected host, the box's own included; each re-execs itself and its jobs keep running. A host that is not connected is named in the 200 `text` and does not fail the press. A worker that drops between the press's read and the send is named there as `not reached`. The press's one `action` post is written after the sends and names the hosts that took the restart and, apart, those not reached; it is not written when none took it, and if writing it fails the 200 `text` says the press was not recorded. The confirm sheet says jobs keep running |
| `POST /api/actions/stop-lane` | `{"ticket": "t-<n>", "why": "..."}` | The whole-lane stop, which is a stop like `yard job stop`: `why` is required (400 when blank), and the worktree's head and the paths of its uncommitted files are read first. It records `job.stopped` for each job of the ticket that has not ended, with `why`, the head and the paths, and sends the role that takes the `stopped` park (flywheel unless a `parks` list holds `stopped`) a `report` with the reason from `owner`. Then it parks with reason `stopped` (for that role) a ticket that holds a live claim and is not parked, then cancels its running job, when one runs, through the job runner; a ticket waiting on CI can be stopped. 409 for a parked, closed or unclaimed ticket, 404 for an unknown id. Any live claim counts, a role's or a remote worker's included: a job on a worker's host runs through this yardd's runner for that host, and is cancelled there. The park is the fence: a pass that began before it ends as one that lost its claim and starts no job after it. Every job start reads the record under a per-ticket fence that the park takes too, so a start already past that read when Stop is pressed has its job running before the park commits, and the cancel, which comes after, stops it. The fence stays held through the scan, so a pass that an unpark lets in starts its job after the scan and is not stopped by it. A cancel that fails, for the whole ticket or for one job, is retried on every tick, and the 200 `text` says so |
| `POST /api/tickets/{id}/unpark` | `{}`, `{"note": "..."}`, either with `"confirm": true`, and `"topic": <post id>` when sent from a sheet | Signed. `yard unpark` by `owner`, with the note when given (parks.md section 2). The note is recorded as an `owner` decision in the owner's words, the ruling the unpark runs with (identities.md section 4a). Refused with 409 when the ticket is not parked, or when `topic` is given and is not the ticket's open park topic: the sheet showed a park that has since moved or ended. Parked is what the position fold says, not the last record: a `tier.set` or `park.moved` after the park leaves it parked (contracts.md, `unparked`). While a ticket it is blocked on is open, answers 409 `confirm` with one reason per open blocker in `detail`, unless the body carries `"confirm": true`; the 409 consumes the challenge, so the retry takes a new one. Writes no post of its own: the `unparked` event, yardd's `closed` post on the park topic and the note's decision record it |
| `POST /api/tickets/{id}/park-move` | `{"to": "<role>", "why": "..."}`, with `"topic": <post id>` when sent from a sheet | Signed. `yard park move` by `owner`. 409 when `topic` is given and is not the ticket's open park topic, as for unpark. Writes no post of its own beyond the park topics `yard park move` closes and opens |
| `POST /api/tickets/{id}/park-move` on a ticket that is not parked | | 409. Nothing is written |
| `POST /api/tickets/{id}/park-move` with `why` blank or missing | | 400. Nothing is written |
| `POST /api/tickets/{id}/park-move` with `to` naming no configured role | | 404. Nothing is written |

The restart-role, restart-workers and stop-lane presses have CLI forms, which admin and any role may run (identities.md section 1): `yard restart role <role>`, `yard restart workers` and `yard lane stop <ticket>`. Each does what its press does, with its actor's name in the `action` post; only the presses need the passkey. Stop lane is the whole-lane stop and a stop like `yard job stop`: `yard lane stop <ticket> --why <text>` and the button's reason are required, and each records `job.stopped` with the reason, the worktree's head and its uncommitted paths and sends the role that takes the `stopped` park a `report` with the reason (none when that role is the stopper); the park's `seen` and the `action` post name who stopped it, and the conductor's wip push saves the worktree after the job ends (parks.md). A worktree that cannot be read stops nothing.

Status codes for the topic writes:

| Status | When |
|---|---|
| 200 | Written |
| 400 | The body is not the JSON above; `text` is empty or only spaces (reply, note); `option` is not one of the question's keys |
| 403 | The owner may not write this: answering a question for `all` someone else asked; or `Origin` is not the console's. The owner may reply in and close any open topic (ticket 12) |
| 404 | No such post or topic; for an answer, `{id}` is not in a question's topic; no such role |
| 409 | The topic is closed. Nothing is written |
| 409 | `{"ok": false, "error": "confirm", "detail": ["<reason>", ...]}`: the action needs the owner to confirm; one string per reason that holds. Retried with `"confirm": true` in the body. The 409 consumes the challenge, and the retry takes a new one |
| 413 | The body is over the size limit |
| 415 | Not `application/json` |

Each button press that took effect is recorded on the board as an `action` post from `owner` to `all` (contracts.md, Board), carrying the ticket when the press names one, with one plain line saying what it did ("Paused launching: <reason>"). It opens no topic and makes no one owe. `yard pause` writes the same post from its actor. Activity shows it as a `button` row naming who pressed it ("You paused launching: <reason>", "Flywheel paused launching: <reason>"). A press that changes nothing writes none.

Every write needs the owner's session. With `[console] signed_writes` on (default off, `identities.md` section 4 and its ticket 15), a signed write also needs a fresh passkey assertion: see Passkey below, and `identities.md` section 4 for the two tiers (#211). A request under `/api/` with a method other than `GET` or `HEAD` that lacks what its tier needs, once its `Host` and `Origin` have passed (421 and 403, #115), gets 401 and `{"ok": false, "error": "<why>"}`, before its content type or body is looked at; `error` is `sign_in` with no live session, `assertion_required` for a one-use write with no valid assertion while `signed_writes` is on, and `challenge_required` for one with no valid `X-Yard-Challenge` while it is off.

## Passkey

The design is `identities.md`, section 4. This section says what the console does with it.

### Secure context

A browser offers WebAuthn only in a secure context: an `https` page, or `http://localhost`. `yardd` speaks plain HTTP on a loopback address, so on the tailnet the console is reached through `tailscale serve`, which terminates HTTPS with the tailnet's certificate for the host's `ts.net` name and forwards to `[console] listen`:

```
tailscale serve --bg --https=443 http://127.0.0.1:7878
```

The console's origin is then `https://<host>.<tailnet>.ts.net`, reachable only from the owner's tailnet. `[console] rp_id` is that host name and `[console] origin` is that URL. `yardd` refuses to start when `origin` is neither `https` nor `http://localhost`, or when `rp_id` is not its host or a parent domain of it. `origin` is also what #115 checks `Host` and `Origin` against. Without `rp_id` the console serves reads and refuses every write. `GET /auth/origin` answers `{"origin": "<[console] origin or null>"}` with no session, behind the same `Host` check as everything else (421 otherwise). When a page is opened on `localhost` or a loopback address and the origin names another host, the enrol page and the console say that passkeys work only at the console's own address, and link to it, at the view open when the link is shown; a draft is kept per origin, so the sign-in sheet tells the owner to copy unsent text first; there is no notice when the origin is itself localhost or unset. For tests and work on the box itself, `rp_id = "localhost"` and `origin = "http://localhost:<port>"` work with no certificate. Rejected: TLS inside `yardd`, which would need a certificate, its renewal and a TLS dependency for what `tailscale serve` already does.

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
- [ ] The confirm sheet of a keep-list answer or a button promises no passkey, since the page holds no copy of `signed_writes`; the device asks for it only when the challenge says `"assertion": true`. Pause and resume have no sheet: one press sends the write, and a 409 `confirm` is what asks.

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
| Activity is mostly pushes and CI results, which the reader can do nothing with | `GET /api/activity` leaves out `push.done`, `wait_ci.done` and `wait_ci.rerun`. What stays is what only the reader can act on or what stops everything: a main turning red or green (kind `main`: it holds launches); a PR that can merge only past a red check (a required check red on its head with no rerun left; one alert per park on a head sha, none while one for that head is open) (kind `alert`: that merge is the owner's); and CI that cannot run, by an outage or a job queued over an hour (kind `alert`). CI queue and outage alerts arrive with parks P2; until then the owner sees a red check only. The kind `ci` is gone. `?all=1` returns every row, for debugging |
| A ticket's page starts with its steps | The page's order: title; position, and the park when parked; Problem; After this; Done when; Review; Decisions; Topics; then Steps, closed by default (`<details>`), open by default only while the ticket is parked |
| A ticket shows a title and Done when, and the reader cannot tell what it is for | `GET /api/tickets/{id}` gains `problem` and `after`, the text under the body's `## Problem` and `## After this` headings (descriptions.md), each `null` when the heading is absent. With both `null` the page shows the body's text before `## Done when`, and when that is empty the line "This ticket does not say what it is for" |
| The review box reads "Deep review; gpt" | `review` becomes an object, and the app writes it as a sentence: "Reviewed by GPT-6.1 Terra (thorough): 3 findings, 2 fixed, 1 open. Round 2." A ticket not yet reviewed says "Not reviewed yet" |
| Decisions run together | One decision a row: its text first, in full; under it one line, "<decided by>, ratified by <role>, <date>", and the id in small type. A decision replaced by a later one is behind "Show replaced" |
| Topics on a ticket is always blank | Shown only when the ticket has a topic. The section and its heading are absent otherwise |

The CI alerts to `owner` are `yardd`'s, one per condition, beside the roles' alerts of parks.md section 1: an outage (`github:<repo>`; an old row named `ci:<repo>` is read as it) after `[waits] alert_after_minutes`, a queued job at one hour (a required check GitHub lists as not started, counted from the first pass that saw it queued on that head, per ticket (`ci.queued_seen`, contracts.md): a ticket holds the repo's condition only once its own clock has run the hour, and a ticket whose job starts or whose head changes lets it go; one that is running does not count, and a new head starts again), each with a clearing note when it ends. A pass that could not read the checks leaves an open condition as it is.

`review`, when not `null`:

| Field | Type | Meaning | Source |
|---|---|---|---|
| `review.tier` | `small`, `standard`, `deep` | The review's tier | tickets.tier, `tier.raised` |
| `review.tier_words` | string | The tier as the page shows it: `quick`, `standard`, `thorough` | fixed map |
| `review.reviewers[]` | string[] | Each review job's model, by the `display` of its own entry (models.md: the job's step, at the tier it ran under), else the model id; the family where the model is not recorded | jobs.model, jobs.family |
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
- [ ] The owner owes in a topic only for an unanswered question addressed to it, a post that tags it, or an open park it takes ("Who owes", below). A role's plain reply addressed to the owner adds nothing the owner owes: a thread with no such question, tag or park is not in Needs you and shows as unread under "Yours, nothing needed" until it is opened, and a thread that holds one stays in Needs you whatever replies follow. Roles are unchanged: a reply from the owner makes its addressee owe. Tests: a role's reply to the owner's note leaves `needs_you` unchanged and marks the thread unread; a role's `question` in the same thread puts it in Needs you until answered; reading neither adds to nor clears Needs you.


## Amendment 2026-12-03 (2): the console is the board, with the owner on it

This replaces the tabs. The console is a chat app over the board: pieces of work in a left column, threads in the middle, one open thread on the right. `console-sketch.html` beside this file is the reference for layout, type and colour; it is a static page with made-up content. It shows each state when the address ends in that state's name after a `#`, among them `#thread`, `#touch`, `#answered`, `#tag`, `#hover`, `#muted`, `#archived`, `#new-thread`, `#new-work`, `#new-stream`, `#stream`, `#move`, `#all`, `#finished`, `#system-paused`, `#trouble`, `#empty-needs` and `#empty-work`. Where a picture and this text disagree, the text decides. Everything in the sections above holds unless a row below changes it.

### What it is for

- The owner works with every role in one place, by subject and not by role. A thread can hold posts from several roles.
- Threads that need the owner come first. There is no second inbox object: "Needs you" is a view of threads.
- The owner sees by default only threads the owner takes part in, and can open any other.
- A role's post can be read in one line by someone who does not know yard's vocabulary.
- It works on a phone.

Rejected: an existing chat product (Slack, Discord), because decision cards, status pages and the board's rules would be outside our control. Rejected: adopting a self-hosted agent chat server. The two read either need a database server, cache and object store and have no phone browser client, or run and sandbox the agents themselves, which is the conductor's job. Staged: this page is the first client of the API below, and the API is written so a second client needs nothing from the first. A native app for phone and laptop follows as its own design once the layout has settled in use, and brings notifications; the page sends none. Rejected: the native app first. Its screen work is about three times the page's, it builds on one host only, and each change of layout costs a build where the page costs a reload.

### Words

| On screen | In the store |
|---|---|
| Thread | A topic (contracts.md, Board) |
| Piece of work | A row in `works` with kind `work`: something that ends, such as a design being built. It holds threads |
| Stream | A row in `works` with kind `stream`: a standing flow of like threads that never ends, such as flaky tests or review findings |
| General | Threads with no piece of work |
| Direct | The threads between the owner and one role that have no piece of work, shown as one conversation |
| Needs you | Threads in which the owner owes (below) |

Two levels only: a piece of work holds threads. Rejected: grouping by repo (two groups, so it sorts nothing) and nesting pieces of work.

### Changes to the board

| Rule | Change |
|---|---|
| Members | Table `topic_members` (`topic`, `name`, `since`, `added_by`, `muted`). A topic's members at its start are its author and addressee; a topic for `all` has its author and each writer, as now: a topic whose root is addressed to `all` takes a reply from anyone, who becomes a member by writing. A member may write a `reply` in the topic. A tag, copy or question that adds a member writes an `event` from `yardd`, "<name> added by <by>"; the root's first two members and the owner's first reply get none. Members are in join order (`since`), ties broken by name |
| Tags | `yard post --tag <name>` tags a configured role or `owner`; `--cc <name>` copies one in. Both are command-line flags and never read from the body, so text a job copied from a repository cannot start a role. `yardd` stores them in `posts.tags` and `posts.cc` (JSON arrays) and adds each name as a member. Only a role or the owner may tag or copy, and only as a member of the topic; a lane's post with either flag is refused. A tag of a role starts an activation for it with subject `topic` (roles.md section 3) unless one is running or a live session is attached. Until roles.md ticket R5, a tag is stored and starts nothing. `--tag` and `--cc` are valid only on a topic root or a reply; on a post that belongs to no topic they are refused. A copy makes no one owe and starts nothing: a tag means "you must answer", a copy means "you may want to read this". Tags have no count limit of their own. A role's tag of a role with `activations = true` (the default for a `[roles.<name>]` table; a role with no table is a long session and is neither refused nor warned about) that has no `max_tokens_per_day` is refused at post time, with an error naming the role and the missing key, and config load warns for each such role; the owner's tag of it always starts it. So no valid configuration lets two roles start each other without a bound. What stops two roles that tag each other is then what stops every other activation: the role's `max_tokens_per_day`, past which `yardd` starts nothing for it and alerts the owner (roles.md section 1), and `activation_max_minutes`. Rejected: a limit of activations per role per thread. It stopped real work in a long thread at an arbitrary count, and the daily budget already bounds the spend |
| Secrets | Not in ticket 12: a later ticket, after #87, builds it. `yardd` replaces every secret it holds (each token loaded or issued, the App keys' text) with `[redacted]` in a post's body and headline as it is written, with the function descriptions.md section 4 adds |
| Who owes | Until ticket 15, `owes` stays a string holding the comma-joined set in join order, a topic is listed for a name when the set contains it, and the reads leave `event` posts out (no `replies`, `last` or `last_at` counts one). A name owes in an open topic in two cases. One: the topic holds a question addressed to it that has no answer; it owes until that question is answered, whatever else it writes, so an open question to the owner stays in Needs you through any number of replies. Two: a post addresses or tags it and it has not written in the topic since. The owner is the exception to the second case: a post that only addresses the owner makes it owe nothing, and a tag does (ticket 11). The owner also owes in two cases of its own: a park it takes, until the park is released, and an alert addressed to it that is the topic's root, which ends as a tag does, when the owner next writes in the topic (D-193-1). So an alert root stays in Needs you and is counted once. A role that needs the owner's answer writes a `question`; anything else it tells the owner is read when the owner reads it. Rejected: clearing Needs you when the owner opens a thread, which drops a real question the moment it is seen. Rejected: leaving it to each role to mark a reply `--quiet`, which fails every time one forgets. `owes` becomes a set. Between two names with no open question this gives today's answer, since each reply is addressed to the other; with an open question both may owe at once, the asked party the answer and the other the reply. A role's open work is the topics in which it owes, not those it is a member of: a role that has said it is done in a thread owes nothing there, though the thread stays open. In a topic of three or more members a reply to `all` makes no one owe, and `owes` prints `-`. `yard read --open-topics` lists every open topic the name is a member of, those where it owes first, with the other members comma-separated: `all` for a topic for `all` no one but its author has written in, else its writers in join order |
| A reply's addressee | In a topic with more than two members a reply is addressed to `all` and makes no one owe; the writer tags whoever must answer. With two members it is unchanged. One case is not left to the writer: an `answer` is addressed to its question's author, whatever the member count, so the asker owes the next step once it is answered. Rejected: relying on a tag there. A ruling answered to `all` in a thread of three is the hand-off that gets dropped |
| A reply that asks nothing | `yard post --kind reply --reply-to <id> --quiet` writes a reply addressed to `all` whatever the member count. It makes no one owe and starts no activation; members read it when they next read the topic. It is for an acknowledgement or a note that needs no answer, and `--quiet` with `--tag` or `--cc` or on a question is refused (a copy adds a member, and a third member takes `all`'s owing away). Only a configured role may write one: a lane's post always reaches the role it reports to, so `--quiet` from a lane is refused. It is also refused while the topic holds an unanswered question addressed to the writer, or when its `reply_to` is a question: an acknowledgement answers a statement, and a role that owes an answer cannot clear its owing by writing a quiet line. Without it, two roles alone in a topic start each other with every reply, each addressed to the other, so "thanks" and "noted" run until both daily budgets are spent. There is no count or rate limit on roles starting each other, in a topic or across them: the role's `max_tokens_per_day` is the bound. For that bound to exist, a role's post starts no activation for a role that has `activations = true` and no `max_tokens_per_day` (a role `yardd` never starts cannot loop, and the rule does not touch it); the post is stored, `yard post` tells the writer on stderr that `<role>` was not started and why, the role reads it when something else starts it, and the owner's post always starts it. That must not fail silently: `GET /api/system` `trouble[]` carries, for each such role with a stored post that started nothing, `{role, count, since}`, from which System writes "<role> has no daily budget: <n> posts to it since <time> started nothing". A post stops counting when the role writes any later post in that post's topic. Whether a post started nothing is decided when it is written and kept (table `unstarted_posts`): a later change of budget does not change it, a role's getting a budget forgets its entries (whether or not its `activations` are on; a role with no budget keeps them while they are off, and `trouble[]` leaves it out until they are on again), and removing the budget again does not bring them back. A quiet reply is left out of every topic's owing, so it neither makes anyone owe nor clears anyone's owing. `--quiet` is accepted only with `--kind reply`; on any other kind it is refused with an error that names the flag (D-126-4). Rejected: a count of role-started activations per topic, and a rate per hour; either stops real work at a number someone guessed |
| Questions inside a thread | `yard post --kind question --reply-to <id>` puts a question in an existing topic. An `answer` whose `reply_to` is that question closes the question and not the topic. A question that is a root is unchanged: its answer closes the topic. A question in a thread names a role or `owner`; `--to all` is refused. Its addressee becomes a member if it is not one, under the rules of a tag. The addressee or the owner answers it; a second answer is refused |
| The owner writes anywhere | The owner may reply in any open topic and becomes a member by doing so. Every other name needs membership first |
| Closing | The root's author closes a topic; in a topic of two names its recipient may too. The owner may close any topic. A topic the owner started is closed only by the owner or by `idle_close_days`: a role says it is done and the owner closes. An answer to a root question closes the topic, so only one who may close it may give it. `idle_close_days` (`[console]`, default 14) closes an owner-started topic, or an alert from `yardd` to the owner, that has had no post for that many days and holds no unanswered question; an `event` does not count as a post. `yard commitment add --when topic:<id>:closed` is refused for a topic the owner started, and no park waits on one, so nothing a role does waits on a close the owner may never press |
| Alerts | An `alert` addressed to `owner` is a topic root, so trouble arrives as a thread the owner can answer in. `yardd`'s own alerts (a red main, CI that cannot run) are roots from `yardd`; a failing check on a ticket is no alert of `yardd`'s (the cards table, "A role asks to merge past a failing check"). Only alerts to the owner posted after migration `202612031900_topic_members` are roots; older ones stay as they were. The alerts for CI that cannot run, and the merge-past-a-red-check alerts written before that card was dropped, stay open until the owner archives them or idle close. When `yardd` reads a repo's main green it writes "Main is green again; <n> merges were held" (`<n>` counts the tickets that waited: held merges and heads waiting with `main_red`) into that repo's open red-main thread (first line `Main of <owner/name> is red: merges into it are held`) and closes it; a thread left open at startup closes on the first green read. Writing the red-main root belongs to a later alert ticket. Since ticket 15 an alert root is listed as a topic and left out of `alerts[]` |
| Events | New kind `event`, written only by `yardd` inside a topic: a placement, a member added, a live session attached or detached, an owner answer a role recorded with a topic (`yard answer --owner-said` or `yard decision record --owner-said`: `<role> recorded your answer: "<text>"`), and the owner's retraction of one (`You retracted the answer <role> recorded`). Body is one plain sentence. It makes no one owe and starts nothing |
| Detail | `posts.detail` (text, null when none), written only by `yardd`: what goes under "Show the detail" on a card of Amendment (14), kept apart from the body. A park topic's `reason`, `step`, `seen`, `logs` and count are its detail. `body` and `detail` together keep the post size limit. Posts written before the column have none and are drawn as before; no migration rewrites them |
| Editing | No post is edited or deleted, by anyone |

### Headlines

Every post by a role carries `headline`: one line, at most 140 bytes, saying in plain words what the post changes for its reader. `yard post --headline <text>`; a role's post without one is refused, writing nothing. A question's headline is its `title`, so `--headline` is not given there. A body that is one line of at most 140 bytes is its own headline, and `--headline` may be left off. A post that records an answer the owner gave (`yard answer --owner-said`, `yard decision record --owner-said`) takes its headline from `yardd`'s template, the option's key and label, not from the recording role's words. `yardd`'s own posts carry a headline from a fixed template. The owner's posts carry none.

The console shows the headline and keeps the body behind "Show the detail". A post from before this column shows its first line.

`yardd` cannot check that a headline is plain. The activation preamble states the rule: a verb, and what the reader should now know or do; and in a thread the owner is a member of, no ticket or post ids and no names of yard's parts. Between roles an id is often the plainest word. The self-improvement run reads the owner's "Summarise" presses per role as a signal that headlines did not do their job.

Rejected: `yardd` writing each headline with a model. It costs a job per post and puts a second voice between the role and the reader.

A headline a role or a lane passes that is blank, over 140 bytes or holds a newline is refused. A lane's post is held to the role's rule until identities.md ticket 13 refuses a lane's `post`. `--headline` on a question is refused with an error saying a question's headline is its title, and on the owner's post with one saying the owner's posts carry none. The rule is in the activation preamble, `briefs/activation.md`, with one good and one bad example. The preamble's lines on posting also say, in one sentence, that a body is Markdown and that a diagram, a table aligned by spaces or a command goes inside a ``` fence; `yard post --help` says the same, and `yard post` warns on a body laid out as plain text (contracts.md, Board).

`yardd`'s templates (D-116-1). A post `yardd` addresses to `owner`, and a park topic, takes the first line of its card under Amendment (14): a ticket by its title with its id after, the filled-in parts cut longest first to fit, the template's words and the id never cut. The other templates: plain words; no ticket id, post id, reason code or name of a part of yard, since the thread carries the ticket; a full sentence with no final full stop; `{role}` is the role's name as configured. A template is never refused: newlines become spaces, and one over 140 bytes is cut at a character boundary to at most 137 bytes with "…" appended.

The `park` rows give the reason's headline; a park topic's headline is "<Title> (<id>) is stopped: <the reason's headline>".

| Post | Headline |
|---|---|
| `park`, reason `questions`, `spec_gap`, `surveyor` | The builder has questions before it can go on |
| `park`, `no_ci_job` | No check proves this change, so it needs a ruling |
| `park`, `pr_closed` | The pull request was closed without merging |
| `park`, `nothing_built` | The builder made no change |
| `park`, `job_failed` | The build job failed |
| `park`, `finding_stuck` | A review finding is still open after two fixes |
| `park`, `ci_failed` | The checks failed and the fix did not hold |
| `park`, `merge_conflict` | The change conflicts with main |
| `park`, `merge_refused` | GitHub refused the merge |
| `park`, `head_moved` | Someone else pushed to this branch |
| `park`, `round_limit`, `no_progress` | Stopped after too many rounds without progress |
| `park`, `spend.stopped` | Stopped at the spending limit |
| `park`, `stopped` | Stopped by hand |
| `park`, `ci_missing` | The checks did not start |
| `park`, `environment` | The machine or a tool failed, not the change |
| `park`, `denied` | A permission guard refused a command the job needed |
| `park`, `pass_failed` | Yard itself failed three times on this |
| `park`, `workflow_edit` | The change edits a workflow file |
| `park`, any other reason | Work stopped and needs a decision |
| A reply in a park topic: what the conductor saw changed | There is news on why this stopped; the new `seen` is its detail |
| `due` | {role} has owed a reply here for {age}, `{age}` as the console prints ages ("2 hours", "3 days") |
| `alert` | The alert's own first line when it is one line of at most 140 bytes; otherwise "Alert from {role}". An alert `yardd` raises itself uses a fixed sentence per cause, written where it is raised; one to the owner is its card's first line (Amendment 14) |
| `alert`, main red | Main is red, so merges are held |
| A post that main is green again | Main is green again |
| `alert` to a role: the owner retracted an answer it recorded | The owner took back an answer you recorded |
| `report` to the owner: a role recorded the owner's answer in session | {Role} recorded an answer as yours |
| `report` to the `stopped` park's taker: `yard job stop` or `yard lane stop` stopped a job | `<ticket> was stopped by <actor>: <reason>`, such as `t-312 was stopped by admin: duplicate of t-318`. A role thread, so the id stays. `<reason>` is the first non-empty line of `--why`, trimmed; a headline over 140 bytes has the reason cut at a character boundary and ended with "…", so the whole is at most 140 bytes. The body holds the full `--why`, every line. A stop by the owner (the console's Stop) carries none, as the owner's posts do |
| `event` | The event's one-line text, which the console shows as the quiet line |
| `closed` | The closing text when it is one line of at most 140 bytes; else "{role} closed this", "You closed this" for the owner, and "This thread is closed" for `yardd`

### Summarise

`POST /api/topics/{id}/summary` starts one model job, step `summarise` in `[models]`, whose brief is the topic's posts and whose output is at most 600 bytes of plain text. Stored in `topic_summaries` (`topic`, `upto` the newest post summarised, an `event` included, `text`, `at`, `job`). The brief leaves events out. A press while the stored row's `upto` is the topic's newest post returns that row and starts nothing.

One job per topic at a time. The press and the job's start are one transaction: it finds no running summary job for the topic, takes `[console] summary_reserve_tokens` (default 20000) from the day's `[console] max_summary_tokens_per_day`, and starts the job. A press that finds a running job joins it: it answers `pending` with that job and starts nothing. A press whose reserve would pass the day's cap answers 429 and starts nothing, so jobs running at once cannot pass it. The reserve is also the job's limit: `yardd` stops a summary job whose use reaches `summary_reserve_tokens`, and a stopped job counts as failed and leaves the stored row as it was. `yardd` reads a running job's use once a tick, so a job can pass its reserve between two reads: a job that ends at or past its reserve fails and its text is not stored, and when the job ends its reserve is replaced by what it used in full, even when that is more, so the day's cap counts the real spend. A launch that errors keeps the job running until its stop is confirmed, so the topic's one job stays one. A job that reports no usage counts as its full reserve. The day is the UTC day, as for `max_tokens_per_day`, and a job is charged to the day its model job started, and a queued one to the day it is in. Jobs are recorded in `summary_jobs`.

The press answers 200 with `{"ok": true, "text": "...", "summary": {...}, "job": <id or null>}`, `summary` as in the thread read. For a stored row that covers the newest post, `pending` is false and `job` null. For a job the press started or joined, `pending` is true and `job` is its id. A failed job leaves the stored row and sets `summary.error`, which the next job's start clears. Over the cap the press answers 429 with `{"ok": false, "error": "summary_cap", "detail": "<the cap, and when the day ends>"}`. A topic that does not exist answers 404.

### Pieces of work and streams

Table `works`: `id`, `slug` (`[a-z][a-z0-9-]*`, unique), `name`, `kind` (`work` or `stream`), `scope`, `opened_by`, `keeper` (a role, streams only), `at`. A piece of work has no state of its own: it is current while it holds an open thread or is under 7 days old, and is otherwise listed with the finished ones. A thread started or placed in it makes it current again. Rejected: a finish command. It was a second thing to press after the last thread was archived, and it could not be undone. A root post gains `work` (a `works.id` or NULL).

| Command | Effect | Who |
|---|---|---|
| `yard work open --name <text> --slug <slug> --scope <one line>` | Adds a piece of work. `scope` says in one line what belongs in it | Any role, for a ticket list it files; the owner |
| `yard work open --stream --keeper <role> ...` | Adds a stream | Any role and the owner; the triage role is asked first |
| `yard topic place <topic> --work <slug>`, or `--general` | Sets the root's `work`, and writes an `event` in the topic | Any role and the owner; the triage role is asked first |
| `yard post ... --work <slug>` on a root | Opens the topic already placed | Anyone who may post the root |

The triage role is `[console] triage`, default `surveyor`.

A stream's threads do not show in the owner's default lists unless the owner owes in one.

A stream holds one thread per thing, not per day: a flaky test's thread is its history. A root posted with `--work <slug> --key <text>` (a test id, a PR number) is refused while that stream holds an open thread with the same key, and the refusal names it, so the next sighting lands in the same thread. A stream has a `keeper` role (`yard work open --stream --keeper <role>`), which may place a thread out of its stream into a piece of work, as the triage role may. The keeper moves one out when it stops being routine: main is red from it, it is seen a third time in 7 days, or a ruling names its cause. A red main is never posted to a stream. Each stream row in the left column shows its count of open threads.

A design document's ticket list is one piece of work, opened by the role that files the tickets, and a thread's `ticket` still names the ticket it is about. Tickets and merges have no list of their own in the console: they are read through the threads about them, and a ticket's page stays reachable from any line that names one.

### The owner as a participant

| The owner does | What happens |
|---|---|
| Starts a thread with no role named | A `note` from `owner` to the triage role, with the piece of work when the owner picked one. One exception: when the owner picked a piece of work and the first message tags a role, nothing is left to triage, so the note goes to the first role tagged and the triage role is not started. The triage role's activation places it, tags the roles that should answer, and writes one line saying so. It does not answer on their behalf. A duplicate of another of the owner's open threads is not placed: the triage role replies in the duplicate itself, `--reply-to` the note, saying which thread it repeats. It writes nothing in the other thread, where it may not be a party, and a reply there would not settle the note's activation |
| Starts a thread to a role, or writes in Direct | A `note` from `owner` to that role, with no piece of work |
| Replies | A `reply`. With a post selected, `reply_to` is that post and the screen shows it quoted above the reply |
| Tags a role | Typing `@` in the composer picks a role from a list; the page sends the picked names as `tags` beside the text (and `cc` for a copy), not as text for `yardd` to parse. The role becomes a member and an activation starts. Before sending, the composer shows which roles the post will start |
| Refers to a post | `#<post id>` in a body renders as a link to that post in its thread |
| Answers a question card | `POST /api/questions/{id}/answer` gains optional `text`, stored after the option's key and label in the answer |

### Reads

The thread reads below have their own fixtures (`nav.json`, `threads.json`, `threads/*.json`, `direct/*.json`), which the screen reads in fixtures mode for `nav`, `topics?…`, `topics/{id}` and `direct/{role}`. The fixtures of the sections above stay what yardd serves today; ticket 15 makes the served API match these and folds the two sets into one.

### GET /api/nav

The left column. Fixture: `fixtures/nav.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `needs_you` | integer | Open threads in which the owner owes, plus `pending_answers` | topics, decisions |
| `pending_answers` | integer | Answers a role recorded in the owner's name that are `pending`: each waits for the owner to confirm it on System (identities.md section 4a), and Needs you links there | decisions, decision_events |
| `merged_today` | integer | Tickets merged today | events |
| `works[].slug`, `works[].name`, `works[].kind` | string | Open pieces of work, then streams | works |
| `works[].scope` | string | The one line saying what belongs in it | works.scope |
| `works[].keeper` | string or null | A stream's keeper; `null` for a piece of work | works.keeper |
| `works[].open`, `works[].needs_you` | integer | Open threads in it; those in which the owner owes | topics |
| `works[].waiting` | bool | True when it has open threads and every one waits on the owner or on nobody; `false` with no open thread | topics |
| `works[].unread` | integer | Its threads with unread posts (Amendment 2026-12-05 (5), Unread) | topics, reads |
| `works[].last_at` | ms or null | The newest post in any of its threads; `null` with none | posts |
| `general.open`, `general.needs_you` | integer | The same for threads with no piece of work that are not Direct | topics |
| `general.unread`, `general.last_at` | integer, ms or null | As for a piece of work | topics, reads |
| `direct[].role`, `direct[].needs_you` | | One row per role | config, topics |
| `direct[].reading` | bool | An activation or live session of the role is running on one of its Direct threads. Always `false` until the tickets that build `reading[]` land | as `reading[]` below |
| `direct[].unread` | integer | The owner's Direct threads with the role that hold unread posts | topics, reads |
| `direct[].last_at` | ms or null | The newest post in any Direct thread with the role, open or closed; `null` when the owner has no Direct thread with it. Home lists the roles with `null` last (Home, Roles) | topics |
| `direct[].mark` | object | The role's mark, `glyph` and `colour` | role_marks, else derived |
| `direct[].activity` | `working`, `has_it` or null | The role's own state among its open Direct threads with the owner, the set `unread` counts: `working` before `has_it`, then the newest `since` (D-278-1); `null` when it is in neither | activations, post_pickups |
| `roles` | object | Each configured role's name to `{"mark": {"glyph", "colour"}, "picture"}`, for the marks drawn beside a sender; `picture` is the content hash of the role's picture, or `null` (Amendment 2026-12-05 (6)) | role_marks, else derived; pictures |
| `owner.picture` | string or null | The content hash of the owner's picture; `null` without one | pictures |
| `system.state` | `running`, `paused`, `trouble` | The dot beside System: `trouble` while `yardd` has an open alert topic or any open `conditions[]` entry (an alert that is not a root is history and does not count), else `paused` while paused, else `running` | memory, open `yardd` alert roots, conditions |

### GET /api/topics (threads)

The thread list. Fixture: `fixtures/threads.json` (every thread; in fixtures mode the app applies the query itself, and each summary carries `closed_post` as in `topics.json`).

| Field | Type | Meaning | Source |
|---|---|---|---|
| `topics[].id`, `topics[].kind`, `topics[].at`, `topics[].last_at`, `topics[].from`, `topics[].to`, `topics[].label`, `topics[].keep_list`, `topics[].title`, `topics[].state`, `topics[].replies`, `topics[].last` | | As in a topic summary | As in needs-you |
| `topics[].ticket`, `topics[].closed_at`, `topics[].closed_by` | string, ms, string, each or null | As in a topic summary | As in needs-you |
| `topics[].owes` | string[] | Who owes, by the rule in Changes to the board; `[]` when nobody does or once closed | topics |
| `topics[].muted` | bool | The owner muted it | topic_members.muted |
| `topics[].work` | string or null | The slug of its piece of work or stream | the root's `work` |
| `topics[].headline` | string or null | The newest post's headline; `null` for the owner's post | posts.headline |
| `topics[].members` | string[] | Its members | topic_members |
| `topics[].root_tags` | string[] | The names the root tagged | the root's `tags` |
| `topics[].triage_note` | boolean | Whether the root was sent with no role named, so it went to the triage role. A thread is Direct when it has no work and its members are the owner and one role, unless it is a triage note whose root tags a role: a General thread that tags the triage role, its addressee, adds no member and stays in General (t-439). A thread sent `to` a role is Direct whatever it tags | triage_notes |
| `topics[].sightings_7d` | integer or null | For a thread in a stream with a key, its root and replies from configured roles in the last 7 days (a reply carries no key; the owner's posts, a root included, and `yardd`'s events are not counted); `null` elsewhere | posts |
| `topics[].last_id` | integer | The newest post's id | posts.id |
| `topics[].last_from` | string | The newest post's sender | posts.sender |
| `topics[].root_text` | string | The root's text, cut at 600 bytes on a character boundary | posts.body |
| `topics[].root_more` | bool | `root_text` was cut | posts.body |
| `topics[].repliers` | string[] | Up to three configured roles that replied, latest first, each once | posts.sender |
| `topics[].unread` | bool | The owner is a member, it is open and not muted, and it holds a post that is neither the owner's nor an `event` post newer than the owner's last look; with no `reads` row, any such post makes it unread, and a thread holding only the owner's post is not unread (D-214-4, replacing that case of D-278-1 (2)) | reads, posts |
| `topics[].activity` | array | One entry per role that is working on the thread or has it (Whether anything is being done; D-271-1, P-809), `working` first, then the earliest `since`, a tie going to the role the owner's newest post names first; `[]` when no role is in either state | activations, post_pickups |
| `topics[].activity[].role`, `topics[].activity[].since` | string, ms | The role, and when its state began: its job's start for `working`, its pick-up for `has_it` | as above |
| `topics[].activity[].state` | `working` or `has_it` | `working` while a job of the role started by this thread (or by a post in its park thread) runs; else `has_it` | as above |
| `next_before` | integer or null | As in `GET /api/topics`. With `order=started`, the smallest root id on the page while older threads remain. A list read with `state=closed` or `state=any` pages: "All threads" (`all=1&state=any`) ends with "Show older" while it is set, and a press appends the page below it; polling refreshes only the first page, and the older pages held are read again from its cursor, so no thread is dropped or shown twice (t-379) | as there |

`order=started` lists rows by when the thread started, 30 to a page: the newest 30 roots below `before` (a root id), oldest first within the page. A thread's place is its root id, which is the order the roots were made and the cursor `before` takes; a clock that steps back gives a later root an earlier `at` and does not move it, so no page skips or repeats a thread. Any other `order` is refused with 400.

The row reads "Seen <n> times in 7 days" from `sightings_7d`, and "Seen once in 7 days" for 1.

### GET /api/topics/{id} (threads)

One thread. Fixture: `fixtures/threads/*.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `kind`, `at`, `last_at`, `from`, `to`, `label`, `keep_list`, `title`, `state`, `replies`, `last`, `muted`, `members`, `last_id`, `last_from` | | As in the thread list | As there |
| `owes` | string[] | As in the thread list | As there |
| `ticket`, `closed_at`, `closed_by`, `work`, `headline`, `sightings_7d` | each or null | As in the thread list | As there |
| `question` | object or null | The root's question, as in `GET /api/topics/{id}`; `null` for a note or alert | the root's body |
| `posts[].id`, `posts[].at`, `posts[].sender`, `posts[].kind`, `posts[].text` | | As in `GET /api/topics/{id}`; `kind` may also be `event`, `alert` or `park` | posts |
| `posts[].headline` | string or null | The headline; `null` for the owner's posts and posts from before the column | posts.headline |
| `posts[].detail` | string or null | What `yardd` keeps under "Show the detail" on a card (Amendment 14); `null` when none. The console draws it closed, in the fixed-width face, never as Markdown. Only this read carries it: `topics[].last`, the headline, a quote and search do not | posts.detail |
| `posts[].card` | boolean | `true` for a post `yardd` wrote by the card rule (Amendment 14), whether or not it has a detail; `false` for every other post and for posts from before cards. The console draws a card's text open and its detail, if any, under "Show the detail"; any other post is drawn as before: its first line is the headline and the rest is the detail. A card with no detail is stored with an empty one, which is how this read knows it is a card | posts.detail is not null |
| `posts[].tags`, `posts[].cc` | string[] | Names tagged and copied by this post | posts.tags, posts.cc |
| `posts[].reply_to` | integer or null | The post this one answers. What it quotes is `posts[].quote` (`console-cards.md`, A quoted post) | posts.reply_to |
| `posts[].quote` | object or null | The earlier post of the thread this one quotes, chosen by its writer: a role's `yard post --quote`, the owner's Reply control. `null` when it quotes none (`console-cards.md`, A quoted post) | posts.quote |
| `posts[].quote.id`, `posts[].quote.sender`, `posts[].quote.line` | integer, string, string | The quoted post's id and sender, and its headline or first line cut at 140 bytes | the quoted post |
| `posts[].question` | object or null | For a question, its structured body, as `question` | the post's body |
| `posts[].answered` | integer or null | For a question, its answer's post id | posts |
| `posts[].to` | string or null | For a question, the name it is put to: `owner` or a role. A question's owner card shows only when this is `owner`. `null` for every other kind | posts.addressee |
| `posts[].picked_up[].role`, `posts[].picked_up[].at` | string, ms | On the owner's post, each role that picked it up and when, oldest first; `[]` on every other post (Whether the role has it) | post_pickups |
| `posts[].picked_up_by_all` | bool | Every role whose pick-up counts has picked the owner's post up; `false` on every other post | post_pickups |
| `posts[].files[]` | array | The post's files, in the order they were added, removed ones included; `[]` for a post with none (Amendment 2026-12-06 (12)) | files |
| `posts[].files[].id`, `posts[].files[].name`, `posts[].files[].kind`, `posts[].files[].size` | integer, string, string, integer | The file's id for `GET /api/files/{id}`, its cleaned name, its kind word (`png`, `jpeg`, `webp`, `gif`, `pdf`, `html`, `svg`, `markdown`, `csv`, `json`, `text`) and its size in bytes | files |
| `posts[].files[].width`, `posts[].files[].height` | integer or null | An image's size in pixels; `null` for every other kind | files |
| `posts[].files[].removed` | bool | Removed: listed, not served | files.removed |
| `posts[].files[].missing` | bool | Its bytes are not in `files/`: it reads `missing` and is served 404 | `files/` |
| `activity` | array | One entry per role that is working on the thread or has it (Whether anything is being done; D-271-1, P-809), `working` first, then the earliest `since`, a tie going to the role the owner's newest post names first; `[]` when no role is in either state | activations, post_pickups |
| `activity[].role`, `activity[].since` | string, ms | The role, and when its state began: its job's start for `working`, its pick-up for `has_it` | as above |
| `activity[].state` | `working` or `has_it` | `working` while a job of the role started by this thread (or by a post in its park thread) runs; else `has_it` | as above |
| `summary` | object | The stored summary and the state of its jobs. With no stored row, `text`, `upto` and `at` are null | topic_summaries, summary_jobs |
| `summary.text`, `summary.upto`, `summary.at` | string, integer, ms, each or null | The text, the newest post it covers, when written; `null` until a job first succeeds | topic_summaries |
| `summary.pending` | bool | A summary job is queued or running | summary_jobs |
| `summary.error` | string or null | Why the newest summary job failed; `null` once a later job starts, and when none failed | summary_jobs |
| `continues` | object or null | `id` and `title` of the thread its root points at | the root's reply_to |
| `continued_in[]` | object | `id` and `title` of each thread whose root points at this one | posts.reply_to |
| `ci_failed` | object or null | While the thread's ticket's last record is a `ci_failed` park: `pr` and `pr_url` (each null when no pull request is known), so the console adds its line on merging past a failing check under a question to the owner (the cards table, "A role asks to merge past a failing check"); else null | events |
| `reading[].role` | string | A role with an activation running on this thread, or a live session attached. `reading[]` is empty until the tickets that record a running activation's subject and attach a live session land | activations, sessions |
| `reading[].since` | ms | Since when | as above |

### GET /api/direct/{role}

Fixture: `fixtures/direct/*.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `role` | string | The role | the path |
| `standing` | integer or null | The role's standing topic with the owner (roles.md section 10), which the composer always replies in; `null` while the role has none, as every role has until roles.md R17 | posts |
| `topics[].id`, `topics[].title`, `topics[].state`, `topics[].at`, `topics[].last_at`, `topics[].last_id`, `topics[].last_from`, `topics[].members`, `topics[].owes`, `topics[].root_text`, `topics[].root_more`, `topics[].repliers`, `topics[].unread` | | A thread row, as in `GET /api/topics`, for each thread between the owner and the role that has no piece of work, open or closed | topics |
| `activity` | array | The entries of the `activity` of the role's Direct threads, one per role: `working` first, then the newest `since` (D-278-1), so the row shows the latest; `[]` when none | as a thread's |
| `activity[].role`, `activity[].since` | string, ms | As a thread's | as a thread's |
| `activity[].state` | `working` or `has_it` | As a thread's | as a thread's |
| `next_before` | integer or null | Pass as `before` for the next page; `null` on the last. Rows come as `order=started` gives them, 30 to a page | posts.id |

### What the thread reads change

A muted topic stays in every list it would be in, with `muted: true`, and is left out of every count (`needs_you`, each `nav` count, unread) unless the owner owes in it; the screen sorts muted rows last. `GET /api/topics` gains the queries `work=<slug>`, `general=1`, `needs=1`, `all=1` (every topic, the owner a member or not) and `state=any`. `state=any` returns open and closed topics as one list, newest last post first, 20 to a page; `before=<id>` returns those whose last post has a smaller id, and `next_before` is the page's last `last_id`, as for closed topics. The rule "The console shows only topics the owner takes part in" becomes the default and not a limit. Each summary gains `muted` (bool), `work` (slug or null), `headline` (the newest post's), `members[]`, and `owes` as a string array.

`GET /api/topics` lists a stream's threads in full under `work=<slug>`, the owner a member or not; the default lists hold only the threads the owner takes part in, and a stream's thread only while the owner owes in it. The queries combine: under `work=<slug>` for a piece of work that is not a stream, only threads the owner is a member of are listed, and `all=1` adds the rest of that work's threads; `all=1` never drops the `work` filter. Each summary also gains `sightings_7d`, `last_id` and `last_from`, for the row's "Seen" line, the unread mark and the row's last line.

`GET /api/topics/{id}` gains, per post, `headline`, `tags[]`, `cc[]`, `reply_to`, and for a question inside the thread its `question` object, `answered` (the answer's post id or null) and `to` (who it is put to); `kind` may be `event`, `alert` or `park`. Per topic it gains `work`, `members[]`, `summary` (`text`, `upto`, `at`, `pending`, `error`), and `continues` (the `id` and `title` of the topic its root points at, or null), `continued_in[]` (the same for each topic whose root points at this one), and `reading[]`: `role` and `since` for each activation now running whose subject is this topic, and for an attached live session. `live_session` is dropped in favour of `reading`. A topic the owner is no member of answers 200, not 404.

`GET /api/direct/{role}` (table above): a row for every thread between the owner and that role that has no piece of work, by when it started, 30 to a page with `before=<id>` (Amendment 2026-12-05 (5) replaced the running list of posts). The composer there starts a new thread with the role.

### Writes

| Endpoint | Body | Effect |
|---|---|---|
| `POST /api/topics` | `{"text": "...", "work": "<slug>" or null, "to": "<role>" or null, "tags": [], "cc": [], "continues": <topic id> or null}`. `to` with `work` is refused with 400. `continues` names a closed topic the owner can read: it is stored as the new root's `reply_to`, the plain pointer a root may already carry, and an `event` in the old topic says where it continues; `POST /api/topics/{id}/reply` gains `tags` and `cc` too | Starts a thread as above. Replaces `POST /api/roles/{name}/notes`, which stays as an alias |
| `POST /api/topics/{id}/place` | `{"work": "<slug>"}` or `{"general": true}` | `yard topic place` by `owner` |
| `POST /api/works` | `{"name": "...", "scope": "...", "stream": false}`, or with `"stream": true` also `"keeper": "<role>"` | `yard work open` by `owner`. `name` and `scope` are each one line, not blank, at most 140 bytes. `keeper` is required for a stream and must be a configured role; given without `stream` it is refused. The slug is made from the name: lower case, runs of other characters to `-`. 400 for a field that breaks these; 409 when the slug exists, naming it |
| `POST /api/topics/{id}/summary` | `{}` | Summarise, above |
| `POST /api/topics/{id}/reply` | `{"text": "...", "reply_to": <post id> or null, "tags": [], "cc": []}` | As above; `reply_to` names the post the reply quotes, a post in the same thread, else 400 |
| `POST /api/topics/{id}/reply` | `{"text": "...", ..., "seen": <post id>}` (t-364) | `seen` is the newest post of the thread the owner had read, as `yard post --seen` (contracts.md, Board). While the thread holds a later post that is not an `event` and not the owner's own, 409 `{"error": "stale", "newer": [...], "seen": <newest id>}`, `newer` the posts after `seen` in the JSON shape of `yard read --topic`, and nothing is written. A `seen` that names no post or one in another thread is 400. A reply on a closed thread is 409 `{"error": "closed"}`. The console does not send `seen` yet |
| `POST /api/questions/{id}/answer` | `{"option": "A", "text": "..."}` | As above; `text` is optional and stored after the option's key and label. `{id}` may be a question inside a thread |
| `POST /api/topics/{id}/mute` | `{"muted": true}` or `false` | Sets `topic_members.muted` on the owner's row, making the owner a member when not one. A session write |
| `POST /api/topics/{id}/seen` | `{"post": <post id>}` | Records the owner's last look at the thread in `reads`. The value only moves forward: a lower id is accepted and changes nothing. 400 for a post not in the thread, 404 for no such thread. A session write (Amendment 2026-12-05 (5), ticket 29) |

Tiers (identities.md section 4):

| Tier | Writes | Why |
|---|---|---|
| Session | `POST /api/topics`, `POST /api/works` for a piece of work, a reply with `tags` or `cc`, `POST /api/topics/{id}/place`, `POST /api/topics/{id}/summary`, `POST /api/topics/{id}/seen` | Words on the board and a label on a thread, as a note and a reply are. What each can spend is capped (the role's daily budget, the summary cap), and a placement is undone by placing again |
| Action | `POST /api/works` with `stream` true | A stream takes its threads out of the default lists and is never removed. Each takes the one-use challenge, and with `[console] signed_writes` on a fresh assertion, as the action buttons do |

### Screen

One page; the hash routes as now, with `#needs`, `#w/<slug>`, `#general`, `#dm/<role>`, `#system`, `#all`, and `/topic/<id>` after any of them.

- Posts are drawn as Markdown, with raw HTML shown as text and nothing a post names loaded (console-cards.md, Markdown in the page). A ticket's page links its pull request's files view as "Changes".
- The app's name on screen is Yard: the page title, the header, the home-screen name and the passkey prompt (console-cards.md, The name).
- From 900px: three columns as in the sketch. Left: Needs you with its count, Work, Streams, Direct, and System at the foot with the "all threads" link. Middle: the thread list for what is picked, threads needing the owner first with a marked edge, then "Yours, nothing needed". Right: the open thread.
- Under 900px: the left column is a row of chips, the list fills the screen, and a thread covers it with Back.
- A thread: the owner's posts to the right; a role's post is its coloured initial, name, time, headline, and the body behind "Show the detail" (in a thread the owner is a member of, the body in full: Amendment 2026-12-05 (2)); an `event` is one quiet line; a question is a card with its options, each with For and Against, and the recommendation; a quoted post is one line above the reply, shown only when the writer chose to quote (`console-cards.md`, A quoted post).
- Mute: each thread has a Mute control in its header and on its row. Mute stops what a thread sends the owner and nothing else: a muted thread adds to no count, shows no unread mark and, once the app exists, sends no notification. It stays in its list, under a "Muted" heading at the foot of that list, and reads and takes replies as before. A question put to the owner in it, or a tag of the owner, lifts it back to its place and counts for as long as the owner owes; it stays muted and drops back after. Unmute is the same control. Muting is the owner's alone and changes nothing for the roles in the thread. Rejected: hiding a muted thread from the lists, which made the owner go and look for a thread they only wanted quiet.
- Archive: each open thread has an Archive control, a box glyph with the accessible name "Archive", on its row in the thread list (shown on hover and focus from 900px, always under it) and in its header. It closes the thread (`POST /api/topics/{id}/close`) at one press, with no confirm, and can be undone (Amendment 2026-12-05 (3)). An archived thread is read-only and offers "Unarchive" and "Continue in a new thread", which starts one with `continues` set, so each thread links to the other.
- New thread is not a form. It opens an empty thread in the right column with the usual composer; above the box are two optional chips, a piece of work or a role, and picking one clears the other: a role chip makes it a Direct conversation, which has no piece of work. To put a question to a role inside a piece of work, pick the piece of work and tag the role in the message. With neither chip the line under the box says the triage role will place it and bring in who should answer.
- Sending: Enter sends and Shift+Enter makes a new line, in every composer. Enter during text composition (`isComposing`) does nothing, so an input method's own Enter is left alone. On a touch keyboard Enter makes a new line and the Send button sends. This is the one key handler a text box has; dictation and pasted text are untouched. It replaces Cmd-Enter and Ctrl-Enter above.
- Typing `@` in a composer opens the role picker at once.
- An answer needs no confirm sheet: selecting an option and pressing Send answer are the two steps. Sheets are for archive, move, pause, resume when it warns, unpark and park-move. Pressing the selected option again deselects it, and the button reads Send. A question to the owner with `keep_list` set fetches the one-use challenge on that press.
- Each post has a visible Reply control, reachable by keyboard. Pressing it selects the post: the composer shows it quoted as its sender and headline, and the reply carries `reply_to`.
- Unread is yardd's: a row shows it when `unread` is true (Amendment 2026-12-05 (5)). The page sends `POST /api/topics/{id}/seen` with the newest post it shows when a thread opens and when a post arrives in the open thread, and the open thread's row shows no mark meanwhile. Nothing about it is kept in the browser. Role marks are drawn from `console/marks.json`, which yardd serves at `/marks.json`.
- Move, New piece of work and New stream are built as the sketch shows them.
- The composer: for an open question to the owner, a button per option, then a text box, then Send. Below it, who is reading (`reading[]`), or "Replies take a few minutes" when nobody is. Text entry and drafts keep the rules above.
- System: today's merges, each repo's main, workers, tickets waiting on someone with who holds each, subscription use, and Pause. A paused yard and `lanes_held_parked` over zero are stated at the top. Dashboards added later are cards on this page. A card or line whose field is not served is left out.
- A post's body and headline are set as text, never as HTML. The page loads no image, frame or script a post names. A URL in a body is a link that opens in a new tab with no referrer; `#<post id>` is the only other thing made a link.
- Each role has one colour, used only for its initial and name. The amber is used only for what needs the owner.
- The typeface's files are served by `yardd` from `yard/console/fonts/`. The page loads nothing from another origin.
- The Tickets, Roles and Activity tabs are removed. `GET /api/tickets`, `/api/roles` and `/api/activity` stay served; the ticket page and the role sheet are reached by links, the role sheet from the head of a Direct conversation.

### Owner's steps

- Nothing here needs a credential, a permission or a spend limit beyond `max_summary_tokens_per_day`, which has a default.

### 12. Board: members, tags, who owes, questions inside a thread

Done when:
- [ ] Migration adds `topic_members`, `posts.tags`, and fills members for every existing topic.
- [ ] A role's `--tag` of a role with no `max_tokens_per_day` is refused with an error naming the role and the key, config load warns for it, and the owner's tag of the same role starts it.
- [ ] `--tag` and `--cc` add members and are stored; either from a lane or a non-member is refused with the post, as is an unknown name; `@name` in a body does nothing.
- [ ] `owes` is a set by the rule above; a name with an unanswered question to it owes through its own later replies; `yard read --open-topics` and `--topic` print it comma-separated; two-party topics print what they print today (test over the existing fixtures).
- [ ] A question inside a topic is answered without closing the topic; a root question's answer still closes it.
- [ ] The owner replies in a topic the owner was no member of and becomes one; a role doing the same is refused.
- [ ] An answer in a thread of three or more is addressed to the question's author, who then owes; `--cc` adds a member, starts no activation and changes no one's owing.
- [ ] `topic:<id>:closed` is refused as a trigger on an owner-started topic.
- [ ] Closing follows the table; `idle_close_days` closes an idle owner-started topic with a `closed` post from `yardd`.
- [ ] An `alert` to `owner` is a root; `event` is refused from every peer.
- [ ] The code matches contracts.md, Board, "Threads with several members", which this design adds; the "not built" mark on it is removed.

### 13. Headlines

Depends on 12. Done when:
- [ ] `posts.headline`; `yard post --headline`; a role's post without one is refused, a question and a one-line body of at most 140 bytes excepted; a recorded owner answer carries the template headline; over 140 bytes or holding a newline is refused.
- [ ] `yardd`'s `park`, `due`, `alert`, `event` and `closed` posts carry template headlines.
- [ ] The activation preamble carries the rule, with one good and one bad example.
- [ ] Every charter and brief in `yard/briefs/` that posts is changed to pass a headline; a test runs each brief's post commands against the parser.

### 14. Pieces of work and streams

Depends on 12. Done when:
- [ ] `works`, the root's `work`, the four commands, and the `event` on placement.
- [ ] Any role opens a piece of work, opens a stream and places (identities.md ticket 17; the triage role, or a stream's keeper, is asked first); `--work` on a root needs an existing row, current or finished; a thread started in a finished one makes it current.
- [ ] A piece of work with no open thread and over 7 days old is listed as finished; a thread started or placed in it makes it current.
- [ ] `--key`: a second open thread with a stream's key is refused, naming the first; a stream's keeper may place a thread out of it and no other.
- [ ] `yard read --open-topics` gains `--work <slug>`.

### 15. Console API for threads

Depends on 12, 13, 14. Done when:
- [ ] `GET /api/nav`, the new queries and fields on `GET /api/topics` and `GET /api/topics/{id}`, `GET /api/direct/{role}`.
- [ ] `reading[]` names a running activation on the topic and an attached live session, and is empty otherwise.
- [ ] `POST /api/topics`, `/place`, `/api/works` with each refusal in its row, `to` with `work` refused, `/mute` and its effect on each list and on `needs_you`, `continues` stored and returned both ways and refused for an open or unknown topic, each in its tier (opening a stream without its challenge gets 401, and with `signed_writes` on without an assertion `assertion_required`), and `text` on an answer.
- [ ] A topic the owner is no member of is readable and listed only under `all=1`.
- [ ] The fixtures of tickets 18 and 19, held by `check.sh`, match what the server returns; where the two disagree the doc decides and the loser changes. Tests through the HTTP server.

### 16. Triage of the owner's new threads

Depends on 14. Done when:
- [ ] A `note` from `owner` to the triage role with no ticket starts an activation whose brief says: place it, tag who should answer, say so in one line, do not answer for them. The line and its tags are one post, so it is addressed to `all` and only the tagged roles owe; a line posted alone would be addressed to the owner, who would owe for nothing.
- [ ] The brief says what to do for a role with no `max_tokens_per_day`, which a role cannot tag: copy it in with `--cc` and ask the owner, in a post that is not quiet, to tag it.
- [ ] The brief lists: each open piece of work with its name, scope, last three headlines and the tickets its threads name; the owner's other open threads, so a duplicate is replied into and not placed; each role's one-line charter.
- [ ] The brief says when to open a new piece of work (the thread starts something that will take more than one thread and fits no scope listed) and that the triage role may tag itself when the answer is its own to give.
- [ ] A thread still unplaced and untagged an hour after it opened is an alert on System.

### 17. Summarise

Depends on 15. Done when:
- [ ] The step, the table, the endpoint, the cached answer and the daily cap as above.
- [ ] Two presses at once start one job and both answer with it; with the day's cap one reserve short, the second topic's press answers 429 while the first job runs (tests).
- [ ] A summary job found at or over its reserve at a tick is stopped and fails, and a job that ends at or over it fails and keeps the old row; the day is charged what the job spent, never clipped to the reserve (tests).
- [ ] `summary.pending` is true while the job runs; a failed job leaves the old row and reports the failure in the reply.

### 18. Screen: columns, lists and the thread

Depends on nothing: it is built against fixtures (`index.html?fixtures=1`) written to the Reads and Writes above, so the screen can be used and corrected while the server tickets are built. Ticket 15 holds the served API to the same fixtures through `check.sh`, and the screen then runs on it unchanged. Done when:
- [ ] Fixtures cover: a thread with three roles, a question card answered and unanswered, a quoted reply, events, a tag and a copy, a summary pending and done, a role reading, a piece of work, a stream with keyed threads, General, and a Direct conversation.
- [ ] At 1440, 900 and 390 the page renders the columns and panels the sketch shows, asserted in app.test.js; `console/shots.sh` writes both sets of screenshots for the reviewer to compare.
- [ ] Needs-you rows first; a question card answers with one press and a confirm; a reply with a post selected quotes it.
- [ ] Tagging shows which roles will start before Send, and sends names as `tags`; typing `@` opens the picker.
- [ ] Enter sends, Shift+Enter makes a new line, Enter while composing does neither; on a touch keyboard Enter makes a new line (tests).
- [ ] Archive is on each row and in the header, with its accessible name; Mute moves a thread under "Muted" at the foot of its list and takes it out of the counts and unread marks, a question or tag to the owner lifts it back while the owner owes, and the same control unmutes it.
- [ ] New thread is an empty thread with the composer and two chips of which at most one is set; a continued thread and the one it continues link to each other; Archive closes a thread after a confirm.
- [ ] A post body holding `<img>` and `<script>` renders as those characters and causes no request (test).
- [ ] Fonts are served locally; the page makes no request to another origin (test).
- [ ] Keys: the existing ones, with `g` then `n`, `g`, `s` for Needs you, General, System; the removed tabs' keys are gone.
- [ ] Each control has a name a screen reader announces; focus is visible; colour is never the only mark of "needs you".

### 19. Screen: Direct, streams, System, all threads

Depends on 18, and like it is built against fixtures. Done when:
- [ ] Direct shows one conversation per role and its composer follows the rule above.
- [ ] A stream lists its threads with its note that they stay out of the default lists.
- [ ] System shows the cards listed, the paused state and `lanes_held_parked`, and Pause asks for a reason.
- [ ] Empty lists say what is true in one line ("Nothing needs you.", "No threads here yet.", "Nothing between you and <role> yet."), and an empty piece of work offers "New thread".
- [ ] `lanes_held_parked` over zero reads "<n> tickets are waiting on someone and still holding a worker."
- [ ] System has "Answers recorded for you", from `recorded_answers` on `GET /api/system`: each answer a role recorded in the owner's name in the last 30 days, newest first, with the quoted words, who recorded it, when it was said, and "Not what I said", which calls `POST /api/decisions/{id}/retract` after a confirm (identities.md section 4a). A recorded answer's `event` post shows in its thread as any event does. None of them counts as needing the owner.
- [ ] "All threads" lists every topic, those of finished pieces of work included, read-only until the owner writes.

### 20. Sign-in page fixes

Done when:
- [ ] System offers "Add another passkey" to a signed-in owner; it opens `/enrol`, which names the command to run on the host. No endpoint issues an enrolment code to a session.
- [ ] `GET /api/system` gains `passkeys[]`: `label`, `kind`, `created_at` and `last_used_at`, for live credentials only, newest first. The offer shows whenever one is live.
- [ ] `kind` is `built_in` when the stored transports include `internal`, `separate` for any other transports (a phone used through the hybrid flow included), and `unknown` when the row holds none. No column and no backfill. The screen says "Built into this kind of device", "Separate key or another device" or "Not recorded".
- [ ] The notice shows on the enrol page and on the sign-in sheet when the page's host is `localhost` or a loopback address and `[console] origin` is set to another host. It links to the origin, read from `GET /auth/origin` (`{"origin": "<[console] origin or null>"}`, under `/auth/`, behind the same `Host` check as everything else, 421 otherwise). There is no notice when the origin is itself localhost or unset.

### 21. A reply that asks nothing

Depends on ticket 13.

Done when:
- [ ] `yard post --kind reply --reply-to <id> --quiet` stores a reply addressed to `all` in a topic of two members and of three; no member's owing changes and no activation starts.
- [ ] `--quiet` with `--tag`, with `--kind question`, or on a root is refused with an error naming the flag. So is `--quiet` from a lane, on a reply to a question, and while the topic holds an unanswered question addressed to the writer.
- [ ] A role's post addressed to a role with `activations = true` and no `max_tokens_per_day` is stored and starts no activation, and the command says so on stderr and exits 0; the same post from `owner` starts one; config load warns for each such role, and `trouble[]` names the role, the count and the time of the first such post until the role has a budget or reads them.
- [ ] The activation preamble (roles.md section 3) carries the three lines on acknowledgements and on what a reply must ask, and the brief's test shows them.
- [ ] The console's composer never sends `quiet`: the owner's reply is never quiet.

## Amendment 2026-12-05: channels

The console of the amendment above stands: a chat app over the board, shaped to how the team works. This names its groups with the word chat apps use, and settles five small things that word raised. Everything above holds unless a row below changes it.

### Words

| On screen | Was | In the store and the API |
|---|---|---|
| Channel | Piece of work | `works`, kind `work`; unchanged |
| Standing channel | Stream | `works`, kind `stream`; unchanged |
| Thread | Thread | A topic; unchanged |

A channel is a project: something that ends, such as one design being built. A standing channel is a flow of like threads that never ends. The left column's headings read "Channels" and "Standing"; the controls read "New channel" and "New standing channel"; "Move" names a channel. Routes, slugs, endpoints, fields and commands keep `work`, `stream` and `topic`: the on-screen word is the page's. Renaming the commands is a later ticket of its own.

Rejected: a channel per repo. Nobody would have to open or place anything, but with two or three repos nearly every thread lands in one channel, so the list sorts nothing. Rejected: a channel per ticket. A ticket is a page, below.

Rejected: an inbox as its own object. Two marks on threads and channels do its work, and they are kept apart:

| Mark | Means | Clears |
|---|---|---|
| Needs you | The owner owes in the thread (Changes to the board) | Only when the owner answers or replies |
| Unread | A post the owner has not seen | On opening the thread |

### What changes

| Rule | Change |
|---|---|
| Unread on a channel | Replaced by Amendment 5's `reads` (D-214-4): the row is marked while its `unread` count is above zero, and `unseen[]` is not built; the rest of this row is history. A row in the left column is marked unread while it holds an unread thread, by the thread's own rule (Screen: its newest post is newer than the last one this device has seen in it, and is not the owner's). `GET /api/nav` gains `works[].unseen[]`, `general.unseen[]` and `direct[].unseen[]`: `topic` and `last_id` for each open thread of that row that the owner is a member of and has not muted and whose newest post, `event` posts aside, is not the owner's; every such thread, newest first, with no cap, since a cap would drop the oldest unread thread and clear the row's mark while it is still unread. Closed threads are not in it, so the list is as long as the row's open threads. The page marks the row while any entry's `last_id` is higher than the id it holds for that thread, or it holds none. Opening a thread clears that thread's mark, and the row's goes when no entry is left unread, so opening one thread never hides another. Unread adds to no count and uses no amber. Needs you stays the only count beside a row. Rejected: one highest-seen id per row, which opening the newest thread would raise past an older unread one. Rejected for now: unread held by the server, so two devices agree. It is wanted with the native app's notifications and is designed there |
| Members shown | A thread's header names its active members: whoever owes, whoever is in `reading[]`, and whoever wrote a post that is not an `event` in the last 7 days. The others are behind "and <n> more". The page works this out from `owes`, `reading[]`, `members[]` and `posts[]`; no field is added. Membership itself does not change: a role brought in stays a member. Rejected: a command to leave a thread. In a thread of three or more members, a role that has said its piece owes nothing and is started by nothing, since a reply there is addressed to `all` (Who owes; A reply's addressee): a reply that names one of its posts in `reply_to` and does not tag it starts nothing either. That is all leaving would give, and a later tag would have to add the role back. A thread of two members is different: each reply is addressed to the other and starts it. The way out there is a reply with `--quiet`, or closing the thread, and the activation preamble's lines on acknowledgements already say so |
| The Direct composer | It always replies in the role's standing topic with the owner (roles.md section 10), which never closes. This replaces "replies in the newest open one, or starts a new note when none is open". Until roles.md ticket R17 opens the standing topics, the old rule holds. A thread the role split out of the standing topic still shows in the Direct conversation, and a reply to one of its posts, made with that post's Reply control, goes to that thread |
| A ticket is a page | A ticket has no channel. `t-<n>` in a post's body or headline is a link to that ticket's page, as `#<post id>` is to a post; an id the store does not hold is left as text. The key `g` then `t` opens a box that takes a ticket number and opens its page. The page already lists the ticket's position, park, decisions and every thread whose `ticket` it is |
| Alerts | An alert to the owner stays a thread root. A ticket has no channel of its own in the store, so `yardd` places an alert about a ticket by a rule it can compute: the channel (kind `work`, never a standing one) of the newest thread whose `ticket` is that ticket and whose root has a `work`; General when there is none, and for an alert about no ticket. No alerts channel: an alert needs the owner or it does not, and Needs you already says which |

### 22. Channels

Depends on 15, 18 and 19. The Direct composer's line takes effect with roles.md ticket R17 and does not wait for it.

Done when:
- [ ] The page says "Channel" and "Standing channel" wherever it said "piece of work" and "stream": headings, the two New controls, Move, the empty lines and each accessible name. No route, endpoint, field or command changes.
- [ ] Each `works[]` row, `general` and each `direct[]` row's `unread` (Amendment 5) counts a thread only when it is open, not muted, has the owner as a member, and holds a post that is neither the owner's nor an `event` post and is newer than its `reads` row (any such post when it has no row); a new thread holding only the owner's post adds nothing, and one where a role posted before the owner's reply, unseen, still counts (tests through the HTTP server). No `unseen[]` (D-214-4).
- [ ] A row in the left column shows the unread mark while it holds an unread thread and loses it when none is; with two unread threads in a row, opening the newer leaves the row marked; a muted thread and the owner's own post never set it; the mark changes no count (tests).
- [ ] A thread's header names the members who owe, are reading or wrote in the last 7 days, and "and <n> more" opens the rest (test with a thread of four members, two of them silent for 8 days).
- [ ] With a standing topic for the role, the Direct composer's reply goes to it whatever other threads are open; with a post of a split-out thread selected, the reply goes to that thread; with no standing topic the old rule holds (tests).
- [ ] `t-<n>` in a body and in a headline links to the ticket's page; an unknown id stays text; `g` then `t` opens the box, and an unknown number says so in one line.
- [ ] An alert to the owner about a ticket is posted with the `work` of the newest thread on that ticket that is in a channel of kind `work`; with none, or with only a thread in a standing channel, it is in General (tests).
- [ ] `console-sketch.html` uses the new words.

## Amendment 2026-12-05 (2): a conversation in a thread, on the phone

The first conversation held in a thread, on a phone, found seven things. Two are new: the owner cannot tell whether a role has their message, or whether anything is being done about it.

### What was found

| Seen | Cause |
|---|---|
| Most of a role's message was hidden | Every role's post shows its headline, with the body behind "Show the detail" (Headlines). Right for a status post the owner skims; wrong for a message written to the owner |
| The reply box scrolled and did not grow | It is two lines high |
| A role's reply was missed while the owner was typing | The thread is not drawn again while the reply box has focus, so a post that arrives then shows only when focus leaves |
| The thread did not move to the newest post | Nothing scrolls it |
| A reply that asked a question did not show under Needs you | The role did not tag the owner. The rule is right ("A reply that asks nothing"); the role has to follow it |
| No sign that the role had the message | Nothing records it |
| No sign that anything was being done | Nothing shows it |

### The thread

| Item | Rule |
|---|---|
| A post to the owner | A role's post in a thread the owner is a member of is drawn with its body in full, and no headline line above it: the headline is the line a list shows. A body over 2,000 bytes shows its first 2,000, cut at a line end, and "Show more". In a thread the owner is not a member of, a role's post stays headline first with "Show the detail" |
| The reply box | Starts at two lines and grows with its text to eight, then scrolls. The same in Direct. The thread above stays scrolled to where it was as the box grows |
| Posts that arrive while typing | A new post is added to the thread without redrawing the reply box: the draft, the cursor, the selection and a half-typed character of an input method are untouched |
| Where the thread stands | A thread opens at its newest post. While the newest post is in view, a new one is scrolled to. When the owner has scrolled up, nothing moves, and a "New messages" button at the foot goes to the newest |

### Whether the role has it

| Item | Rule |
|---|---|
| Picked up | A role has picked a post up when `yardd` first gave it to that role: returned from `yard wait --for <role>`, printed by `yard read --for <role>`, printed by `yard read --id` or `--topic` to a call made with that role's own token, or put in the brief of the role's job (an entry that the brief renders, not text a post body holds). A `--for` read made by anyone but that role records nothing. A `yard wait --for <role>` made by that role or by admin records the pick-up: until each role's session runs on the box with its own token (identities.md section 1), role sessions call `yard` as admin, and `wait` is the call a session makes to receive its posts. Once role sessions hold role tokens, an admin wait records nothing again. `yardd` records the first time, per post and role (`post_pickups`: `post`, `role`, `at`) |
| Whose pick-up counts | Each role that owes the next post in the thread once the owner's post is written: the roles it is addressed to or tags, and any role still owing from an earlier post, such as an unanswered question to it |
| The tick | The owner's own post carries one tick: grey when `yardd` has stored it, blue when every role above has picked it up. One tick, not two. It is not told by colour alone: the read tick is filled and its label says "Picked up by <role>, <time>", one line per role |
| What it does not say | That the role has read the message with understanding, or will act. A session that is running but busy picks a post up at its next wait |

### Whether anything is being done

| Item | Rule |
|---|---|
| `activity` | A thread carries `activity`, a list of `{role, state, since}`, one per role that is working or has it, empty when none (P-809). `state` is `working` while `yardd` is running a job of that role started by this thread, and `has_it` when the role picked up the thread's newest post from the owner and has not posted in the thread since. A role that is `working` is not also listed as `has_it`. The list is ordered `working` first, then the earliest `since`; a tie goes to the role the owner's post names first |
| On screen | One quiet line at the foot of the thread, and in place of the last line on the thread's row in a list: "<role> is working, 4 min" or "<role> has it, 4 min". It goes when the role posts |
| A role that never answers | The line stays and its time grows. That is the truth, and it is what the owner needs to see |

A role run as a session, not as a job `yardd` starts, never shows `working`: `yardd` cannot see what a session is doing. It shows `has_it`.

Rejected: a typing indicator. A role does not type. Rejected: two ticks, stored and delivered. Stored and delivered are one moment here. Rejected: showing what the role is doing while it works. It can be added when the one line proves too little; sessions on the console (harness.md H11) is where that detail lives. Rejected: making every role reply to the owner count as owed. It is the rule "A reply that asks nothing" replaced, for the reason given there.

### A reply that asks the owner something tags the owner

A standing rule in every role's charter: a reply that asks the owner anything carries `--tag owner`. `yard post` helps: a role's `--kind reply` in a thread the owner is a member of, with no `--tag owner` and no `--quiet`, whose body holds a question mark, prints one line on standard error saying the owner will not be shown as owing. It is not refused: a question mark is not always a question.

### Contract changes

| Where | Change |
|---|---|
| `GET /api/topics/{id}`, `GET /api/direct/{role}` | `posts[].picked_up`: a list of `{role, at}`, on the owner's posts; `posts[].picked_up_by_all`: bool. `activity`: as above |
| `GET /api/topics`, `GET /api/needs-you` rows | `activity` |
| contracts.md Store | `post_pickups` |

### 23. Pick-ups and activity

Depends on 15.

Done when:
- [ ] `yardd` records the first pick-up of a post by a role, from `yard wait`, `yard read` and a brief; a second one changes nothing (test for each of the three).
- [ ] The thread and Direct reads carry `picked_up` and `picked_up_by_all` on the owner's posts, and `activity`; the list reads carry `activity`. The fixtures hold a post with no pick-up, one picked up by one of two roles and one by both, and a thread in each `activity` state.
- [ ] `activity` is `working` while a job of the role started by the thread runs, `has_it` after a pick-up of the owner's newest post with no later post by that role, and left out otherwise, the list empty when no role qualifies (tests, including the role's post clearing it, two roles working, one working and one holding, one role both, and the hand-over when the first stops).
- [ ] `yard post` prints the line of "A reply that asks the owner something tags the owner" and still posts (test); the charter text gains the rule.

### 24. The thread on the phone

Depends on nothing.

Done when:
- [ ] In a thread the owner is a member of, a role's post shows its body in full with no headline line, and "Show more" past 2,000 bytes; in one the owner is not a member of it is unchanged (tests for both, and for the cut at a line end).
- [ ] The reply box grows from two lines to eight and then scrolls, in a thread and in Direct, at 390px and at 1280px wide (test of the height at 1, 5 and 12 lines).
- [ ] A post that arrives while the reply box has focus is drawn, and the box's text, cursor and selection are as they were (test).
- [ ] A thread opens at its newest post; a new post is scrolled to while the newest is in view; when scrolled up nothing moves and "New messages" shows and goes to the newest (tests).

### 25. Ticks and the activity line

Depends on 23.

Done when:
- [ ] The owner's post shows a grey tick, and a filled blue one when `picked_up_by_all`; the tick's label names each role and time.
- [ ] The activity line shows at the foot of the thread and on its row, with the role's name, the state's words and the time since, and goes when the role posts (tests from the fixtures of ticket 23).
- [ ] `console/shots.sh` takes a thread with both ticks and the activity line at 390px.

## Amendment 2026-12-05 (3): archiving can be undone

Archiving was final and asked for a confirm, and the archived threads sat behind the "all threads" link. It was final only because it was built on the board's close, which had no way back.

| Item | Rule |
|---|---|
| Archive | One press, no confirm. A line at the foot says "Archived" with "Undo" for 8 seconds; Undo unarchives |
| Archived | A row "Archived" in the left column above System, and in the phone's list of lists: every closed thread, newest first by when it was closed, 20 to a page, as the archive read already gives. Each row has an Unarchive control |
| Unarchive | `POST /api/topics/{id}/reopen`, a session write. The thread is open again with every post and member it had. `yardd` appends an `event` post, "The owner unarchived this thread". Nobody owes a reply: a question in it that was answered stays answered, and one that was open when the thread was closed is open again and owed as before |
| A thread that was continued | Unarchive is offered on it too. Both threads are then open and still link to each other |
| Who | The owner, on the console, for any closed thread, whoever closed it. A role gets `yard topic reopen <post>` for a thread it is a member of, with `--why <text>` in the event |
| What roles see | The `event` post. It starts no role and makes none owe; a role told of the thread's close is not told again |
| Muted | A thread muted when archived is muted when it comes back |

Rejected: keeping the confirm. A confirm guards what cannot be undone, and this can. Rejected: an archive that only hides a thread from the owner's lists and leaves it open for roles. A role would go on owing in a thread the owner has put away.

### Contract changes

| Where | Change |
|---|---|
| Writes | `POST /api/topics/{id}/reopen`, `{}`: 409 `open` when the topic is open |
| `yard topic` | `reopen <post> --why <text>` |
| Board | A topic's state goes from `closed` to `open` by a reopen; the `closed` post stays in the thread, followed by the event |

### 26. Archiving can be undone

Depends on 15 and 19.

Done when:
- [ ] `POST /api/topics/{id}/reopen` and `yard topic reopen` open a closed topic, append the event, start no role and add nothing owed; a question open at the close is owed again and an answered one is not (tests). Reopening an open topic is refused. A role that is not a member is refused.
- [ ] A role's `yard topic reopen` without `--why`, or with an empty one, is refused; its event reads "<Role name> reopened this thread: <why>" (test).
- [ ] A thread reopened more than `idle_close_days` after its last post is not closed by the next sweep: the sweep measures from the reopen (test).
- [ ] The Archive control, the Archived list and Unarchive are not part of this ticket: Amendment 2026-12-06 (10) replaces them, and ticket 38 builds what stands.
- [ ] A reopened thread is back in the lists it was in, muted when it was muted, and its reads show `state: open` with the `closed` post and the event in `posts`.


## Amendment 2026-12-05 (4): the thread and its rows on the phone

A second pass over the console at 390px. The home page's layout is not in this amendment.

| Item | Rule |
|---|---|
| Thread header | Below 900px the header holds Back, the title and one "More" control. More opens a sheet with Rename, Move, Summarise, Mute and Archive. From 900px the controls stay in the header |
| Rename | The owner may rename a thread: `POST /api/topics/{id}/title`, `{"title": "..."}`, 1 to 120 bytes after trimming, one line. The title is stored on the root and every read gives it in place of the first line of the root's text. `yardd` appends an `event`, "The owner renamed this thread from <old>". Posts stay as written. A role gets `yard topic rename <post> --title <text>` for a thread it is a member of |
| Answer buttons | A question's answer buttons are drawn in the question's card, after its last line, and nowhere else. Nothing is pinned above the reply box. A question answered shows the chosen answer in the card in place of the buttons |
| Row actions | Below 900px a thread row has no mute or archive control. Swiping the row left shows Archive, and a full swipe archives; swiping right shows Mute or Unmute. A long press opens the same two actions as a sheet, for a reader who cannot swipe. From 900px the controls show on the row when it is hovered or focused |
| Picking roles | The role control on a new thread and on a reply opens a list of roles in which each row is a toggle: a press selects, a second press unselects, and any number may be selected. The control then reads the selected names, or "<n> roles" past two. Each selected role is tagged. `POST /api/topics` takes `"to"` as a list of roles; one name as a string is still accepted. With `work` set, `to` is still refused |
| Wording | "You is next" reads "You're next". The line "Replies take a few minutes" is removed |
| Text size | A role's post and the owner's post use the same text size. Under 900px both are 17px: it is the phone's reading size, and the two sides of a conversation read as one text. Code inside a post keeps the size it has. From 900px nothing changes |
| Times | A post or row from an earlier day shows the day with the time: "Fri 04:10", and a date once it is more than six days old. Days are calendar days in the device's time zone, never a count of hours. Today: "04:10". One to six calendar days before today: the weekday and the time, "Fri 04:10". Seven or more calendar days before today, in this calendar year: the date and the time, "28 Nov 04:10". A day in an earlier calendar year: the date with the year and no time, "28 Nov 2025". The month is its three-letter English name, the day has no leading zero, and the time is 24-hour. A post from this weekday last week is seven days old and so reads as a date, never as a bare weekday |

Rejected: role names shown as a row of chips in the composer. With five roles and more to come it crowds the box.

### Contract changes

| Where | Change |
|---|---|
| Writes | `POST /api/topics/{id}/title`: 400 `title` when empty, over 120 bytes or more than one line; 409 `closed` on a closed topic |
| Writes | `POST /api/topics`: `to` is a role or a list of roles; an unknown role is 400 and nothing is written |
| Reads | A topic's `title` is the stored title when one is set |
| `yard topic` | `rename <post> --title <text>` |

### 27. Rename a thread, and name several roles

Depends on 15.

Done when:
- [ ] The title write and `yard topic rename` store the title, append the event and change every read's `title`; the bounds and a closed topic are refused (tests).
- [ ] `POST /api/topics` with a list in `to` tags each role and each owes; an unknown name writes nothing (tests).

### 28. The thread and its rows on the phone

Depends on 27 and 26.

Done when:
- [ ] At 390px the header shows Back, the title and More; the sheet holds the five actions and each works (test).
- [ ] Answer buttons are in the card and nothing is pinned above the reply box; an answered card shows the answer (test).
- [ ] A row swipes to Done (Amendment 2026-12-06 (10)) and to Mute, a long press gives both, and the row holds no icon buttons below 900px (tests).
- [ ] The role control toggles rows, sends every selected role and reads their names (test).
- [ ] The two wording changes, one text size, and the day on an older time (tests). `console/shots.sh` takes a question thread and the role list at 390px.

## Amendment 2026-12-05 (5): home, channels and role marks

The phone's home was a strip of tabs over a list of threads with previews. The strip runs off the edge as pieces of work are added, and a page of previews reads like a forum. Home becomes a list of places, and a place reads as a chat. Sketches: `console-home-sketch.html`, `console-home-sketch-dark.html` and the B half of `console-channel-sketch.html`. Where a sketch and this text differ, the text holds.

A **channel** is the console's word for General, a piece of work or a stream. Nothing new is stored: it is a name for what already holds threads. "Piece of work" stays the word in the CLI and the API.

### Home

| Part | Rule |
|---|---|
| Header | "Yard" and one status line from `system`: lanes busy and each repo's main branch, or the first trouble line when there is one |
| Needs you | A card at the top with one row per thread the owner owes: the mark of the role that asked, the title, "<Role> in <channel>" and the time. At most five rows, then "<n> more", which opens the full Needs you list. With none the card reads "Nothing needs you" |
| Roles | One row per role: its mark, its name, its activity state when it has one, and a count of threads with unread posts among the owner's direct threads with it. Roles the owner has no thread with come last. A role with a session running has a dot on its mark |
| Channels | General first, then pieces of work, then streams, each by latest post. One row each: a sign for its kind, its name, and a count of threads with unread posts. A finished piece of work is not listed; it is under Archived |
| Bottom bar | Home, System, Archived, and a button that starts a new thread. Needs you is not in the bar |
| Colour | Yellow marks what the owner owes and nothing else. An unread count is drawn in the text colour. The role marks are the only other colour |
| Unread | A row's name is bold when its count is above zero. A thread is unread when it holds a post newer than the owner's last look at it and not written by the owner |
| Dark | The console follows the device's light or dark setting, with the palette of the dark sketch |
| From 900px | The left column holds the same parts in the same order: a Needs you row with its count, Roles, Channels, then System and Archived at its foot. The middle column shows the channel or role picked, and the right the thread |

The top strip of tabs and the Direct, Streams and Work lists of ticket 19 are replaced by this page.

### Inside a channel or a role

A channel reads as a chat (B in the sketch). A role's page is a channel of the same shape, holding the threads between the owner and that role that have no piece of work: one way of reading everywhere. It replaces the running list of posts that page showed.

| Part | Rule |
|---|---|
| Order | One entry per open thread, by when the thread started, oldest at the top, with a line for each day. The page opens at the newest |
| Entry | The mark and name of who started it, the time, and the root post's text, cut at 600 bytes with "Show more". Under it one line: the reply count, the marks of up to three roles that replied, latest first, and the time of the last reply. A thread with no reply has no such line |
| Needs you | An entry the owner owes carries a yellow "needs you" tag beside the name |
| Unread | The reply line is bold with a dot when the thread holds unread posts. When any such entry is off screen, a button reads "<n> threads with new replies" and steps to each in turn |
| Opening | A press on an entry opens the thread, as today |
| Writing | The box at the foot starts a new thread in that channel, or with that role. The role control of ticket 28 is in it. In a channel it sets `work`, and on a role's page `to` that role; `to` with `work` stays refused, so roles are brought in by tag |
| Older | Entries load 30 at a time as the owner scrolls up |
| Row actions | Swipe and long press act on an entry as on a row in ticket 28 |

Rejected: a list of thread titles with previews, newest activity first (A in the sketch). It scans well and keeps what moved on top, and it is the forum page again. The Needs you card and the new-replies button carry what its order gave.

### Role marks

A role has a mark: one glyph from a set the console ships and one colour from the console's palette. A role picks its own with `yard role mark --glyph <name> --colour <name>`; `yard role mark --list` prints both sets. It is an operating setting in the sense of settings.md, stored in the database and changed without a release. No two roles hold the same pair. A role that has picked none gets one from the set by its name, so every role always has a mark, and the owner's mark is fixed. The set starts at 24 glyphs and 8 colours, each colour in a light and a dark value.

Superseded in part by Amendment 2026-12-05 (6): a role may also set a picture, and the mark is what shows when it has none.

### Contract changes

| Where | Change |
|---|---|
| `GET /api/nav` | `works[]` and `general` gain `unread` (threads with unread posts) and `last_at`; `direct[]` gains `unread`, `mark` and `activity`; a new `roles` map of role to `mark` `{glyph, colour}` |
| `GET /api/topics` rows, and `GET /api/direct/{role}`, which now gives `topics` rows of the same shape in place of `posts` | `root_text` (the root's text, to 600 bytes, and `root_more` true when cut), `repliers` (up to three roles, latest first), `unread` (boolean); `order=started` gives rows by the id of the thread's root post, the order threads started (`at` is shown and never sorted on), oldest first within the page, paged by `before` |
| `GET /api/needs-you` rows | `asked_by`, the role whose post the owner owes; `work`, the slug of the root's piece of work or stream, or null, as `topics[].work` in the thread list, so a row names its channel (D-297-3) |
| Reads | The owner's last look at a thread is its `reads` row (topic, newest post seen, when), written by `POST /api/topics/{id}/seen` and only moved forward. A thread is unread when it holds a post newer than its row, or any post when it has no row, that is neither the owner's nor an `event` post, so a thread holding only the owner's post is never unread (D-214-4); the migration seeds a row for each thread that exists at its newest post |
| `yard role mark` | `--glyph`, `--colour`, `--list`; refused with the holder's name when the pair is taken |

### 29. Marks, and what home and a channel need from the reads

Depends on 23.

Done when:
- [ ] `yard role mark` sets, lists and refuses a taken pair or an unknown name; a role with none reads the same derived mark every time (tests).
- [ ] The nav, topics, direct and needs-you reads give the fields above; `unread` follows the owner's last look and ignores the owner's own posts; `order=started` pages by `before` (tests).

### 30. Home as a list of places

Depends on 29 and 28.

Done when:
- [ ] At 390px home shows the header, the Needs you card, Roles, Channels and the bottom bar as ruled; the strip of tabs is gone (test).
- [ ] The card holds at most five rows and "<n> more", and reads "Nothing needs you" when empty (test).
- [ ] Counts, bold names, the session dot and the activity word follow the reads (test).
- [ ] From 900px the left column holds the same parts (test at 1280px). The bar and the column hold no Archived entry (Amendment 2026-12-06 (10)).
- [ ] Light and dark follow the device (tests in both). `console/shots.sh` takes home at 390px in both.

### 31. A channel as a chat

Depends on 29 and 28.

Done when:
- [ ] A channel and a role's page show one entry per thread, open or done (Amendment 2026-12-06 (10)), in started order with day lines, and open at the newest (test).
- [ ] An entry shows the root text, cut with "Show more", and the reply line with count, marks and last time (test).
- [ ] The "needs you" tag, the bold reply line and the new-replies button follow the reads (tests).
- [ ] The box starts a thread in that channel or with that role (test). Older entries load on scroll up (test).
- [ ] `console/shots.sh` takes a channel at 390px in both light and dark.

## Amendment 2026-12-05 (6): pictures

Amendment (5) gave a role a mark from a shipped set and rejected an image. A role, and the owner, may now set a picture. The mark stays: it is what shows for whoever has set none, and while a picture loads.

| Item | Rule |
|---|---|
| Who has one | Each role and the owner. The store keys a picture by the name that posts carry, so a second person or a person's own agents need no other table later |
| Setting | A role: `yard role picture <file>`, and `--clear`. The owner: on the console, More, "Your picture", which takes a file or the camera roll; `POST /api/picture` with the bytes as the body, `DELETE /api/picture`. Each sets only its own |
| What is accepted | PNG, JPEG or WebP by its leading bytes, not by its name or a header; at most 512 KB; between 64 and 1024 pixels a side, read from the file's header. Anything else is refused with the reason (400, `size` for a file over the limit), and nothing is stored. A body over the picture route's body cap (1 MiB) gets the same 400 `size` refusal with the same reason, from its declared length and without keeping the rest of the body, not the generic 413 other routes give. SVG is refused: it is a document that can carry script, and the console would have to trust it |
| Stored | The bytes as sent, in the database, with their type, size, a content hash and when they were set. One per name; setting replaces |
| Served | `GET /api/pictures/{name}?v=<hash>` to a signed-in session only, with the stored type, `X-Content-Type-Options: nosniff`, `Content-Disposition: inline` and a year's `Cache-Control: private, immutable`. Without a picture: 404 |
| Drawn | In a circle, cropped to cover from the centre, wherever a mark is drawn. The console draws the mark when the read gives no picture or the image fails to load |
| Changing | An operating setting, no release. A change writes an event `picture.set` or `picture.cleared`; it posts nothing and starts no role |

Rejected: resizing or re-encoding on the server. It adds an image library to `yardd` to save bytes on a file already capped at 512 KB. Rejected: a picture by URL. The console would fetch from wherever a role names, and the owner's address would go with it.

### Contract changes

| Where | Change |
|---|---|
| `GET /api/nav` | `roles.<name>.picture`: the content hash, or `null`; `owner.picture` the same |
| Writes | `POST /api/picture`, `DELETE /api/picture`: 400 `type`, `size` or `dimensions` |
| Reads | `GET /api/pictures/{name}` |
| `yard role picture` | `<file>`, `--clear` |

### 32. Pictures

Depends on 29.

Done when:
- [ ] `yard role picture` and the two console writes store and clear a picture for the caller's own name only; a wrong type, an SVG, a file over 512 KB and one outside the pixel bounds are refused and store nothing (tests, with a file whose name and bytes disagree).
- [ ] The read serves the bytes with the headers above to a session and refuses a request without one; nav carries the hash (tests).
- [ ] The console draws the picture wherever a mark is drawn and falls back to the mark; the owner's sheet sets and clears one (tests at 390px).


## Amendment 2026-12-05 (7): one layout for every post

The thread drew the owner's posts as bubbles on the right and a role's posts flat on the left. Every post is now drawn the same way, whoever wrote it. Sketch: `console-thread-sketch.html`.

| Part | Rule |
|---|---|
| A post | The writer's picture or mark, the name, the time, then the text at full width. The owner's name reads "You". Consecutive posts by one writer within five minutes show the picture and name once |
| The tick | On the owner's posts, beside the time: grey when stored, blue when picked up by every role that owes (ticket 25). It is no longer under a bubble |
| A question | A card under the asking post's text, edged in yellow while the owner owes: the question, the recommendation, and the answers as buttons, each with its one-line consequence (ticket 28). Answered, the edge goes and the card shows the answer chosen |
| Header | Back, the title, a line with the channel and the members, and More (ticket 28) |
| Days | A line for each day between posts |
| Activity | The activity line of ticket 25 sits after the last post |
| Colour | As on home: yellow for what the owner owes, the marks, and nothing else. An event line is small and grey, centred |

Rejected: bubbles for the owner's posts. They make the owner's posts easy to find, and they assume two sides. A channel may come to hold more than one person, a long post or a table is squeezed into part of the width, and the channel page already draws the owner's thread starters like everyone else's.

### 33. One layout for every post

Depends on 28, 25 and 29.

Done when:
- [ ] A post by the owner and a post by a role are drawn by the same code path, with picture or mark, name, time and full-width text; posts by one writer within five minutes group (test).
- [ ] The tick is beside the time on the owner's posts in both states (test).
- [ ] A question card shows the yellow edge while owed and the chosen answer after (test).
- [ ] Day lines, the header line and the activity line are placed as ruled (test). `console/shots.sh` takes a thread at 390px in light and dark.

## Amendment 2026-12-05 (8): cards

Sketch: `console-cards-sketch.html`.

| Card | Rule |
|---|---|
| An answered question | Replaced by "Answered" in Amendment 2026-12-07 (20)'s question card: the card folds to one row, a tick, the question, the chosen option and "Show", which unfolds the whole card. No yellow edge |
| Confirm what you said | The card for a `pending` record of identities.md section 4a, from `recorded_answers[]`, with five facts and no separate title: what was asked (`asked`), which leads the card; the owner's words as recorded (`text`); what it covers (`covers`); how long it lasts (`life`, with `until` or `ends_when`); and the role that recorded it (`role`). When the record has `keep_list`, the covers line ends with it: "<covers>. Keep list: <item>."; with none, nothing is drawn for it (D-284-1). "Confirm" and "Not what I said", which retracts the record |
| Permission | The card for a `permission` post (harness.md, Amendment 2026-12-05): "<Role> wants to run a command", the role's `reason` as plain text under "<Role> says", the harness tool and its input, cut at 2,000 bytes with "Show all", and how long it has waited. The input is text a model wrote: it is drawn as plain text in a code block, escaped, and never passes through the Markdown renderer, so nothing in it can show as bold, a link or a control. When secret removal took values out, the card says "<n> values hidden: Allow runs the full command". "Allow once" and "Deny"; Deny opens a one-line note, which may be empty. When the same tool and input was asked before in the last 7 days the card says "Asked <n> times this week. A standing rule is yours to add in the harness's settings", and offers no control for it |
| A permission answered or expired | The card stays in the thread without its buttons, reading "Allowed <time>", "Denied <time>" with the note, or "Not answered <time>", which is not shown as a deny. A thread with an expired card stays in Needs you until the owner opens it |
| Where they show | In the thread, and the thread is in Needs you while the card waits. A permission card sorts first in Needs you |

### Contract changes

| Where | Change |
|---|---|
| Writes | `POST /api/permissions/{id}`, `{"answer": "allow" or "deny", "note": "..."}`: a session write. 409 `answered` when it is answered or expired |
| Reads | A `permission` post carries `permission`: `{id, tool, reason, input, input_more, hidden, asked_at, expires_at, state: waiting, allowed, denied or expired, note, asked_before, answered_at}`: `input` is cut at 2,000 bytes with `input_more` true, `hidden` counts the values secret removal took out, `asked_before` counts the same tool and input asked in the 7 days before this request, and `answered_at` is null while it waits |
| Reads | `GET /api/permissions/{id}`: `{id, input}`, the whole input with secret removal applied, for the card's "Show all" when `input_more` is true; 404 for no such request. The card draws the 2,000 bytes the thread carries until the owner presses "Show all" |
| Reads | An answered question's post carries `answer` with the chosen option's id; every option stays in `options` |

### 34. Answered questions and the confirm card

Depends on 33 and Identities 20.

Done when:
- [ ] An answered question folds to one row, as Amendment 2026-12-07 (20) "Answered" gives it: a tick, the question, the chosen option, and Show, which unfolds the whole card; no yellow edge (test). This replaces the earlier "rest dimmed and inert" form.
- [ ] The confirm card shows the five facts and both buttons act as ruled (test at 390px).

### 35. The permission card

Depends on 33 and H12.

Done when:
- [ ] ~~The write answers a waiting request once and refuses a second answer; only a console session may call it (tests).~~ Struck by D-283-1 answer 3: H12 builds and tests the write.
- [ ] The card shows the role, its reason, tool, input, wait and the asked-before line; a long input is cut with "Show all" (test).
- [ ] An input holding `**rm**`, a Markdown link and `<button>` shows each literally (test). A request with removed values shows the hidden line (test).
- [ ] Allow once, and Deny with and without a note, send the write; the answered and expired cards read as ruled, and an expired one keeps its thread in Needs you until opened (tests).
- [ ] A waiting permission card sorts first in Needs you (test). `console/shots.sh` takes the three cards at 390px.

## Amendment 2026-12-05 (9): notifications

console-cards.md said notifications "come with the app". The console is installed on the owner's phone from the browser, and an installed web page can receive push notifications, so they are built now, for the page. This replaces that line. What decides what is sent, and to which device, is in `yardd` and serves a later app unchanged.

The browser facts below are from the platforms' documentation and have not been run here. Ticket 37 starts by confirming them on an installed console on an iPhone, and reports before building if one differs.

### What is sent

| Sent | Not sent |
|---|---|
| A permission card starts waiting | A reply or any post that leaves the owner owing nothing |
| A thread enters Needs you: a question to the owner, a post that tags the owner, a record to confirm | Anything in a muted thread, except a permission card |
| A post of kind `alert` to the owner or to all | An `event` line |
| | A post the owner wrote |

Each of the three kinds has a switch in the console, under More, "Notifications". All three start on. A fourth, "Every reply in my threads", starts off.

| Item | Rule |
|---|---|
| Words | The title is the role's name. The body is the thread's title, cut at 120 bytes; for a permission card it is "wants to run a command". The post's text, the command and a card's fields are never in a notification |
| Opening | A press opens the thread. A notification has no buttons: Allow and Deny are pressed on the card |
| One per thread | A newer notification for a thread replaces the older one on the device. At most one is sent per thread in 60 seconds, a permission card excepted |
| Console in view | A device whose installed console has been in view in the last 15 seconds is sent nothing: the page already shows it. Only that device is skipped; a tab open on a laptop does not silence the phone |
| Count on the icon | The installed console sets its icon's badge to the Needs you count, and clears it at zero |
| After the fact | A notification is not taken back when the owner answers on another device |
| Quiet times | None of yard's own. The phone's focus and schedule settings do this already |

### How

- The console gains a service worker and, where it lacks one, a web app manifest. Notifications are offered only in the installed console; in a browser tab the sheet says to add Yard to the Home Screen first.
- "Turn on" is a press, since a device grants permission only to one. It asks the device for permission and registers a push subscription, which the console sends to `yardd` with a label for the device. "Turn off" removes it. A device is listed in the sheet with its label and when it was last sent to, and any can be removed. "Send a test" sends one.
- `yardd` sends by Web Push: an HTTPS request to the subscription's endpoint with the payload encrypted to that device's key, so the push service that carries it cannot read it. It signs requests with a key pair it creates on first use. The private half is a file of mode 0600 in `yardd`'s key directory, beside its other keys and not in the database, so a copy of the store for a backup or a move carries no secret of this kind. It is never printed, exported or sent. A store moved to another host without the file gets a new pair there, and each device subscribes again.
- `yard push rotate` (admin) makes a new pair and removes every subscription; each device turns notifications on again. It is the answer to a leaked key.
- Sends run on a task of their own with a 10-second limit on each request. A push service that is slow or never answers delays no pass, no post and no read.
- An endpoint is accepted only when it is `https` on port 443 and its host equals, exactly and not by suffix, one in `[console] push_hosts`, default `web.push.apple.com`, `fcm.googleapis.com` and `updates.push.services.mozilla.com`. A send follows no redirect. `yardd` therefore calls no address a page hands it.
- Each send sets `Urgency` and `TTL`: `high` and the time left before it expires for a permission card, so a phone that comes online late is not shown a dead card; `normal` and four hours otherwise. A 429 is retried after the time its `Retry-After` gives. A 404 or 410 is "gone".
- The encryption and the request signing use an existing implementation of the two standards (RFC 8291 and RFC 8292), not one written here.
- Every push that reaches a device shows a notification. A browser withdraws a subscription whose pushes are handled silently, so everything that holds a notification back happens in `yardd` and the service worker never drops one.
- A subscription belongs to the console's origin and to the key pair it was made with. A change to the console's host name or port, or a new key pair, ends every subscription, and each device turns notifications on again. System shows the public key's fingerprint and when the pair was made, so a change is seen.
- The push service is told a contact for the sender. It is `[console] push_contact`, a kept setting with no default, holding a `mailto:` address or an `https` URL, which need not be personal. It goes to Apple, Google and Mozilla, so setting it is the owner's step: no role fills it in. Notifications cannot be turned on until it is set, and the console's own host name is never sent in its place.
- A push service's "gone" answer removes the subscription. Another failure is retried three times over five minutes. System shows a trouble line while a device's sends are failing.

Ruling D-287-1 (ticket 36) settles two points the rules above left open:

- The payload is the role, the title and the thread's id, and nothing else. The id is an identifier, not content: it is the notification's tag, so a newer one for a thread replaces the older, and its link, so a press opens the thread. An alert to all, which is in no thread, is sent with its headline and no id. So is a record to confirm that names no thread: its title names its ticket, never the owner's words. A record in a thread is sent with the title that thread was opened with.
- "Send a test" sends one notification to every listed device and skips every rule: the switches, mute, the 60-second rule and the in-view rule. Its role is `yard`, its title "Test notification", and it has no thread id.

Rejected: an outside notification service. Thread titles would pass through a third party in the clear. Rejected: the post's text in the notification. A lock screen is read by whoever holds the phone. Rejected: waiting for a native app. A permission card, and every question, expires or sits unseen until the console is opened.

### Contract changes

| Where | Change |
|---|---|
| Writes | `POST /api/push/subscriptions`, `{"endpoint", "keys": {"p256dh", "auth"}, "label"}`: 400 `host` when the endpoint's host is not listed, 409 `contact` when `push_contact` is unset. `DELETE /api/push/subscriptions/{id}`. `POST /api/push/test`. `POST /api/push/settings`, `{"permission", "needs_you", "alerts", "replies"}` |
| Reads | `GET /api/push`: the public key, its fingerprint and when it was made, whether the contact is set, the settings and the devices `{id, label, added_at, last_sent_at, failing}`; the fields are in GET /api/push below |
| Requests | A console with a subscription sends `X-Yard-Visible: <subscription id>` on a poll while its page is in view |
| Config | `[console] push_hosts`, `[console] push_contact`: kept settings |
| Store | `push_subscriptions` and the four switches. The key pair is a file, not a row |
| `yard push` | `rotate` |
| Events | `push.subscribed`, `push.removed`, `push.failed` (device, status) |
| `system` | `trouble[].kind` gains `push` |

### GET /api/push

The notification sheet and System's notifications card (ticket 37). Fixture: `fixtures/push.json`. Read by a signed-in session or not, as every read; the private half of the key is never in it.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `public_key` | string | The public half of the key pair, uncompressed and base64url: the console's `applicationServerKey` | the key file |
| `key_fingerprint` | string | The SHA-256 of the raw public key: its first 16 hex digits in four groups of 4, separated by spaces (`3f9a 0c41 d27e 88b5`), as `yardd` and `yard push rotate` print it (D-288-1). System shows it, so a new pair is seen | the key file |
| `key_made_at` | string | When the pair was made, RFC 3339 in UTC (`2026-12-11T14:20:05Z`) (D-288-1) | the key file's time |
| `contact` | boolean | Whether `[console] push_contact` is set; while it is not, "Turn on" is refused 409 `contact` | config |
| `settings.permission`, `settings.needs_you`, `settings.alerts`, `settings.replies` | boolean | The four switches | `push_switches` |
| `devices[].id` | integer | The device; `DELETE /api/push/subscriptions/{id}` removes it, and a console it belongs to sends it in `X-Yard-Visible` | `push_subscriptions` |
| `devices[].label` | string | The name the owner gave it when turning notifications on: 1 to 40 characters, filled in from the browser (`iPhone, Safari`, or `This device`) (D-288-1) | as above |
| `devices[].added_at` | ms | When it was subscribed | as above |
| `devices[].last_sent_at` | ms or null | When a notification last reached its push service; null before the first | as above |
| `devices[].failing` | boolean | Its sends are failing and being retried | as above |

The sheet ("Notifications", on System until Settings is built): in the console added to the Home Screen, a label field and "Turn on", or "Turn off" for the device this browser turned on; in a browser tab, how to add Yard to the Home Screen in its place. Then where the contact goes (to Apple, Google and Mozilla, whose services carry the notifications), the four switches, each device with Remove, and "Send a test". The installed console sets its icon's badge to `nav.needs_you` and clears it at zero. Its service worker (`/sw.js`) shows a notification for every push: the role's name as its title, the thread's title as its body, the thread's id as its tag, and a press opens `#needs/topic/<id>`; a push it cannot read shows "Something new in Yard" and opens Needs you.

### 36. Notifications are sent

Depends on 23.

Done when:
- [ ] The subscription writes store and remove a device, refuse an unlisted host and refuse while `push_contact` is unset (tests).
- [ ] Each sent case sends and each not-sent case does not, by the switches, mute, the 60-second rule and the in-view rule, which skips only the device in view (tests against a fake push service that decrypts).
- [ ] An endpoint on another host, a suffix of a listed host, plain `http` or another port is refused, and a redirect is not followed; `TTL`, `Urgency` and `Retry-After` are as ruled (tests).
- [ ] The payload holds the role, the title and the thread's id, and nothing else, and is encrypted to the device's key; a permission card's command is not in it (tests).
- [ ] A push endpoint that never answers leaves posting and the console's reads unaffected, and the send ends at its limit (test).
- [ ] The key pair is created once, as a 0600 file outside the database, and its private half appears in no read, log, event or store row (test). `yard push rotate` makes a new pair and removes every subscription (test). A "gone" answer removes the device; other failures retry and raise the trouble line (tests).

### 37. Notifications in the installed console

Depends on 36.

Done when:
- [ ] Owner step, which no lane can do: the ticket parks for the owner to try an installed console on their iPhone. A note in the PR then states what it does: that push needs the Home Screen install, that a press opens the thread, that permission is asked from a press, that a newer notification for a thread replaces the older, and that the badge shows. If a newer one does not replace, the 60-second rule stands alone and the note says so. Built only where it matches.
- [ ] The sheet turns notifications on and off, lists and removes devices, holds the four switches and sends a test (tests).
- [ ] The service worker shows a notification for every push it receives, with the role and title, and a press opens that thread in the console (tests, with a push it cannot parse still showing one).
- [ ] The sheet says where the contact goes, and System shows the key's fingerprint (tests).
- [ ] The icon's badge follows the Needs you count (test). In a browser tab the sheet explains the install (test).

## Amendment 2026-12-06 (10): Done, hidden channels, and two columns with a rail

Three changes, each replacing a rule above where the two differ.

### Done replaces Archive

Archive did three things: it took a thread out of the list, it ended what anyone owed in it, and it locked it. A channel now reads as a chat, where an old thread scrolls away by itself, so the first is not needed and the third only made Unarchive necessary. What is left is the second.

| Item | Rule |
|---|---|
| Done | The control that was Archive reads "Done", with a tick, everywhere it stood: a thread's header, the More sheet, a swipe left on a row or an entry, and a row's hover controls. One press, no confirm. It is the board's close, `POST /api/topics/{id}/close`, unchanged: nobody owes in the thread and it leaves Needs you. A line at the foot says "Done" with "Undo" for 8 seconds; Undo reopens |
| Where a done thread is | Where it was. A channel and a role's page draw one entry per thread, open or done, in started order. A done entry is dimmed and reads "Done" beside the name; it is never unread and never carries the "needs you" tag. A thread closed by anyone, a role or `yardd`, is drawn the same way |
| Opening a done thread | It opens as any thread. Its header says "Done" and offers "Reopen" where Done stood. A question that was open at the close is drawn without answer buttons |
| Replying | The owner's reply to a done thread reopens it and posts, in one write: the reopen's event, then the reply. The event reads "The owner reopened this thread", which replaces "The owner unarchived this thread" everywhere. A role's reply to a closed thread is refused as today; a role reopens first, with its reason |
| After a reopen | Only a question that was open at the close is owed again. Tags, addressed posts and answer hand-offs pending at the close stay cleared, and the fold does not run over the old posts again. The idle clock, where it is set, starts from the reopen |
| A role's reopen | `yard topic reopen <post> --why <text>`: `--why` is required and an empty one is refused. The event reads "<Role name> reopened this thread: <why>" |
| A role's rename | The event reads "<Role name> renamed this thread from <old>" |
| Several roles on a new thread | With two or more roles in `to`, the root is addressed to `all` and each role is tagged, is a member and owes; the thread is in its channel and on no role's page. A list of one role is the string form. A role named twice counts once; an empty list is 400 |
| The Archived list | Removed from the left column, the bottom bar and the phone's lists. The bottom bar holds Home, System and the new-thread button. `GET /api/topics?state=closed` stays for other readers |
| The idle sweep | `[console] idle_close_days` defaults to 0, which is off. The setting stays for an install that wants it |

Rejected: keeping Archive with its list. It is the habit of a list of threads carried into a chat, and it needs Unarchive, a second list and a sweep to hold it up. Rejected: removing the action and adding nothing, because the only way to clear a thread from Needs you would be to reply to it. Rejected: a Done that leaves the board's topic open and only hides it from Needs you. Closing is what stops a role being started for the thread and what ends a role's commitment on it, and a second state beside it would have to repeat both.

### A hidden channel

| Item | Rule |
|---|---|
| Hide | A channel's header has "Hide" under More. The channel leaves the Channels list and its threads leave every count. It stays stored, and every read of it works as before |
| What still reaches the owner | A thread in a hidden channel that the owner owes is in Needs you and sends its notification, as from any channel. Nothing else brings the channel back: a new post in it does not |
| Finding it | "Hidden channels" is a row at the foot of Channels while any is hidden. It lists them by latest post; a press opens the channel, whose header then offers "Show in sidebar". Search, when it is built, finds a hidden channel and its threads |
| A finished piece of work | `yardd` hides its channel when the work finishes. This replaces "it is under Archived" |
| Which | A piece of work or a stream. General and a role's page cannot be hidden |
| Stored | On the work, by `yardd`, so every device agrees |

Rejected: a hidden channel that returns on any new post. A channel that keeps coming back is not hidden, and Needs you already carries what asks for the owner. Rejected: hiding kept on the device, because the page and the app would disagree.

### Two columns and a rail, from 900px

The three columns of Amendment (5) and of "Screen" are replaced. A channel is a chat on every device, and a third column showed a list of threads beside it.

| Item | Rule |
|---|---|
| Columns | The left column, as ruled, and one main column showing what is picked on the left: a channel, a role's page, Needs you, System, or Hidden channels. Prose in the main column keeps the 72-character measure |
| Needs you | The main column lists every thread the owner owes, one row each as on the home card, with no limit of five |
| The rail | A press on an entry or a row opens that thread in a rail on the right, 440px wide, and marks the entry (`aria-current="true"`). The rail holds the thread's header, posts and reply box. It closes with its close control or Escape, and the main column takes the width back |
| Moving about | The rail keeps its thread while the owner picks another place on the left. It changes only when another thread is opened or it is closed |
| Narrower windows | From 900px to 1099px the rail covers the main column and the left column stays. Under 900px nothing changes: the thread covers the screen |
| The address | The place and the open thread are both in the address, so a reload or a link restores both |
| System | Fills the window beside the left column as a grid of cards. An open rail is not drawn while System shows; its thread is kept, in the address too (`#system/topic/10`, with `?solo=1` when it was by itself, so a reload of System keeps it), and the rail is back, in that state, when the owner picks another place |

Rejected: a middle column of threads with the thread beside it. It scans well, and it is the list again; the owner asked for the shape of a chat with a thread that comes and goes.

### Contract changes

| Where | Change |
|---|---|
| Writes | `POST /api/topics/{id}/reply` from the owner on a closed topic reopens it and posts in one transaction, in place of 409 `closed`. `POST /api/topics/{id}/reopen` reopens, by the owner for any closed topic and by a member role through `yard topic reopen`. Every other write on a closed topic is refused as before |
| Writes | `POST /api/works/{slug}/hidden`, `{"hidden": true}` or `false`, a session write: 404 for an unknown work, 400 `general` for General |
| Reads | `GET /api/nav`: each `works[]` row gains `hidden`; a hidden row's `unread` is 0. `needs_you` counts a hidden channel's threads as before |
| Reads | The topics of a channel and of `GET /api/direct/{role}` include closed ones, each with `state`; they page 30 at a time by the root's id |
| Events | The reopen event's text for the owner is "The owner reopened this thread" |
| Config | `[console] idle_close_days` defaults to 0 |
| Board | A work gains `hidden`; `yardd` sets it when the work finishes |
| `yard work` | `hide <slug>` and `show <slug>`, by `owner` |

### 38. Done in place of Archive

Depends on 26 and 31.

Done when:
- [ ] The owner's reply to a closed topic reopens it and posts in one transaction, with the event before the reply; a role's reply is still refused (tests).
- [ ] The reopen event reads "The owner reopened this thread"; `idle_close_days` defaults to 0 and the sweep does nothing at 0 (tests).
- [ ] A channel's and a role's reads include closed topics with `state`, paged (test of 45 topics, open and closed).
- [ ] The control reads "Done" in the header, the More sheet, the swipe and the hover controls; the foot line says "Done" with Undo for 8 seconds (tests at 390px and 1280px).
- [ ] A done entry is drawn dimmed with "Done", is never unread and never tagged; a done thread's header offers Reopen and its open question has no buttons (tests).
- [ ] No Archived entry in the left column, the bottom bar or the phone's lists; no Archive or Unarchive wording is left in the page (test over the page's text).

### 39. Hidden channels

Depends on 30.

Done when:
- [ ] The hidden write stores the flag on the work and refuses General; `yard work hide` and `show` do the same (tests).
- [ ] `yardd` hides a work's channel when the work finishes (test).
- [ ] A hidden channel is not in Channels and adds to no unread count; a thread in it that the owner owes is in Needs you and its notification is sent; a new post in it does not show it again (tests).
- [ ] "Hidden channels" shows only while one is hidden and lists them; a hidden channel opened from it offers "Show in sidebar" (tests at 390px and 1280px).

### 40. Two columns and a rail

Depends on 30, 31 and 38.

Done when:
- [ ] At 1280px the page shows the left column and one main column; a press on an entry opens the thread in a 440px rail and marks the entry; the close control and Escape close it (tests).
- [ ] The rail keeps its thread when another place is picked on the left (test).
- [ ] At 1000px the rail covers the main column and the left column stays; at 390px nothing changes (tests).
- [ ] Needs you in the main column lists every owed thread (test with seven).
- [ ] The place and the open thread are restored from the address after a reload (test). `console/shots.sh` takes a channel at 1280px with the rail closed and open.

## Amendment 2026-12-06 (11): search

Nothing found an old thread but scrolling, and Amendment (10) leans on search: a done thread stays in its channel and a hidden channel is out of sight.

| Decision | Chosen | Rejected |
|---|---|---|
| What a result is | One row per thread, with its best matching line and a count of matches | One row per post: one busy thread fills the list, and a thread here has a title the owner knows it by |
| Narrowing | Three chips: kind, place, and who wrote it | Words only, which cannot ask what one role said; typed filters such as `from:`, which are awkward on a phone |
| What is searched | Threads and tickets now. Each result has a kind, so pull request titles and session logs (harness.md, section 3) are added later as a kind each | Everything at once. Events are not a kind: they are many and are read by a role's query, not by eye |

### What is searched and how

| Item | Rule |
|---|---|
| Threads | A thread's title and the text of each post in it that is not an `event`. Open and done threads, muted ones, and threads in hidden channels |
| Tickets | A ticket's id, title and body, open or closed |
| Words | Every word of the query must be in the thread or the ticket; the last word matches the start of a word, so results follow typing. Case and accents are ignored. Punctuation separates words; nothing in the query is an operator |
| Bounds | A query is 2 to 200 bytes after trimming. A shorter one returns nothing and is not an error; a longer one is 400 |
| Order | Results whose title holds every word come first, then the rest; each group by latest activity, newest first. 20 to a page |
| The index | A full-text index in the store, written in the same transaction as the post, the title or the ticket it covers, and built from the existing rows when the store is upgraded |

### On screen

| Item | Rule |
|---|---|
| Where | Under 900px, a search row at the top of home; a press opens search over the whole screen with the box in focus. From 900px, "Search" in the left column and the shortcut Command-K (Control-K off the Mac) open a panel 640px wide at the top of the window |
| Chips | Under the box. Kind: All, Conversations, Tickets. In: a channel, General or a role's page. From: a role or the owner. In and From describe posts, so with either set only conversations show. Opened from inside a channel or a role's page, In starts set to it; one press clears a chip |
| A thread's row | The title; its place, with "Done" or "Hidden" where that holds; the best matching line as "<Sender>: <text>", cut to 140 bytes around the first match; "<n> matches" above one; the time of its latest post. Matching words are bold |
| A ticket's row | Its id and title, its state, and the matching line of the body when the title does not hold the words |
| Opening | A thread opens at its first matching post (in the rail from 900px), with the words marked and a control that steps to the next and the previous match and reads "2 of 4". A ticket opens its page |
| Keys | From 900px, Up and Down move through the rows, Return opens, Escape closes the panel and returns focus to where it was |
| While typing | The page asks 200 ms after the last key and drops an answer to an older query |
| Nothing found | "No threads or tickets match", and which chips are set |

### Contract changes

| Where | Change |
|---|---|
| Reads | `GET /api/search?q=<words>&kind=<topic or ticket>&in=<work slug, "general" or "role:<name>">&from=<role or "owner">&before=<cursor>`. Returns `{"results": [...], "next_before": <cursor or null>}`. 400 `kind`, `in` or `from` for a value it does not know |
| Reads | A `topic` result: `{"kind": "topic", "id", "title", "place": {"kind": "work", "general" or "role", "name", "slug", "hidden"}, "state", "muted", "matches": <count>, "line": {"post", "sender", "text", "at"}, "last_at", "in_title": <bool>}` |
| Reads | A `ticket` result: `{"kind": "ticket", "id", "title", "state", "line": <text or null>, "last_at", "in_title"}` |
| Reads | `GET /api/topics/{id}?q=<words>` adds `"matches": [<post id>, ...]`, oldest first |
| Store | The full-text index over posts, titles and tickets |

Search is a read like the others: it needs what they need and no more.

### 41. Search: the index and the read

Depends on 39.

Done when:
- [ ] The index is written with each post, title change and ticket write, in the same transaction, and is built from the existing rows on upgrade (tests, with an upgrade test over a store that holds posts).
- [ ] `GET /api/search` returns the two shapes; every word must match and the last matches a prefix; case and accents are ignored; an `event` post is not searched; a query under 2 bytes returns nothing; operators and quotes in a query are plain text (tests, including a query of punctuation only).
- [ ] `kind`, `in` and `from` narrow as ruled, and `in` or `from` leaves tickets out; an unknown value is 400 (tests).
- [ ] Title matches come first, then latest activity; paging by `before` walks 45 results with none missed or repeated (test).
- [ ] A done thread, a muted one and a thread in a hidden channel are found, with `state` and `place.hidden` set (test).
- [ ] `GET /api/topics/{id}?q=` lists the matching posts (test). The fixtures hold a search answer.

### 42. Search in the page

Depends on 41 and 40.

Done when:
- [ ] At 390px the search row opens search over the screen; at 1280px Search and the shortcut open the panel; Escape closes it and focus returns (tests).
- [ ] The three chips narrow as ruled; In starts set when opened from a channel or a role's page (tests).
- [ ] A thread's row and a ticket's row hold what is ruled, with the matching words bold; the row is cut around the match (tests).
- [ ] Opening a thread scrolls to the first match, marks the words and steps through matches with the count; at 1280px it opens in the rail (tests).
- [ ] The page asks 200 ms after the last key and an older answer arriving late is dropped (test). Up, Down and Return work the list (test).
- [ ] `console/shots.sh` takes search at 390px and at 1280px.

## Amendment 2026-12-06 (12): files on a post

A post was text only. A role that made a chart, a mock or a page of its own had no way to hand it to the owner through yard, and the owner had no way to show a role a screenshot. Amendment (6) gave each name a picture; this gives a post files.

| Decision | Chosen | Rejected |
|---|---|---|
| How a role shows the owner a view it built | It attaches a file: an image, or a page of HTML the owner opens | A set of components a role fills in, which runs out of ways to draw; a script that draws inside the console, which is a large build with no use that asks for it yet |
| How a page of HTML is opened | In the browser, sealed from the console by a header on the response | Drawn inside the console's own page, where its script would act as the owner |

### Rules

| Item | Rule |
|---|---|
| Who attaches | A role: `yard post ... --file <path>`, repeated. The owner: a control in the reply box and the new-thread box, which takes a file, a photo or a pasted image |
| How many, how large | At most 10 files on a post and `[console] file_max_bytes` each (default 10 MB). A post over either is refused whole, with the reason, and nothing is stored. `files/` holds at most `[console] files_max_total_bytes` (default 5 GB), and an upload is also refused when it would leave the disk under the floor the disk check uses. System and `yard settings` show the total in use |
| What is accepted | The kinds in `[console] file_kinds`. Default: PNG, JPEG, WebP, GIF and PDF, each told by its leading bytes whatever its name; and the text kinds HTML, SVG, Markdown, CSV, JSON and plain text. A text kind must be valid UTF-8 with no NUL byte, and which one it is comes from the end of its name (`.html`, `.htm`, `.svg`, `.md`, `.csv`, `.json`); any other name is plain text. A name never makes a file an image or a PDF, and bytes that are an image are an image under any name. Bytes that start with an image signature but whose header gives no width and height are kept as the kind `other`, which `file_kinds` does not list and which is always taken: it is served as a download, never as an image (D-318-3). The name is kept for show, at most 120 bytes, with any path removed |
| Stored | The bytes as sent, as a file in `files/` beside the database, named by its content hash, and a row holding the post, the name, the kind, the size and the hash. The same bytes attached twice are stored once. A file is never run or unpacked by `yardd`. A copy of the store is the database and `files/` together. The backup keeps one `files/` in `backup_dir` beside its copies of the database, brought level after each copy: a hash it lacks is copied in, and one gone from the live `files/` is removed (D-318-1, 2). There is no move command: a move by hand copies the database and `files/` both, and `yard doctor` shows what a move left behind |
| An image | Drawn in the post under its text, at most 360px tall and the post's width, loaded when it nears the screen. A press opens it at full size. Several images sit in a row that wraps |
| Any other file | A row under the text: a sign for its kind, its name and its size. A press opens the viewer in a new tab; for a PDF the viewer starts the download |
| Served | `GET /api/files/{id}` to a signed-in session only, with the stored kind and never one taken from the upload, `X-Content-Type-Options: nosniff`, `Cache-Control: private, immutable` and a `Content-Disposition` that names the file. An image is `inline`. A PDF is an `attachment`. A text kind is served only into the viewer's frame, which the request shows by `Sec-Fetch-Dest: iframe` and `Sec-Fetch-Site: same-origin`; any other request for it is answered 303 to the viewer. It carries `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' <hosts>; style-src 'unsafe-inline' <hosts>; img-src data:; font-src data: <hosts>; report-uri /api/files/blocked`, where `<hosts>` is each host of `[console] file_script_hosts` as `https://<host>`. The media type is `text/html` for HTML, `image/svg+xml` for SVG and `text/plain; charset=utf-8` for every other text kind; SVG is a text kind, served only into the viewer's frame. An image or a PDF carries `Content-Security-Policy: default-src 'none'; sandbox` (D-318-1, 3). `other` is `application/octet-stream`, an `attachment`, under the same policy (D-318-3) |
| The viewer | `GET /files/{id}`, to a signed-in session: a page from `yardd` that holds the file's name and, for a text kind, one frame, `sandbox="allow-scripts"`, showing the file. The viewer's own policy is `default-src 'none'; style-src 'unsafe-inline'; frame-src 'self'`, so the frame can be sent to no other address. The guarantee that a file reaches nothing rests on three rules yard sets, and a browser that changes how it reads one of them is checked against that rule: the viewer's header `frame-src 'self'`, the only rule that keeps the frame from navigating itself, by a link or its own address, to another host (a sandboxed frame may navigate itself, and `navigate-to` never shipped); the file's own header policy, `default-src 'none'` with only the listed hosts, which stops its loads, fetches and connections; and the frame's sandbox, `allow-scripts` alone, with no `allow-top-navigation*`, `allow-popups*`, `allow-forms` or `allow-same-origin`, which stops the top window's address, new windows and forms. The browser test runs in full Chrome and in chrome-headless-shell, and CI fails it if either is missing (t-402). For a PDF it holds the name and starts the download. Without a session it shows the passkey sign-in and then does the same |
| What the seal does | The file runs in the frame with an origin of its own. Its script runs. It cannot read the console's cookies or storage, cannot read an answer from the console, and a write it sends carries no console `Origin` and is refused by the rule every write already follows. It cannot fetch or post, open a window, submit a form, or move its frame or the tab to another address. It may load scripts, styles and fonts from the listed hosts and nothing else. A page a role writes therefore holds its own data, and shows what was true when it was made |
| What the seal does not do | A request to a listed host has an address the page chooses, so a page can put what it shows into that address and the listed host receives it. Nothing reaches a host that is not listed. Each host added to the list is one more place a page can send to; an empty list closes this |
| The listed hosts | `[console] file_script_hosts`, a kept setting: a list of bare host names, matched exactly, `https` only. A bare host name is ASCII with two labels or more, each 1 to 63 characters of `a-z`, `0-9` and `-`, not starting or ending with `-`, at most 253 characters, with a last label that is not all digits; uppercase, a trailing dot, a single label, an IP address, non-ASCII, an empty entry, white space, a wildcard, a port, a scheme or a path stops `yardd` at start, with the reason (D-318-1, 4). It ships holding one public library host, `cdnjs.cloudflare.com`; an empty list lets a page load nothing. When a page is stopped from loading something, the browser tells `yardd`, which writes the event `file.blocked` with the host and the file, so the list is grown from what pages were found to need |
| Opened from the app | The app opens the viewer's address, `<origin>/files/<id>`, in the system's browser, for a text kind and a PDF alike. No address carries a permission |
| A role reads one | `yard read` lists a post's files as `{id, name, kind, size}`; `yard file get <id> --out <path>` writes the bytes. A role may get a file of any post it may read |
| How a role's file travels | On the socket a role already uses, in chunks: `file begin` with the name and size, `file chunk` with at most 512 KiB each, in order, and `file end` with the hash, which `yardd` checks. `yard file get` reads by id, offset and length. An upload not ended within an hour is dropped: `yardd` sweeps each tick, and a read of one past its hour is refused before the sweep. `file begin` and each `file chunk` check the total and the disk floor, counting what open uploads declared and have not yet written, so an upload never ended cannot fill the disk. Each `file chunk` is one write transaction from the upload's lookup to the append, so two chunks at one offset cannot both be taken. `yard post --file` uploads every file first and posts only when all were taken; on a refusal it prints the reason and posts nothing (D-318-1, 1) |
| Removing | The owner may remove a file from any post, and a role from its own: the row stays with `removed: true`, the file is no longer served, and the post reads "<name> was removed" in its place. The bytes stay on disk |
| Deleting bytes | Only `yard file purge`, run by the owner: it lists the hashes that no row uses, counting neither a removed row nor a dropped one but counting an upload still waiting for its post, each with its own size in the text and in the JSON (`hashes: [{hash, bytes}]`), and deletes them on `--yes`. Nothing deletes bytes on a timer |
| A missing file | When a row's bytes are not on disk, as after a restore of the database alone, the read marks the file `missing`, the post shows "<name> is missing", and `GET /api/files/{id}` is 404. `yard doctor` lists missing hashes and hashes no row uses |
| Search, notifications | A file's name is searched with its post's text; its contents are not. A notification does not mention files |
| Changing | The size and the kinds are operating settings; none of the three needs a release |

Rejected: serving files from a path the session cookie does not reach. A file must be served only to the owner, so the request that opens it needs the session; what the sealed page may not do is covered by the seal, and ticket 43 tests it in a browser. Rejected: storing the bytes in the database, as pictures are. A picture is at most 512 KB and there are a handful; files are larger and many, and they would be copied with every backup of the store. Rejected: letting a sealed page reach any host, because a script it borrowed could send what the page shows elsewhere. Rejected: no network at all, because a page would have to carry every library it uses, which is not how such pages are written. Rejected: opening a page a role wrote as a tab of its own. A tab may always be sent to another address, and the address can carry what the page shows; inside the viewer's frame it cannot. Rejected: an address that carries its own permission for the app to hand the browser; it would sit in the browser's history and work for whoever held it. Not designed: a page that reads yard while it is open. It needs a read-only way in for that one file, and nothing asks for it yet.

### Contract changes

| Where | Change |
|---|---|
| Writes | `POST /api/files`, a session write with the bytes as the body and the name, percent-encoded UTF-8, in `X-Yard-File-Name`: returns `{"id", "name", "kind", "size"}`. 400 `kind`, 413 `size`. The row of a file not put on a post within an hour is dropped; its bytes wait for a purge |
| Writes | `POST /api/topics`, the reply write and the answer write take `"files": [<id>, ...]`: 400 `files` for more than 10, an unknown id, or one already on a post |
| Writes | `DELETE /api/files/{id}`. `POST /api/files/blocked` takes the browser's report. It needs no session and is outside the `Origin` rule, because the frame that sends it has no origin; it accepts only a report whose blocked address and whose file id parse, of at most 4 KB, stores the host and the file and nothing else from it, and writes at most one event a minute for a file |
| Reads | `posts[].files`: a list of `{"id", "name", "kind", "size", "width", "height", "removed", "missing"}`, with `width` and `height` only on an image, in `GET /api/topics/{id}` and `GET /api/direct/{role}` |
| Reads | `GET /api/files/{id}`; `GET /files/{id}`, the viewer |
| `yard post` | `--file <path>`, repeated; the client uploads each in chunks first (D-318-1, 1) |
| `yard file` | `get <id> --out <path>`, `rm <id>`, `purge [--yes]` by the owner; on the socket `file begin`, `file chunk`, `file end` and `file read` (D-318-1, 1) |
| `yard doctor` | Lists missing and unused hashes in `files/` |
| Config | `[console] file_max_bytes`, `[console] files_max_total_bytes`, `[console] file_kinds`; `[console] file_script_hosts`, a kept setting |
| Events | `file.added`, `file.removed` (post, name, kind, size); `file.blocked` (file, host) |

### D-318-1: how files travel, are backed up, typed and listed

Ticket 43 settled four points the rules left open.

1. A role's file travels in chunks on the socket: `file begin` (name, size), `file chunk` of at most 512 KiB each, `file end` (hash). `yard file get` reads by id, offset and length. An upload not ended within an hour is dropped. `yard post --file` uploads first and posts only when all were taken; on a refusal it prints the reason and posts nothing. Rejected: an HTTP route with a role token, which is a second way in for roles; and a larger socket line, which every request would then be allowed.
2. The backup keeps one `files/` in `backup_dir`, brought level after each copy of the database: missing hashes copied, gone ones removed. Rejected: a copy of `files/` per copy of the database, which multiplies the largest part of the store by `backup_keep`. There is no move command: the Stored row says a move by hand copies both, and `yard doctor` shows what was left behind.
3. Media types: HTML is `text/html`, SVG is `image/svg+xml`, every other text kind `text/plain; charset=utf-8`. SVG is a text kind, served only in the viewer's frame, since it can hold script. The sandbox policy is for text kinds; an image and a PDF get `Content-Security-Policy: default-src 'none'; sandbox`.
4. A bare host name is ASCII, two labels or more, each 1 to 63 characters of `a-z0-9-` not starting or ending with `-`, at most 253 characters, the last label not all digits. Uppercase, a trailing dot, a single label, an IP, non-ASCII, an empty entry, white space, a wildcard, a port, a scheme or a path stops `yardd` at start.

### D-319-1: a reply of files alone, and the draft keeps its files

Ticket 44 settled two points the rules left open.

1. In a reply, files alone enable Send: a screenshot needs no words. `yardd` takes a reply, or an answer, with blank text when it carries a file, and still refuses one with neither. A new thread still needs text, because its first line is its title.
2. A kept draft keeps its uploaded files with its text, in `yard.files.<box>` beside `yard.draft.<box>`, as `{id, name, kind, size}`. Leaving the thread, a reload, a refused send and an uncertain send lose nothing; only a send `yardd` accepted clears the files it carried, and emptying the text does not clear them. An upload under way or refused is the page's alone and is not kept. `yardd` drops an upload not put on a post within an hour, so the page asks `HEAD /api/files/{id}` for each kept file once a page load, and again after a send refused with `files`: a 404 shows that file as gone, with its remove control, and Send stays enabled and carries the rest. The read-back after an uncertain send (Amendment (17)) compares the text and the set of file ids: a post that matches both counts as sent. The page reads back at once, for a reply, an answer and a new thread alike, and offers Send again only after the read found no such post; a send's files are never put on a post apart from the post, so a refused file leaves the question open and the thread unwritten. Files picked together are all listed as uploading when picked, so Send waits for each.

Rejected: keeping only the text and asking for the files again, which loses a pasted image that exists nowhere else. Rejected: refusing Send while a gone file is in the box, which makes the owner remove it before sending what is still held.

### 43. Files: stored, served and read

Depends on 33.

Done when:
- [ ] The upload write stores a file by its hash and takes a name with characters outside ASCII, refuses a kind not listed, a file over the size, and text that is not UTF-8; an image and a PDF are told by their bytes under any name, a text kind by the end of its name, and bytes that are not an image are never served as one; a path in a name is removed (tests, with an HTML file named `a.png`, a PNG named `a.html`, and text with a NUL byte).
- [ ] A post takes up to 10 files; an unknown id, a used one or an eleventh refuses the whole post; an upload over the total or one that would take the disk under its floor is refused; the row of an upload left an hour is dropped (tests).
- [ ] `GET /api/files/{id}` needs a session and sends the headers ruled for the kind (tests per kind). A text kind asked for outside the viewer's frame is answered 303 to the viewer. A test loads an HTML file through the viewer in a browser and shows that its script runs, that it reads no console cookie, that a fetch of a console read gives it nothing, that a write it sends is refused, and that a script from a listed host loads. The same test shows that none of these sends a value to a host that is not listed: a script, a fetch, an image, a form, a new window, a link, and setting the frame's or the top window's address.
- [ ] A blocked load writes `file.blocked` with the host, once a minute for a file at most; a report over 4 KB or one that does not parse is refused; a report sent with no `Origin` and no session is taken (tests). A host in the setting that is not a bare host name stops `yardd` at start, with the reason (test).
- [ ] `yard post --file`, `yard read` and `yard file get` and `rm` work for a role, with a role refused a file of a post it may not read and refused removing another's (tests).
- [ ] The store's backup copies `files/` with the database (test). There is no move command, so no move test (D-318-1, 2).
- [ ] Removing stops the file being served and keeps the bytes; `yard file purge` lists what no row uses and deletes only with `--yes`, and leaves an upload that is waiting for its post; a row whose bytes are gone reads `missing` and serves 404, never 500; `yard doctor` lists both kinds (tests). The reads carry `files`, and the fixtures hold a post with an image and one with an HTML file.

### 44. Files in the page

Depends on 43.

Done when:
- [ ] The reply box and the new-thread box attach a file, a photo and a pasted image, show each with its name and a remove control before sending, and say why a file is refused (tests at 390px and 1280px).
- [ ] An image draws in the post within the bounds, loads when near the screen, reserves its space from `width` and `height`, and opens at full size (tests).
- [ ] A text kind and a PDF draw as a row and open the viewer in a new tab, which shows the one and downloads the other; with no session the viewer signs in first (tests). A removed file reads as removed (test).
- [ ] `console/shots.sh` takes a post with two images and a file row at 390px.

## Amendment 2026-12-06 (13): System, Settings and the ticket screen

System was one long page: counts, then every waiting ticket one by one, then the store, the passkeys and the controls. With 66 tickets waiting, the pause button sat under all of them, the page did not say what was running, and three of its sections existed to say "None". The ticket page was a stack of sections of equal weight. This amendment redraws both and moves what is administration to a Settings screen.

| Decision | Chosen | Rejected |
|---|---|---|
| What System is for | Three things in order: is anything wrong, what is it doing, what runs out first. It opens with a sentence | A dashboard of counts; a list of every running job at the same weight |
| How running work is grouped | By piece of work, one row each | One row per job, which is how the machine sees it |
| Where passkeys, backups, recorded answers, settings and the stopping controls live | A Settings screen of their own | Under System, where they push the health of the factory off the screen |
| The shape of a ticket | What it is for, then a journey down one line with the current step lit, then what was decided | A stack of sections; the ticket as a thread, which puts the newest thing last |

### System

| Part | Rule |
|---|---|
| Head | "System", and one button: "Pause", or "Resume" while paused. The sheets are the ones the buttons have today |
| The sentence | Up to three sentences in the text colour, 17px. First, what it is doing: "Yard is working on <n> tickets across <m> pieces of work.", "Yard is idle." with nothing running, or "Yard is paused by <who>: <reason>." Second, what is wrong: each trouble below in its own words, or "Nothing is stuck and main is green." with none. Third, drawn in yellow and only when it applies: "<Subscription> runs out first: <n>% left until <day>." for the subscription with the least left, when that is under `[console] quota_warn_pct` (an operating setting, default 20) |
| Trouble | A red main, by repo. A job running longer than `console.stuck_minutes`, by ticket. A host that is not connected. A host past its disk or memory guard. A backup that failed or is over 36 hours old. Each `conditions[]` and `trouble[]` entry the read already gives. A trouble sentence links to its ticket or thread when it has one |
| Subscriptions | One tile each from `quota[]`: its name, the percent left, and a bar; yellow under the warn value. A press shows when it resets. With `quota[]` empty the tiles are not drawn and nothing is said in their place |
| Working on | One row per group that has a running ticket: the group's name, the running tickets' titles joined by commas with the group's own words removed, and one dot per running ticket. A press opens the group's running tickets, each with its step, host and time so far, and each opens its ticket screen. A role with a session running is a row after the groups: its mark, its name, and "Working in <thread>" |
| A group | A ticket's piece of work when it has one (`work`, below). Otherwise the words of its title before its number, when the title reads `<words> <n>: <rest>`. Otherwise its repo |
| Today | Two rows. "<n> merged", with the latest one's title and time; it opens today's merges. "<n> waiting their turn", with "None waits on you" or "<n> wait on you"; it opens the queue |
| The queue | Its own screen, from `waiting[]`: "On you", "On a role", "Behind another ticket", in that order, each a list of tickets with what each waits on and since when. The last starts closed |
| Machines | One row per host, in words: "Full: 6 of 6 lanes.", "3 of 6 lanes busy." or "Idle: no lanes set up yet." for a cap of zero; then "Memory is tight, <n> GB free." or "Disk is low, <n> GB free." only when the reading is within a quarter of its floor or past it |
| Not here | Passkeys, backups, recorded answers, settings, restart and stop. They are in Settings. A failed backup is still a trouble sentence |
| From 900px | The same parts in the main column, at most 720px wide. The rail is not drawn, as Amendment (10) says |

### Settings

Reached from a gear glyph at the top of home (under 900px) and at the foot of the left column (from 900px); the route is `#settings`. The page binds no key for it: a browser keeps Command-comma for itself. The app's menu holds "Settings…" on Command-comma (app.md).

Each row opens a screen of its own.

| Group | Rows |
|---|---|
| This device and your others | One row per passkey: its label and when it was last used. "Add a device", the flow "Add another passkey" runs today. A passkey's screen renames it and removes it; the last one cannot be removed. A kind that is `unknown` is not drawn |
| What you see | "Notifications": the sheet of Amendment (9). "Hidden channels": the list of Amendment (10), which also stays reachable where that amendment put it. "Your picture": the sheet of Amendment (6), which moves here from More (D-305-1) |
| How Yard runs | "Models", "Limits and timeouts": the operating settings (settings.md), each with its value, its default, who set it and why. "Files": space used of `files_max_total_bytes`, the kinds and the script hosts. "Roles": each role, opening its sheet |
| The record | "Answers recorded for you": the list System held, with "Not what I said". "Backups": the last one, the nightly one, and where they go |
| Stopping things | "Restart a role", "Stop a lane", "Restart the workers", with the sheets they have today. The last two are drawn in red |
| Foot | The version of `yardd` and the console's address |

| Item | Rule |
|---|---|
| Changing an operating setting | The owner may set any operating setting from its row, within the bound settings.md gives, with a reason. It is `yard set` by `owner`, and the value is held as one admin set: a role cannot change it. "Use the default" clears it, and a role may set it again. The rules that let a role move a value one way only do not bind the owner, as they do not bind admin. A role's refused `yard set` names who holds the value and since when, and `yard settings` and the row show the same. settings.md listed this under Later; it is now here |
| A kept setting | Shown with its value and the line "Changed in the config file". Never a secret: a key file's path and a token are not in the read |
| An empty group | A row with nothing to show says so on the row ("None in 30 days") and still opens |

### The ticket screen

| Part | Rule |
|---|---|
| Head | A back control naming where the owner came from, then the title with its group's words and number removed |
| Under the title | One line: the priority when it is not normal, the ticket's id, "$<cost> so far" when a cost is known, and "Holds up <n>" when open tickets wait on it. The id opens the issue; "Holds up" opens the list |
| What it is for | "Today" with `problem`, then "After this" with `after`. With neither, `intro` under no heading. Once the ticket has merged, "After this" reads "What changed" |
| The journey | One vertical line through the stages of the ticket's pipeline, in order, from `journey[]`. A finished stage is one row: a tick, its name in the past tense, the time, and at most one line with one link. The current stage is lit, says in a sentence what it waits on, and is drawn open with its detail (below). A stage not reached is dimmed. A press on a finished stage opens the same detail. A stage entered more than once is still one row and says how often: "Reviewed twice" |
| The lines | Built: "<n> of <m> done-when lines met" with "Show them", when the newest behaviour review recorded a verdict for each line; "<m> done-when lines" otherwise. Reviewed: "<n> findings open" with "Read them", or "No findings open". CI: each check's state in words. Merged: the pull request |
| A stage's detail | From `journey[].jobs[]` and `journey[].checks[]`. A building, fixing or verifying stage: each job with its step, its model, its host and its time so far, a running one first; a job with a session log links to it once harness.md's ticket 11 is built. A review stage: each round with its reviewers, a reviewer still reading marked so, and the findings open and closed. CI: each check by name with its state and time. Merge: what the merge waits on. The detail of the current stage refreshes with the page's other reads |
| Parked | The current stage holds the park: who it waits on, the question, and a link to its thread. It is yellow when it waits on the owner |
| Decided along the way | `decisions[]`, newest first, a replaced one left out: the decider's mark, the decision's first line that does not start "Read at:", cut at 200 bytes, then who and when. A press opens the whole text. Three are shown, then "<n> more". With none the section is absent |
| Controls | "Ask about this" and "Pull request". The first opens the new-thread box with the title "About <id>: <title>", addressed to the role that runs the ticket's repo, which the owner may change before sending; the thread is listed on the ticket. There is no stop and no priority control here: a ticket is the running role's to run, and "Stop a lane" is in Settings |
| After the merge | The journey is one row: "Merged <time>, pull request <n>", which opens to the full line. The rest stays |
| Behind one press | "Show the full history": the steps, the spend by job, the review rounds, and the topics, which the page showed in the open before |

### Contract changes

| Where | Change |
|---|---|
| `GET /api/system` | Gains `running[]`: `{ticket, title, group, step, host, since}`, one per ticket with a job running or a lane held and not parked; `roles_running[]`: `{role, topic, title, since}`; `merged_today`: `{count, latest: {ticket, title, at} or null}`; `quota_warn_pct`; `version`. `waiting[]`, `passkeys[]`, `backup` and `recorded_answers[]` stay |
| `GET /api/tickets/{id}` | Gains `work_group`, the name of its group as System reads it; `journey[]`: `{stage, state, at, since, times, line, link, jobs, checks}` with `state` one of `done`, `now`, `todo`, `jobs[]` as `{step, model, host, state, started_at, ended_at}` and `checks[]` as `{name, state, since}`; `holds_up`: the count of open tickets it blocks; `done_when_met`: a list of booleans beside `done_when`, or `null` when no review recorded them |
| Tickets | A ticket may carry `work`, the slug of a piece of work: `yard ticket file --work <slug>`, `yard ticket edit --work <slug>`. It is optional and nothing requires it |
| `POST /api/topics` | The body gains `"ticket": "t-<n>"` or `null`: the thread is about that ticket and is listed on it, as a thread a role opened with a ticket is. 404 for an unknown ticket |
| `GET /api/settings` | New. `operating[]`: `{key, value, default, bound, set_by, why, at, ignored}`; `kept[]`: `{key, value}` for the kept settings the rows name, exactly `console.file_script_hosts`, `console.push_hosts` and `service.backup_dir` as `{host, directory}` (D-324-1); `files`: `{used_bytes}`, the bytes `files/` holds now, by the same count the upload check uses, which the Files row reads as "<used> of <limit> used" (D-326-2). No secret is in it |
| `POST /api/settings` | New, a session write: `{"key", "value", "why"}`, or `{"key", "clear": true, "why"}`. `why` is required in both, as `yard set` requires it. Refused as `yard set` refuses, with the same words |
| `POST /api/passkeys/{id}` | New, a session write: `{"label"}` renames; `{"remove": true}` removes, refused for the last one |
| Config | `[console] quota_warn_pct`, an operating setting: 1 to 100, default 20 |

### Rulings folded in

These were answered while tickets 23, 26, 27 and 29 were built, and are the contract.

| Where | Rule |
|---|---|
| The owner's last look (Amendment 5) | Kept by the server. Table `reads` (topic, last post seen, time). `POST /api/topics/{id}/seen` with `{"post": <id>}`, an owner write; the value only moves forward. The page sends it when a thread is opened and when a post arrives in the open thread. A thread with no row is unread when it holds a post that is neither the owner's nor an `event` post (D-214-4), and the migration seeds a row for each existing thread at its newest post. The `localStorage` rule and `unseen[]` are retired |
| Role marks: the names | One file under `yard/console/` holds the 24 glyphs and 8 colours; `yardd` validates against it and the page reads it. No colour is yellow. A name that has shipped is never renamed or removed |
| Role marks: who and how | A role sets its own, and admin any. It is not a `yard set` key. With one flag, the other part stays as it is. A pair another role holds, picked or derived, is refused. A derived mark is a fixed function of the role's name; of two unpicked roles that get the same pair, the later name takes the next free one. The owner's mark is the glyph `owner` and `yardd`'s is `yard`, both in the text colour and outside the set. A change writes `role.mark_changed` |
| `activity` on a thread | A list, which replaces the single object of Amendment 2026-12-05 (2): one `{role, state, since}` for each role that is `working` or `has_it` in the thread, `working` first and then by the earliest `since`; empty when there is none. `since` is when the state began: the job's start, or the pick-up. A role that is both is `working` |
| How activity is drawn | One indicator and the roles' names after it, in the list's order: no "is working" and no "has it" in words. The indicator moves while any role in the list is `working` and is still when every one only holds the post; it does not move for a reader who asked for reduced motion. Its accessible name says the state: "Design and Flywheel are working" |
| `activity` on a role's row | `working`, `has_it` or `null`, from the role's Direct threads only: `working` when it works in any. The row draws the indicator by the same rule, with no words |
| `asked_by` | The sender of the oldest post the owner still owes in the thread; `yardd` for its own alert |
| A thread for several roles | `to` with two or more roles is addressed to `all`, each role tagged and owing; it is on no role's page. A list of one is the string form. A role's rename writes "<Role name> renamed this thread from <old>" |

### 45. System: what is running, and the read behind the page

Depends on 23.

Done when:
- [ ] A thread's `activity` is the list above on every read that carries it, and the page draws the indicator and the names, still when no role is `working` (tests, with two roles working, one working and one holding, and one holding).
- [ ] `GET /api/system` gives `running[]`, `roles_running[]`, `merged_today`, `quota_warn_pct` and `version` as above, and the fixtures hold a quiet state, a paused one, one with each trouble, and one with a subscription under the warn value (tests).
- [ ] A ticket's group follows the rule: its `work`, else its title's words before the number, else its repo (tests, with a title of each form). `yard ticket file` and `yard ticket edit` take `--work` and refuse an unknown slug.
- [ ] `quota_warn_pct` loads with its default and is settable within its bound.

### 46. System: the page

Depends on 45, and 40.

Done when:
- [ ] The page draws the head, the sentence, the tiles, Working on, Today and Machines by the rules above, from each fixture of 45; the sentence is tested for each state, and nothing is drawn for an empty `quota[]` (rendered tests at 390px and 1280px).
- [ ] A group opens its running tickets; "merged" opens today's merges; "waiting their turn" opens the queue, which holds every `waiting[]` entry under its kind (tests).
- [ ] Pause and Resume work from the head with the sheets they have today (tests).
- [ ] Passkeys, the store, recorded answers and the other controls are gone from System, and nothing links to a section that no longer exists.

### 47. Settings

Depends on 45, and on settings.md's ticket 1.

Done when:
- [ ] `GET /api/settings` gives every operating setting with its value, default, bound, who set it and why, and the kept settings the console shows; a test shows that no key path, token or key is in it.
- [ ] `GET /api/settings` gives `files.used_bytes`, the bytes `files/` holds now, counted as the upload check counts them (D-326-2); a test stores files and reads the same figure the check refuses at.
- [ ] A role's `yard set` on a value the owner holds is refused with "set by owner at <time>", and `yard settings` shows the holder; the owner may move a one-way key either way within its bound (tests).
- [ ] `POST /api/settings` sets and clears as `yard set` by `owner` does, refuses a blank `why`, refuses out of bound with `yard set`'s words, and a value it set is refused to a role until it is cleared (tests).
- [ ] `POST /api/passkeys/{id}` renames and removes, and refuses the last one (tests).
- [ ] The screen holds the five groups and the foot; each row opens its screen; the gear is at the top of home under 900px and at the foot of the left column from 900px; `#settings` opens it (rendered tests at 390px and 1280px).
- [ ] The three stopping controls work from Settings with the sheets they have today (tests).

### 48. The ticket screen

Depends on 46.

Done when:
- [ ] `GET /api/tickets/{id}` gives `work_group`, `journey[]`, `holds_up` and `done_when_met`; the journey's stages are the ticket's pipeline's, a stage entered twice is one entry with `times: 2`, and the fixtures hold a ticket at each stage, a parked one, one parked on the owner and a merged one (tests).
- [ ] The PR says whether the behaviour review records a verdict for each done-when line. Where it does not, `done_when_met` is `null` and the count is not drawn; making the review record them is not this ticket.
- [ ] The screen draws the head, the line under the title, what it is for, the journey, the decisions and the two controls by the rules above, for each fixture (rendered tests at 390px and 1280px).
- [ ] The current stage is open with its jobs, its review rounds or its checks, and a finished stage opens to the same; the fixtures hold a stage with a running job, a review with one reviewer still reading, and CI with one check waiting (rendered tests).
- [ ] A decision's line skips a first line that starts "Read at:"; three are shown and the rest are behind "<n> more"; a replaced one is left out (tests).
- [ ] `POST /api/topics` takes `ticket`, refuses an unknown one, and the thread is in the ticket's topics; "Ask about this" opens the new-thread box with the title, the addressee and the ticket set (tests).
- [ ] "Show the full history" holds the steps, the spend, the review rounds and the topics.

## Amendment 2026-12-06 (14): what `yardd` puts in front of the owner

A push that changes a workflow's `permissions:` asks the owner (identities.md section 5). The question said that the permissions changed and told the owner to read the change first; it did not show it, so the owner could not answer from the card. The owner's reply in words then went to a thread whose only other party was `yardd`, which reads nothing, and no role was told.

### The question

| Part | Rule |
|---|---|
| Title | "<Ticket title> (<id>): a workflow's permissions change" |
| What is compared | What each job may do, before and after. "Before" is the side identities.md section 5 measures against: the file at the remote branch's head when it is there, otherwise at the base branch's commit. Every part of the card, the diff included, uses that one pair. A job with its own `permissions:` has exactly that block; a job without one has the workflow's block; where neither is set the job has the repository's default, which the card calls "the repository's default". `yardd` does not know what it allows, so a job with the default on either side is never shown as narrowed. A job that is new had no access before, and one that is removed has none after: a new job with no block of its own or its workflow's is a job that ends on the repository's default, and is reported as one that falls back to it. A side that cannot be read as YAML, or whose `permissions:` or jobs are not in a form GitHub documents, gives no comparison: the card says "Yard cannot read <path> <before or after> the change", shows no lines in words, says "Cannot tell" for what it widens, recommends nothing and still carries the diff. Inside a block a scope not listed is none. `read-all`, `write-all` and `{}` are read as GitHub reads them |
| What changed | For each changed workflow file, its path, then the `permissions:` it had and the `permissions:` it will have, as two short blocks: the workflow's own and each job's that has one. "New file" or "File removed" stands in for the side that is absent. "None set" stands for a workflow with no `permissions:` key, with the line "Jobs without their own block then get the repository's default"; a job with no key is not listed, because it takes the workflow's |
| In words | One line per job and scope whose access differs: "<scope> is added with read", "<scope> is added with write", "<scope> goes from read to write", "<scope> goes from write to read", "<scope> is removed". When every job changes alike the job's name is left off. A job that moves to the repository's default reads "<job> falls back to the repository's default, which may allow writes"; one that moves off it reads "<job> moves from the repository's default to <block>" |
| What it widens | One line: "Nothing is widened." when no job gains access and no job whose access differs has the repository's default on either side (a job the change leaves alone does not count): every line is a removal or a step from write to read. Otherwise "Widens: <scopes>", "Widens: the repository's default" for a job that falls back to it, or "Cannot tell: <job> had the repository's default" for a job that moves off it, which is not a narrowing Yard can prove. A change that does several of these says each: the line lists every widened scope and every job it cannot tell about. A new file counts each scope of each job as added. A removed `permissions:` key is judged like any other change, by what each job may do after it: it widens when a job falls back to the repository's default or to a wider workflow block, and narrows when the job then takes a tighter workflow block |
| A recommendation | "Approve" is recommended only when nothing is widened. For anything else the card recommends nothing: what a workflow may do is the owner's to weigh |
| The whole change | After those lines, under "The whole change", each changed workflow file's diff, before to after, as a code block, cut at `console.workflow_diff_max_lines` lines a file with "<n> more lines" after it, which opens the rest in place: `yardd` records the whole diff with the question, and the setting bounds only what is drawn first. `yardd` holds both sides from the compare that parked the push. The card carries no link to GitHub: the commit is not pushed while the question is open, and may be on the lane's host only |
| Left out | The ticket's body, the job's output and the park's `seen` text. The card holds the change and nothing the owner has to dig through to find it |

### A reply to `yardd`

| Item | Rule |
|---|---|
| Who reads it | The owner's reply in a thread whose root is from `yardd` is addressed to a role, which is tagged and owes an answer: the taker of the ticket's open park when the thread is about a parked ticket and the taker is a role; otherwise the role named by `console.yardd_replies_to` |
| The setting | `console.yardd_replies_to`, an operating setting (settings.md): a role's name. Where it is not set, the role `unknown_filer` names, which every file has and which must be a role |
| What the role does | It answers in the thread. It cannot answer the question for the owner: the owner's own answer on the card is still what unparks |
| The question stays open | A reply in words does not close a question. The card stays under Needs you until the owner answers it or the park ends another way |

### Contract changes

| Where | Change |
|---|---|
| The `permissions:` question (identities.md section 5, ticket 11) | Its text is built by the rules above |
| `POST /api/topics/{id}/reply` | In a thread rooted by `yardd`, the reply's addressee is chosen as above |
| settings.md | Rows for `console.yardd_replies_to` and `console.workflow_diff_max_lines`, and for `console.quota_warn_pct` of Amendment (13) |

The rules above have no new ticket: the bug ticket filed for the question carries them as its done-when. The rule below has ticket 49.

### Every card `yardd` opens for the owner

The permissions question was one case. `yardd` writes eight other kinds of post that reach the owner, and their text was built for a role at a terminal: an id where a title belongs, a command as the way out, a time as a count of milliseconds, the park's recorded text as the body. One rule now holds for every post `yardd` addresses to `owner`, and for a park whose taker is the owner.

| Part | Rule |
|---|---|
| The first line | What happened, as a sentence a person outside the factory can read. A ticket is named by its title, with its id after; a host and a repo by name. This line is the headline and the row under Needs you. Where it would pass the headline's 140 bytes, the parts filled in from data (a title, a check's name, a repo, a host, what a role was doing) are cut, the longest first, each at a character and ending with "…", until it fits; the template's own words and a ticket's id are never cut, and no template's fixed words with an id pass 100 bytes |
| What it means | One sentence on what is stopped or at risk: "<n> tickets on it wait", "Yard will not merge it", "Its work waits until tomorrow" |
| What you can do | Each way out as a control on the card with one line on its effect: a line that starts "Ask <role>: " is drawn as that button. A card with no control says "Nothing is needed from you" and who has it. Where that is always so the post is a `report`, which owes nothing, and not an `alert`. A card that names a role carries "Ask <role>", which starts a thread to that role with the card's first line quoted, so a report can be followed up too |
| The evidence | The facts the first lines rest on, set out: check names, paths, counts. A time is the owner's local time (the zone of `[console] time_zone`, by default the host's) and how long ago; a duration is in minutes, hours or days. Never a count of seconds or milliseconds, never a full commit id (seven characters, linked when the commit is on GitHub) |
| The detail | A park's `seen` text, a command, a job's log names, a working directory and JSON go under "Show the detail", closed. Nothing above it depends on reading it |
| Commands | A `yard` command is never the owner's way out. Where only a command does it, the card names the role that runs it, and the owner's reply reaches that role (above) |
| Links | The ticket opens the ticket screen. A pull request and a failed check link to GitHub when they exist there |
| When it ends | A card whose cause ends closes itself with one line saying so, as a wait's alert does today. A card the owner closed and then reopened is open again, and closes itself like any other. A host card written before cards had a detail is found by its first words and closes the same way |

The cards, by that rule:

| Card | First line | What it means, and what you can do |
|---|---|---|
| A park whose taker is the owner | "<Title> (<id>) is stopped: <the reason's headline>" | Who handed it over and why, when it was moved. Controls: "Let it continue" and "Hand to a role", the two console writes parks.md gives the owner, each with its effect. The fields `reason`, `step`, `seen`, `logs` and the count are the detail |
| The `permissions:` question | As above | As above |
| A host is down | "<Host> has been unreachable since <time>" | "<n> tickets on it wait." It stays an alert: only the owner may know the machine is gone for good. Nothing is needed while it may return; the card names the role that forgets a host, and says what forgetting does: its tickets stop and go to roles, and work on it that was not pushed is lost |
| GitHub does not answer for a repo; a check has been queued too long | "GitHub has not answered for <repo> for <duration>", "CI has been queued for <duration> on <title> (<id>)" | How many tickets wait. "Nothing is needed from you: Yard carries on when it answers." |
| A taker has left a park unanswered (parks.md, the stale alert) | "<Role> has not answered <title> (<id>) for <duration>" | "The ticket is stopped until someone takes it." Why it stopped, by the reason's headline. Control: "Hand to a role", with its effect |
| Main is red (the root a later alert ticket writes; its closing line exists today) | "Main is red on <repo>: <check> failed" | "Merges are held until it is green." The check, linked, and the commit that turned it red. "Nothing is needed from you: <role> has it." It closes itself with "Main is green again; <n> merges were held" |
| A role asks to merge past a failing check | None of `yardd`'s: the role's question is the card. A `ci_failed` park goes to the role that takes it and to nobody else: the owner gets no card, no Needs you entry and no notification for it, and the park shows on the ticket and in System as any park does. Only a role that judges a merge past the check warranted asks the owner, with an ordinary question (`yard post --from <role> --to owner --kind question --ticket <id>`), drawn as every question to the owner is drawn | The role's reasons and the checks, linked: why the failure is not the change's fault, why waiting for a fix is worse, and the pull request. Under any question to the owner whose ticket's last record is a `ci_failed` park, the console adds "Yard will not merge it. Merging past it is yours alone, on GitHub", with the pull request's link (`GET /api/topics/{id}` gives `ci_failed`: `{pr, pr_url}` while that is so, else null; the words are the console's). The owner answers by replying in the thread; there is no merge control, since yard never merges past red CI |
| A role reached its day's token cap | "<Role> has used its tokens for today" | Used and cap in words ("12.4 of 12 million"). "Its work waits until <local time>." The evidence names the cap as the link `[max_tokens_per_day](#settings)`, a route of the page (console-cards.md, Markdown in the page); this ticket draws no Settings screen, so until the Settings ticket (Amendment (13)) lands the link goes where the router sends a route it does not know. "Ask <role>" is carried for the capped role |
| An activation ended badly twice | "<Role> failed twice on <what it was doing> and was not restarted" | How it ended, in words. "Yard will not start it again by itself." No control: restarting a role acts only on one that is running, and this one is not. The card names the role `console.yardd_replies_to` gives, which looks at why, with "Ask <role>" |
| Recorded as your answer | "<Role> recorded an answer as yours" | The words, quoted, and when. "If you did not say this, retract it under Settings, Answers recorded for you." and "Ask <role>" for the role that recorded it |
| A ticket ran as main's fix while main was red | Unchanged (order.md gives it) | A report; nothing is needed |

Whether the owner should get the host, GitHub, queued-check, token-cap and failed-activation cards at all, when a role is the one that acts on them, is settled in Amendment 15: a role gets them, and this table is what the owner reads when one is sent on.

### 49. Cards from `yardd` to the owner read by one rule

Depends on the bug ticket for the permissions question.

Done when:
- [ ] A first line too long for the headline keeps its id and the template's words and cuts the filled-in parts, the longest first (tests with a long title and a long check name).
- [ ] Each post `yardd` addresses to `owner`, and each park topic whose taker is the owner, is built by the rule and the table above; a test per card asserts its first line, its "what it means" line and its controls or its "Nothing is needed" line.
- [ ] No such post's text outside "Show the detail" holds a `yard` command, a count of seconds or milliseconds, a full commit id or a park's `seen` text (one test walks every builder). The rule is on the words `yardd` composes: text it quotes, a workflow's diff or the words of a recorded answer, is outside it.
- [ ] The post carries its detail apart from its text, and the console draws it closed under "Show the detail" (rendered test at 390px).
- [ ] A park moved to the owner shows who moved it and why, and the two controls with their effects; the controls make the writes parks.md names (tests).
- [ ] The token-cap card links to the setting; the failed-activation card names the role and carries "Ask <role>".
- [ ] A card on which there is never anything for the owner to do is a `report` and is not under Needs you (the host card is not one: it stays an alert); one that can end closes itself when its cause ends (tests for the host and the failing-check cards).
- [ ] The Headlines table and parks.md's body-fields lines are edited in this ticket's PR to read as this rule says.

## Amendment 2026-12-07 (15): a role gets the cards a role acts on

Amendment 14 left one thing open: five cards `yardd` sends the owner describe faults a role repairs. They now go to that role, and reach the owner only when the role cannot or does not take them.

| Card | Goes to | Setting, with its default |
|---|---|---|
| A host is down | The role that runs the machines | `[alerts] host = "switchyard"` |
| GitHub does not answer for a repo | The same | `[alerts] github_repo = "switchyard"` |
| A check has been queued too long | The same | `[alerts] ci_queued = "switchyard"` |
| A role reached its day's token cap | The role that paces the work | `[alerts] token_cap = "flywheel"` |
| An activation ended badly twice | The role that runs the machines | `[alerts] activation_failed = "switchyard"` |

The post to the role is the post Amendment 14 describes, less the lines written to the owner ("Nothing is needed from you"): the same first line, what it means, and the detail. It is an `alert`, posted once, and it closes itself as before.

One alert stands for a dead host: worker.md's, raised after `host_alert_secs`. parks.md section 1's `host:<name>` condition still holds the tickets that need the host and counts in the rounds report, but it raises no alert of its own. The host's other conditions, `host:<name>:disk`, `:memory` and `:harness`, keep their alerts after `[waits] alert_after_minutes`, and those go to the role `[alerts] host` names in place of one named in code. Only the role they go to changes: they are not among the five alerts below, so they get no owner card, hand-on or time limit (D-341-2). Rejected: keeping the condition's alert hard-coded to one role, which leaves a role name in code and gives the owner two cards for one fault.

The role can answer it. Today only an alert to the owner is the root of a topic, so a role cannot reply to one sent to it. An alert from `yardd` to a role becomes a root too, with `yardd` and the role its members: the role's reply is its mark that it has the fault, and its notes on the fault stay with the alert. It starts one activation, not two: roles.md section 3 starts a `post` activation for an alert addressed to a role and a `topic` one for a topic opened to it, and this alert is both. This holds for every alert `yardd` sends a role, the condition alerts of parks.md section 1 included, and the clearing line is the `closed` post that ends the topic. Where `yardd` sees the cause end (a wait condition, a host that is down, a token cap, which ends when the day turns), only `yardd` closes the topic while the cause is open: a role's close is refused, saying the fault is still open, so the clearing line always has a topic to close and the owner's time limit keeps running. Every other alert to a role, a failed activation and worker.md's `tools_failed` among them, has no end `yardd` can see: its role closes it, and closing a failed-activation alert ends the owner's time limit. `yardd` also closes a failed-activation alert when an activation next starts on that subject. However a role's alert ends, by `yardd` or by its role, an owner's card made from it is closed with it, with the same line. The idle sweep (`idle_close_days`) leaves both alone while the cause is open: a host still down does not drop out of anyone's queue because nobody wrote on it. The owner may close their own card at any time, as they may any topic: that is the owner saying they have seen enough. It makes no new card, the role's alert stays open with the role, and when the cause ends `yardd` closes only what is still open and writes nothing on the card the owner closed. The `post` trigger owns it, and the topic trigger does not fire for a root that `yardd` wrote as an alert.

When the owner gets one. Three ways, and in each the owner gets one `alert`, built by Amendment 14's table, whose "what it means" opens with why it came:

| Way | Rule | The opening line |
|---|---|---|
| The role hands it on | `yard alert hand <post> --why <text>`, by the alert's role or any role. `yardd` posts the owner's card and adds the role that ran it as a member of that card's topic, so the owner's reply reaches it. Refused on a post that is not one of these five alerts, on one whose cause has ended, and on one the owner already has | "<Role>: <its words>" |
| The role is not there | When the alert is due, the role it would go to is the role the card is about, or cannot be reached: it has no connected `yard wait` (parks.md section 4) and no activation can start for it, whatever the cause: it has none configured, it has no token cap and so may not be started, it is past its cap, or it was not restarted after failing twice. The alert goes to `owner` at once and not to the role | "<Role> would have had this and is not running." When the role is the card's subject: "This is about <role>, which would have had it." |
| The role goes quiet | The cause is still open and `[alerts] owner_after_minutes` (default 60) have passed since the alert or the role's last reply on it, whichever is later. A reply of any kind counts and starts the time again, so a role that answered once and then stalled does not leave the fault unwatched | "<Role> has had this for <duration> and last answered <duration> ago." (or "has not answered") |

- The owner gets a card at most once per alert, whichever way comes first.
- A waiter on the host that is down does not count. For a host's alert, a `yard wait` whose connection comes from that host is not a connected waiter, since a dead machine's connection can stay half open. A role whose only waiter is there, and for which no activation can start, is not there, and the owner gets the card at once. An activation that can start still reaches the role: activations run beside `yardd`, which is up if it is writing the alert. It can start only while `[service] host`'s job runner is connected and the role has not failed twice and been left unrestarted. With no worker of the failed host connected since `yardd` started, its address is not known, and a waiter from any address does not count.
- The clearing line closes the role's topic and, when the owner got a card, the owner's.
- A host that is down: the role decides whether the machine may return. Forgetting a host loses work that was not pushed, and hardware is the owner's, so the role hands the card on when the machine needs hands or is gone for good. Amendment 14's host card is what the owner then reads.
- The token cap: the role decides whether the work can wait for the reset, and hands the card on when it cannot, since the number is the owner's (roles.md).
- The stale-park, red-main, failing-check, recorded-answer and main-fix cards are unchanged, and so is a park or question whose taker is the owner.
- Amendment 14's reply rule gains one case and loses none. A reply the owner writes on a card from `yardd` goes to the role that handed the card on when one did; else to the taker of the ticket's open park when that is a role; else to the role `console.yardd_replies_to` names.

Rejected:
- All five stay with the owner. The owner's queue then carries cards that can only be forwarded, and a queue read that way is skimmed.
- A second role before the owner. One more hop of delay on a fault that already has no one on it.
- Sending the owner a copy at once. That is today's rule with one more post.

### 50. A role gets the cards a role acts on

Depends on 49.

Done when:
- [ ] `[alerts] host`, `github_repo`, `ci_queued`, `token_cap`, `activation_failed` and `owner_after_minutes` are settings as settings.md gives them, each role key refused at load unless it names a configured role.
- [ ] Each of the five alerts is posted to its role and not to `owner` (a test per card), with the text this amendment gives.
- [ ] An alert from `yardd` to a role is a topic root with both as members, and the role's reply on it is accepted (test).
- [ ] `yard alert hand <post> --why <text>` makes the owner's card with the role's words first and the role a member of its topic, and is refused on any other post, on an ended cause and on an alert the owner already has (tests).
- [ ] When the role is the card's subject, or has no connected waiter and no activation can start for it, the alert goes to `owner` at once with the opening line (tests: the role's own token cap, with the subject's opening line; a host down with the role not running; a role with activations configured and no token cap; the role running gets it).
- [ ] An alert from `yardd` to a role starts one activation for it (test).
- [ ] The owner's reply on a card about a ticket with an open park goes to the park's taker when no role handed the card on (test).
- [ ] An alert whose cause is still open is sent to `owner` once, with the opening line, when `owner_after_minutes` have passed since it or since the role's last reply on it; a reply starts the time again and the cause ending stops it (tests for each).
- [ ] A host's alert goes to `owner` at once when the role's only connected waiter is on that host and no activation can start for it, and to the role when one can (tests).
- [ ] When the cause ends `yardd` closes the role's topic, and the owner's when the owner got a card, with the clearing line (test); a `ci:<repo>` or `main:<repo>` alert is a root the role can reply on and is closed the same way (test); closing the role's failed-activation alert closes the owner's card made from it (test); the idle sweep closes neither the role's alert nor the owner's card while the cause is open (test); the owner closing their card with the cause open makes no new card and leaves the role's alert open, and the cause ending then writes nothing on it (test); a role's close is refused on a condition, host or token-cap alert whose cause is open, and accepted on a failed-activation or `tools_failed` alert (tests).
- [ ] The owner's reply on a handed-on card goes to the role that handed it on (test).
- [ ] The pull request that builds ticket 50 (not the one that adds this amendment) edits contracts.md to carry the settings, the command, the root rule for an alert to a role and the three ways, in place of its lines that send these alerts to the owner and that make only an owner's alert a root; parks.md section 1, worker.md section 5 and roles.md section 3 read as this PR edits them.


## Amendment 2026-12-07 (16): a thread's header and reply; threads between roles

A day of reading threads on a phone found three things. A fourth, the role control in every box, is the composer's, and is a later amendment.

| Seen | Cause |
|---|---|
| The title takes a large part of the screen for as long as the thread is open | The header is pinned and holds the whole title, wrapped, and the members under it |
| Every post carries a Reply control | "Each post has a visible Reply control" |
| A thread between two roles could not be found, and when found most of each post was hidden | The lists hold only threads the owner is a member of. The "all threads" link went with the three columns. A thread the owner is not a member of shows each post's headline, with the body behind "Show the detail" |

### The thread

| Item | Rule |
|---|---|
| The header | One row at every width: Back below 900px, the title on one line and cut with an ellipsis, and the controls it has today (More below 900px). It stays pinned. The whole title, wrapped, and the member names are the first block of the thread's own scroll, above the first post, so they leave the screen as the owner reads down. Pressing the title in the header scrolls to that block |
| Replying to one post | A post carries no visible Reply control below 900px. A long press on a post opens a sheet with Reply and Copy text. Reply selects the post as today: the box shows it quoted and the reply carries `reply_to`. From 900px the Reply control shows on the post when it is hovered or focused. At every width a post can take focus, and when it has focus the menu key, or Shift+F10, opens the same two actions, so a keyboard reaches them below 900px as above it |
| A role's post in any open thread | Its body in full, with "Show more" past 2,000 bytes, the owner a member or not. The headline is what a list shows. A card from `yardd` keeps its own "Show the detail" (Amendment 14, "The detail"): that fold holds a command and log names, not the message. This replaces "In a thread the owner is not a member of, a role's post stays headline first" |

Rejected: a header that shrinks as the thread scrolls. One fixed row does the same with no movement and nothing to time. Rejected: a swipe on a post for Reply, which a wide table or a code line inside a post already uses to scroll.

The root has no Reply: a thread's root carries no Reply, in the button, the menu or the sheet, since replying to the thread is the box itself. Quote on text selected in the root stays. In a Direct conversation every message keeps Reply (t-363).

### Threads between roles

| Item | Rule |
|---|---|
| Which | A thread the owner is not a member of that holds at least one post written by a role, other than an `event`. A park or an alert from `yardd` that no role has written in is not one |
| The read | `GET /api/topics?between=roles`: those threads, with the fields the other lists carry. With no `state` it gives open and done threads together, unlike the other lists, whose default is `open`; `state=open` or `state=closed` narrows it. The order is by the id of each thread's latest post that is not an `event`, highest first; post ids only grow, so no two threads tie. A page is 50 threads. `before=<post id>` gives the threads whose latest post has a lower id, and the answer carries `next_before`, the latest post's id of its last thread, or null at the end. A thread that gets a post between two pages moves to the top: it is not given twice, and if it had not been reached yet it is seen when the list is next read from the top, which the screen does on each refresh. It combines with `state`. It takes no search text: search (Amendment 11) finds these threads as it finds any other, the owner a member or not |
| Where | "Between roles" is a row at the foot of Channels, above "Hidden channels". It opens a list drawn as a channel is, loading the next page when its end is reached: one entry per thread, the roles in it, its title and its latest post's headline |
| Counts | It adds to no count, shows no unread mark and sends no notification. A thread in it never appears in Needs you |
| Opening one | It opens as any thread, with every post in full. The owner's reply makes the owner a member, as today: the thread leaves this list and joins the owner's own |
| A thread of a piece of work | Is in this list like any other. Its channel is unchanged: a stream's channel lists every thread, the owner a member or not, and any other channel lists the owner's threads only, as `GET /api/topics` gives today. The entry here names its piece of work |
| A role that wants the owner to see a thread | Names the owner as a copy, `--cc owner`, which makes the owner a member. This list is for what a role did not think to copy |

Rejected: listing these threads in the owner's own lists. They are the roles' working talk, several an hour, and would bury the threads that ask for the owner. Rejected: bringing back "all threads", which mixed the owner's threads with these.

### Changes to this document

- "Screen", "Each post has a visible Reply control": replaced by "Replying to one post" above.
- Amendment (2) of 2026-12-05, "A post to the owner": its last sentence is replaced by "A role's post in any open thread".
- Amendment (4) of 2026-12-05, "Thread header": the header is one row at every width.

### Tickets

### 51. The thread: a one-row header, Reply in a post's menu, every post in full

Depends on: nothing.

Done when:
- [ ] The pinned header is one row at 390px and at 1280px, with the title cut to one line; the whole title and the members are the first block of the thread's scroll, and pressing the header's title scrolls to it (tests at both widths with a title of 120 bytes).
- [ ] Below 900px a post has no visible Reply control and a long press opens a sheet with Reply and Copy text; from 900px Reply shows on hover and focus; at 390px and at 1280px a focused post opens both actions by the menu key and by Shift+F10 (tests, the keyboard path at both widths). A reply made this way carries `reply_to` and shows the quoted post.
- [ ] A role's post is drawn in full in a thread the owner is not a member of, with "Show more" past 2,000 bytes (test); a role's post has no "Show the detail" fold in an open thread, and a card from `yardd` keeps the one Amendment 14 gives it (test for both).
- [ ] `console/check.sh` and the fixtures are updated.

### 52. Threads between roles: the read and the list

Depends on: ticket 41 (search), and ticket 51 for the thread it opens.

Done when:
- [ ] `GET /api/topics?between=roles` returns the threads the owner is not a member of that hold a post by a role, open and done, ordered by latest post, and leaves out a park or alert no role wrote in (tests for each case; a request with no `state` returns an open and a done thread, and `state=open` and `state=closed` each return one). `before` and `next_before` page it as the amendment gives: 120 threads read in three pages with none given twice, and a thread that gets a post between two pages is not repeated (tests).
- [ ] "Between roles" is a row at the foot of Channels and opens the list; a thread in it adds to no count, has no unread mark and sends no notification (tests). Reaching the end of the list loads the next page with `next_before`, until it is null (test with 120 threads, each listed once).
- [ ] The owner's reply in one makes the owner a member: the thread leaves the list and is in the owner's own (test).
- [ ] Search (Amendment 11) returns a thread between roles for a word in its title or in a post (test).
- [ ] The fixtures hold two such threads, one done; contracts.md carries the query.

## Amendment 2026-12-07 (17): the box names where a message goes

Every box that writes, a reply, a new thread and Direct, carried controls beside the text: a role control holding a list of toggles, and on a new thread a chip for the piece of work. The role control stayed open while the owner typed, and `@` already did what it did. This amendment takes every control but attach and Send out of the box. What a message is addressed to is written in its text: `@` names a role and `#` names a channel.

### Naming a role

| Item | Rule |
|---|---|
| The role control | Removed from every box. A box holds the text, the attach control and Send. The empty text reads "Message, or @ a role" in a thread and "Message, # a channel, or @ a role" in a new thread |
| `@` | Typing `@` opens a panel of roles above the box. Letters typed after the `@` narrow it. A press, Enter on the marked row, or typing a role's whole name and then a space picks one role, writes `@<name>` and a space into the text, and closes the panel. Escape, a space straight after the `@`, or deleting the `@` closes it and picks nothing |
| Several roles | A second `@` opens the panel again. It picks one role at a time, and that is how several are named |
| What is a tag | A tag comes from a pick and from nothing else. The box remembers each pick; on Send a picked role is a tag while its `@<name>` is still whole in the text. Editing other text does not lose a pick; deleting or changing the name does. A name typed after Escape, or pasted, is plain text and tags nobody. A draft keeps its picks, roles and a channel alike: each is saved with the draft's text, as what was picked and where its name stands, and restored with it after leaving the thread or reloading the page. The text is never read again for names |
| Copying a role in | Each row of the panel ends in a "Copy" control, reachable by Tab from the row. Picking it writes `cc @<name>` and sends that role in `cc` and not in `tags`, by the same rule of picks: the role is shown the thread and owes nothing. A role is tagged or copied, never both: picking it the other way replaces the first pick and its text |

### Naming a channel

| Item | Rule |
|---|---|
| `#` | In a new thread's box, typing `#` opens a panel of channels: pieces of work and streams that are current, then General. Letters narrow it, and once typed they also match hidden channels and finished pieces of work, listed after the rest. A pick writes `#<slug>` (`#general` for General) and closes the panel, by the same rules as `@` |
| One channel | A thread is in one channel. Picking a second channel replaces the first `#<slug>` in the text. A `#` in a reply box is plain text: a thread is moved with More, Move |
| Where the owner starts | A new thread started in a channel opens with `#<slug>` already picked in its box. One started on a role's page opens with `@<role>` picked. One started from home, Needs you or System opens empty. The picked name is ordinary text: deleting it unpicks it |
| The chips | Removed. "New thread is not a form" (Screen) keeps its first sentence; its chips and the line under the box go |

### Where a new thread goes

The text decides, by its picks, in this order:

| Picks | The thread |
|---|---|
| A piece of work | `work` is its slug; tagged roles go in `tags` and copied roles in `cc`; no `to`, as today. The pick, not the text, gives the piece of work, so one whose slug is `general` is still that piece of work |
| General, or no channel, and no tagged role | No `work` and no `to`; copied roles go in `cc`. The triage role is the addressee and places the thread, as today, so copying the triage role adds nothing. A thread whose only roles are the owner and the triage role reads as Direct with the triage role today, and this amendment leaves that as it is |
| General and one tagged role | No `work` and no `to`; the role goes in `tags` and copied roles in `cc`. The triage role is the addressee, as for any General thread, and the tagged role is a member, so the thread shows in General, where it was started (D-408-1). When the tagged role is the triage role it adds no member, and the root's tag keeps the thread, a triage note, out of Direct (t-439). A thread sent `to` a role, with that role also tagged, is still Direct |
| No channel and one tagged role, nothing copied | `to` is that role: the Direct conversation with it, as the role chip made it |
| No channel, one tagged role and one or more copied | `to` is that role and the copies go in `cc`: a thread addressed to that role, not Direct, because Direct has only the owner and one role |
| General, or no channel, several tagged roles | Follows "Several roles on a new thread" (Amendment 10) |

`POST /api/topics` is unchanged: the page turns the picks into `work`, `to`, `tags` and `cc`.

### A send that got no answer

| Item | Rule |
|---|---|
| Refused | A send `yardd` answered with anything but success is certain: the draft stays with the refusal's words |
| No answer | A send with no reply (timeout, connection lost after the request left) is uncertain. The draft stays and Send is not offered at once. As soon as `yardd` answers, the page reads back: a reply reads the thread, a new thread reads the channel's list as the page reads it (D-298-1) |
| Read-back | A post by the owner whose text equals the draft's, at or after the moment the send started, means the send happened: the draft is cleared and the page shows that post. Otherwise the draft stays under the line "This may not have sent." with Send again. If the read-back fails, the draft stays under that line, Send stays off, and the next refresh reads back again. Nothing is sent again without the owner pressing Send |

Rejected: an idempotency key on `POST /api/topics` and on replies. It is exact where the text match is a heuristic, but it needs a store column and a server change across every write, and the match is wrong only when the owner sends the same text twice inside one uncertain window. If that proves real, the key comes as its own ticket.

### Quoting a part of a post

| Item | Rule |
|---|---|
| Choosing the words | Selecting text inside one post shows a "Quote" control beside the selection. On a phone it sits just below the selection, clear of the system's own selection menu; from 900px it sits above it, and the post's menu key and a right click offer it too. A selection that runs over two posts, or holds no text, shows none |
| What Quote does | Writes the selected text into the box as a Markdown quote, each line starting `> `, followed by an empty line, and puts the cursor after it. Text already in the box stays: the quote goes after it, with an empty line between, so several quotes build one reply. The box takes focus; the selection is cleared |
| What the reply answers | The reply's `reply_to` is the post of the last part quoted. Reply on a whole post (Amendment 16) does the same and also keeps what is in the box |
| Size | A quote as written into the box, its `> ` marks and any last line counted, is at most 2,000 bytes. A longer one is cut at the last line end that leaves room for a last line `> …`; where no line end does, it is cut at the last whole character that does. The cut never splits a character |
| Where | In a thread and in Direct. A new thread has no posts to quote. In Direct, Quote is offered only on posts of the thread the box replies to; a post of another thread is quoted from that thread, opened |

Rejected: a picker that stays open to choose several roles at once. It is the list of toggles again, and it covered the text while the owner typed. Rejected: keeping a chip for the piece of work. A channel is the piece of work's place, and `#` names it the way `@` names a role. Rejected: adding Quote to the system's own selection menu on a phone. A web page cannot add to it.

### Changes to this document

- Amendment (4) of 2026-12-05, "Picking roles": replaced by "Naming a role" above.
- "Screen", "New thread is not a form": the chips and the line under the box are replaced by "Naming a channel" and "Where a new thread goes".
- "Screen", "Typing `@` in a composer opens the role picker at once": the picker is the panel above.

### Tickets

### 53. The box: `@` and `#` name where a message goes; no chips

Depends on: nothing.

Done when:
- [ ] No box has a role control or a chip (rendered tests of a reply, a new thread and Direct at 390px and 1280px).
- [ ] Typing `@` opens the panel; letters narrow it; a pick writes `@<name>`, closes the panel and the send names that role as "Where a new thread goes" gives it (in a reply, in `tags`); Escape closes it with nothing picked; two roles are named by two `@`; a whole name typed and followed by a space is a pick; `@surveyor` typed after Escape, or pasted, sends no tag; a picked name deleted or changed sends no tag, and one kept through edits elsewhere does (tests of each, by keyboard and by touch).
- [ ] A row's Copy control writes `cc @<name>` and the send carries the role in `cc` and not in `tags` (test).
- [ ] In a new thread `#` opens the channel panel; a hidden channel is listed only once letters are typed; a second channel pick replaces the first; `#` in a reply box opens nothing (tests).
- [ ] A new thread started in a channel opens with its `#<slug>` picked, one on a role's page with `@<role>` picked, and one from home empty (tests).
- [ ] A draft with a picked role and a picked channel, restored after leaving the thread and after a reload, still tags that role and goes to that channel; a draft with the same names pasted does neither (tests).
- [ ] Picking the General row sends no `work`; picking a piece of work whose slug is `general` sends its `work`; one tagged role with another role copied sends `to` and `cc`; copying a tagged role makes it copied only (tests).
- [ ] Each row of "Where a new thread goes" sends the `work`, `to`, `tags` and `cc` it gives, a thread that only copies a role among them (one test per row).
- [ ] `console/check.sh` and the fixtures are updated.

### 54. Quoting a part of a post

Depends on: ticket 51.

Done when:
- [ ] Selecting text in one post shows Quote (in Direct, on a post of the thread the box replies to), below the selection at 390px and above it at 1280px; a selection over two posts shows none (tests).
- [ ] Quote writes the text as `> ` lines and an empty line after what is already in the box, focuses the box and sets `reply_to` to that post; two quotes from two posts give one reply holding both, with `reply_to` the second (tests).
- [ ] Reply on a whole post keeps what is in the box (test).
- [ ] A quote longer than 2,000 bytes as written is cut to at most 2,000 bytes ending `> …`: at a line end, or, for one long line, at a whole character, never splitting one (tests of both, with multi-byte text).
- [ ] The menu key and a right click offer Quote from 900px (test by keyboard).

## Amendment 2026-12-07 (18): the thread fills a centered column

On a wide screen the thread sat in a 72-character strip at the pane's left, about 580 px wide. On a 4K monitor two thirds of the pane stayed empty. The event lines centred themselves across the whole pane, far from the posts, and the reply box ran the full width under them.

| Item | Rule |
|---|---|
| The column | An open thread is laid out in one column, at most 1,000 CSS px wide and centred in the pane. A narrower pane fills it, with today's 28 px padding at each side. The column holds the header row's contents (title and controls), the title block, every post, the day lines, the event lines, the activity line and the box with its Send. These all share the column's left and right edges |
| What fills it | A post's text, a card, a question, a table and a code block may use the column's full width. A quote line keeps its 52-character cut. A question card is as wide as the column |
| Event lines | Left-aligned with the posts' text, not centred across the pane |
| What stays | The left column, the thread list, System, Settings, the ticket screen and forms keep their own widths. Below 900px nothing changes |
| What it replaces | Where these differ for an open thread: "Measure" (the 72-character cap on the right pane) and Amendment 10's "Prose in the main column keeps the 72-character measure" |

At 1,000 px a line of the 16 px face holds about 115 characters, more than the 60 to 80 characters typesetting advice gives. The posts here are short paragraphs, lists and cards, and the column is the agreed trade between line length and empty screen.

Rejected: filling the pane with no cap. On a 4K monitor a line would run past 200 characters. Rejected: a 1,000 px column on the pane's left. All of the extra width would be empty on one side, which is the problem this amendment fixes. Rejected: keeping 72 characters.

### Tickets

### 55. The thread's column

Depends on: nothing.

Done when:
- [ ] At a pane 2,400 px wide, the posts, the header's title and controls, the event lines and the box each span the same 1,000 px, with equal space at the left and right of the column. In a window 1,280 px wide, whose pane is narrower than 1,000 px plus padding, they fill the pane less 28 px at each side (rendered tests at both widths).
- [ ] An owed question card is as wide as the column at both widths (test).
- [ ] An event line's left edge is the posts' text's left edge (test).
- [ ] The 390px layout, the System tab and the ticket screen render as before (existing tests pass unchanged).
- [ ] `console-sketch.html` shows the column.

## Amendment 2026-12-07 (19): one quiet bar names the thread, its place and its people

Amendment 16 put the title in the pinned bar and again, in full, as the first block of the thread, so at the top of every thread the title showed twice. The first block also held one line mixing three things: the piece of work, the members and who is next. "Who is next" said nothing the owner acted on. The bar's outlined buttons and the rule under it made the top of the thread look boxed in.

| Item | Rule |
|---|---|
| The bar, from 900px | One row, pinned: the place, then the title, then the members, then one ⋯ control. The place is the thread's piece of work, or General, followed by " / ", and is a link to it. The title is on one line, cut with an ellipsis. The members are drawn as their marks, one for every member, overlapping, the owner's mark first, followed by their count. Hovering or focusing them names every member, and pressing them opens that list |
| The place | A thread with work shows its piece of work. A thread with no work that is a Direct thread (the owner and one role) shows "<Role> / " and links to that role's Direct conversation. Any other thread with no work, one between two roles included, shows "General / " and links to General (D-382-1) |
| The bar, below 900px | Back, the title cut to one line, and ⋯. The place and the members are the first lines of the ⋯ sheet |
| ⋯ | The one control for the thread's actions, at every width. It opens the menu that is More's sheet below 900px: Rename, Move, Summarise, Mute (Unmute when muted) and Archive, each named as today. It has the accessible name "Thread actions". Summarise (Hide summary while the summary is shown) was added by ticket 17 (Console 17, t-120) with its route (D-382-3); it sends `POST /api/topics/{id}/summary` when the shown summary does not cover the newest post |
| The whole title | Pressing the title in the bar shows the whole title, wrapped, in a panel under the bar. Pressing it again, Escape or scrolling closes the panel. The title is also the bar's tooltip |
| How the bar looks | No rule under the bar and no outline on its controls. A soft shadow under it appears once the thread is scrolled from its top |
| The thread's first block | It holds only "About <ticket>." and the "Continues" and "Continued in" lines, when the thread has them. It holds no title, no members and no "is next" |
| What it replaces | Amendment 16's "The header" row and its ticket 51's criterion on the first block. Amendment 4's "Thread header" (the controls in the header from 900px; More's sheet is now ⋯ at every width). In "Mute" and "Archive", "in its header" now reads "in the ⋯ menu". Amendment 4's "Wording" row on "You're next" no longer applies in a thread |

Rejected: the bar's title fading in once the large title has scrolled away. It removes the duplicate but keeps a block the owner reads past on every thread. Rejected: the members as names in the bar. A thread of five or six roles fills the row and pushes the title into its ellipsis. Rejected: Mute and Archive as icons beside ⋯. They are one click quicker, but the bar is quieter with one control. Rejected: a second line in the bar for the place and the members, which makes the pinned bar twice as tall.

### Tickets

### 56. The thread's bar: place, title, members, ⋯

Depends on: ticket 55.

Done when:
- [ ] From 900px the bar is one row holding the place link, the title cut to one line, the member marks with their count, and ⋯, in that order. Below 900px it holds Back, the title and ⋯ (rendered tests at 390px and 1280px, with a title of 120 bytes and six members).
- [ ] ⋯ opens Rename, Move, Summarise, Mute or Unmute, and Archive at both widths, and each does what its control does today (tests). Below 900px the sheet's first lines are the place, as a link, and the members.
- [ ] Hovering or focusing the marks names every member, and pressing them lists the members (test by keyboard).
- [ ] Pressing the title shows the whole title wrapped under the bar; pressing it again, Escape and scrolling close it (tests).
- [ ] The bar has no rule under it and no outlined controls; its shadow shows only once the thread is scrolled (rendered tests at the top and scrolled).
- [ ] The first block shows no title, members or "is next", and shows the ticket and continuation lines when the thread has them (tests of a thread with and without).
- [ ] `console-sketch.html` shows the bar.

## Amendment 2026-12-07 (20): a channel beside a resizable thread, the thread's rail, question cards in prose, post actions

Mocks of the console on long threads found five things.

| Seen | Cause |
|---|---|
| A long thread is cramped beside its channel, and on a wide monitor the channel takes most of the screen | Amendment 10 opens a thread in a panel of a fixed 440px |
| A long thread hides what it decided, what it filed and what waits on the owner | Nothing gathers them: they are spread through the posts |
| A question with options written as a few paragraphs each reads badly | The card splits each option into fixed "for" and "against" lists, and a question does not always fit those two labels |
| Reply, Quote and Copy text take a dialog from 900px | A post's actions open the same sheet a phone uses |
| Section headings and rows in the lists take more height than their text needs | Headings are 16px with 26px above them |

### The thread beside its channel, from 900px

In this section "the thread pane" is what Amendment 10 calls "the rail": the column holding an open thread. "The rail" from here on is the thread's own rail, below.

| Item | Rule |
|---|---|
| No thread open | The channel fills the window beside the left column. Its entries are in one column, at most 820px wide, centred. The box to start a thread is at its foot, as wide as that column |
| A thread opened | The channel narrows to 400px and the thread pane takes the rest of the window. The opened entry is marked as in Amendment 10. The thread pane lays out its thread in Amendment 18's column, at most 1,000px wide and centred in the pane |
| Resizing | Every boundary between two columns can be dragged: the left column (180px to 340px), the channel (at least 320px, and never so wide that the thread pane is under 460px), and the rail (240px to 520px, its handle on its left edge). The handle is the boundary itself, 8px wide, with the resize pointer; it shows a 2px line in the accent colour while hovered or dragged. Each width is kept on the device, in local storage, and used again the next time |
| The keyboard | A handle takes focus. The left and right arrow keys move it by 16px, and Home and End take it to its least and greatest width. It is a `separator` with `aria-valuenow`, `aria-valuemin` and `aria-valuemax` in pixels |
| The thread by itself | The thread's bar holds an expand control, after the members. It hides the channel and the thread pane takes the width beside the left column. The same control, now named "Show the channel", brings the channel back at its kept width. The address keeps this state (`?solo=1`), so a reload or a link restores it |
| Closing | The bar's close control, after the expand control, closes the thread, and the channel takes the window again. Escape closes the thread only when no menu or drop-down is open; otherwise it closes that first |
| A narrow window | When the left column, 320px of channel and 460px of thread do not fit, the thread pane covers the channel and the left column stays, as Amendment 10's "Narrower windows" did from 900px to 1099px. Below 900px nothing changes: the thread covers the screen |
| What it replaces | In Amendment 10, "The rail" (the fixed 440px) and "Narrower windows". Amendment 10's "Moving about", "The address" and "System" hold for the thread pane. Amendment 18 holds inside the thread pane |

Rejected: Amendment 10's fixed 440px panel. Long threads, which take most of the owner's reading, are cramped in it, and on a wide monitor the channel takes the spare width. Rejected: fixed widths the other way round, a narrow channel beside a wide thread with no handle. It reads well for one thread, but scanning a channel with a thread open then needs a wider channel. Rejected: a setting for the layout. Dragging gives every width between the two, and nothing has to be named.

### The thread's rail

A long thread gets a rail on the right of the thread pane that gathers what the thread decided, filed and waits on.

| Section | What it holds, in this order | Source |
|---|---|---|
| Summary | The thread's summary text, then "Summary as of <time>. Update", where Update runs Summarise. With no summary yet, a "Summarise" control only | `topic_summaries`, as Summarise today |
| Waiting on you | Each question in the thread put to the owner (its `to` is `owner`) that is not answered, and each ticket in the two ticket sections below that is parked on the owner (parks.md). A row per item | The thread's posts; `refs[]` below |
| Decisions | Each answered question in the thread: its question, and under it the option chosen, in bold. Pressing a row scrolls the thread to the card | The thread's posts |
| Tickets this thread made | Each ticket filed from the thread, open first, then done. Three or more done tickets fold into one row, "<n> done", that opens in place | `refs[]` with `made_here` |
| Also mentioned | Each other ticket a post in the thread names | `refs[]` without `made_here` |
| Continues, Continued in | The threads this one continues or is continued in | `continues`, `continued_in` |

A section with nothing in it is not drawn. A thread whose rail would hold nothing has no rail and no rail control.

| Item | Rule |
|---|---|
| A row | A glyph 7px wide, the title, and the reference at the right in 11px grey. The title wraps and is never cut. Glyphs: an open ticket a hollow circle, a done one a green tick, a waiting item an amber dot, a thread a chevron. Pressing a ticket row opens the ticket's page; pressing a thread row opens the thread |
| Where it shows | Beside the thread when the thread pane is at least 850px plus the rail's width; the posts' column then keeps clear of it. Otherwise the rail is behind its control, below |
| The control | One glyph in the thread's bar, before the expand control: a panel, with an amber count of the items in "Waiting on you" when there are any. Its accessible name is "Thread details" and states the count. When the rail is beside the thread, pressing the control hides the rail or shows it again, and the control shows as pressed while the rail shows; the choice is kept on the device. When the rail is behind it, pressing it drops the rail down as a panel under the bar, 360px wide and at most 72% of the window's height, scrolling inside; Escape, pressing outside it or pressing the control again closes it |
| Below 900px | The control is the first line of the ⋯ sheet, "Thread details", with the count, and opens the rail as a full sheet |
| One rail | A thread has one rail. A thread of questions shows them in its "Waiting on you" and "Decisions" sections; there is no separate list of decisions |

Rejected: a count chip in the bar and no rail. It shows that something waits but not what. Rejected: the rail always beside the thread. In a thread pane of 900px it leaves the posts a 600px column.

### The question card

A role writes a question's options as prose. The card draws what the role wrote; it adds no labels of its own.

| Item | Rule |
|---|---|
| Order | The question in bold; the context paragraphs; each option; the choice buttons and "Add a note" at the foot |
| An option | Its key in a small filled square and its label, as a heading. Under it, inset by 28px, the option's `body` paragraphs. A hairline separates the options |
| The recommendation | On the recommended option, between its heading and its body, one line in the accent colour: "<Role> recommends this." in bold, then `recommendation`. No separate recommendation block |
| An old question | A question whose options have `for` and `against` and no `body` draws each as plain paragraphs, the `for` lines then the `against` lines, under the option with no label. A `recommendation` that starts with the option's key and a full stop ("A. ...") is drawn without that prefix |
| Answered | The card folds to one row: a tick, the question, the chosen option in a green chip, and "Show", which unfolds the whole card. The answer's own post is not drawn separately; a note given with the answer shows under the folded row |
| Width | The card is as wide as the thread's column (Amendment 18). Prose in it keeps 68 characters at most |

Rejected: options as tiles in a grid. Tiles of different lengths leave large empty areas and a grid breaks past two or three options. Rejected: a table of options against criteria, which suits only some questions. Rejected: fixed "For" and "Against" labels, which do not fit every question. Rejected: the recommendation as a box after the context. It sits away from the option it names.

### A post's actions, from 900px

| Item | Rule |
|---|---|
| The hover bar | While a post is hovered or has focus, a small bar shows at its top right, overlapping its top edge by 14px: Reply, Copy text, Copy link, and ⋯, each an icon with a tooltip and an accessible name. The post's background takes a faint tint |
| The menu | A right click anywhere on a post, ⋯ in the hover bar, or the menu key or Shift+F10 on a focused post opens a menu: at the pointer for a right click, under ⋯ otherwise, kept inside the window. Rows: Quote (only when text in the post is selected), Reply, Copy text, Copy link, each an icon, a label and its key (Q, R, ⌘C). Escape, a click outside or scrolling the thread closes it. Arrow keys move through it and Enter acts |
| Copy link | Copies the address of the post: the thread's address with `/post/<id>` after it. Opening that address opens the thread scrolled to the post, which is marked for 2 seconds. `#<post id>` in a body keeps linking as it does |
| Below 900px | A long press on a post opens a sheet of the same rows, each a compact row with its icon, not a full-width button |
| What it replaces | Amendment 16's "Replying to one post": its sheet from 900px, and its Reply control on hover. Its long press below 900px and its menu key hold, with the rows above |

Rejected: the hover bar alone. A right click is the habit of every chat app, and the menu is where actions the bar has no room for go. Rejected: the menu alone, which the owner has to know to open. Both open one menu.

### Spacing

| Item | Rule |
|---|---|
| Section headings | In the left column, the lists, the channel and the rail: 13px, weight 600, the quiet colour, 14px above and 6px below. This replaces the 16px headings with 26px above |
| Day lines | 12px, a hairline each side, 14px above and 4px below |
| A channel entry | 10px above and below. The mark 34px. The root text 15px, cut at eight lines at every width (Amendment 2026-12-09 (23), "An entry") |

### Contract changes

| Where | Change |
|---|---|
| The question body | `options[]` takes `body` (string[], one string a paragraph, at least one). An option needs `body`, or both `for` and `against`; `yard post --kind question` refuses one with neither, writing nothing. `for` and `against` stay readable for the questions already stored |
| `GET /api/topics/{id}` | `question.options[].body` when present. `refs[]`: each ticket named in the thread or filed from it (its `topic` is this thread), once: `id`, `title`, `state`, `made_here` (bool, the ticket's `topic` is this thread), `waits_on_owner` (bool), and `ref`, the text to show (`t-<n>`, or `#<issue>` for a ticket with a GitHub issue). A post names a ticket by `t-<n>`, or by the address of its GitHub issue in a repo yard holds tickets for. A name the store does not hold is left out |
| Board | A ticket gains `topic` (integer or null): the thread it was filed from. `yard ticket new --topic <id>` sets it; a ticket filed without it is never `made_here` |
| Writes | None. The widths, the rail's hidden state and the thread-by-itself state are the device's, not the server's |

### Tickets

### 57. A post's actions: the hover bar, the menu, a post's address

Depends on: ticket 56.

Done when:
- [ ] At 1280px, hovering a post or focusing it shows the hover bar at its top right with Reply, Copy text, Copy link and ⋯, each with an accessible name; the post takes the tint (rendered test).
- [ ] A right click on a post opens the menu at the pointer, kept inside the window at each corner; ⋯, the menu key and Shift+F10 open it under ⋯; Quote is in it only with text of the post selected; Escape, a click outside and scrolling close it; arrow keys and Enter work it (tests).
- [ ] Copy link copies the thread's address with `/post/<id>`; opening that address scrolls to the post and marks it for 2 seconds (test).
- [ ] At 390px a long press opens the sheet with the same rows as compact rows (rendered test). No dialog opens from 900px.
- [ ] `console-sketch.html` shows the hover bar and the menu.

### 58. The question card in prose, folded when answered

Depends on: ticket 55.

Done when:
- [ ] `yard post --kind question` accepts options with `body`, accepts options with `for` and `against`, and refuses an option with neither, writing nothing (tests).
- [ ] `GET /api/topics/{id}` returns `options[].body` when stored; the fixtures hold one question with `body` options, three options of three paragraphs each, and one with `for` and `against` (test, and `console/check.sh`).
- [ ] The card draws the question, the context, each option with its body inset, and "<Role> recommends this." with the recommendation on the recommended option; it draws no "For" or "Against" label (rendered tests of both fixtures at 1280px and 390px).
- [ ] A recommendation starting "A. " is drawn without the prefix (test).
- [ ] An answered card is one row with the tick, the question, the chosen option and Show; Show unfolds it; the answer's post is not drawn separately and a note given with the answer shows under the row (tests).
- [ ] Every brief and charter in `yard/briefs/` that tells a role how to write a question describes `body` as the option's prose and stops asking for `for` and `against`.

### 59. Spacing: headings, day lines, channel entries

Depends on: ticket 56.

Done when:
- [ ] Section headings in the left column, the lists, the channel and the rail are 13px, weight 600, with 14px above and 6px below; day lines and channel entries follow "Spacing" (rendered tests at 1280px and 390px, compared with the shots from before).

### 60. The thread's rail

Depends on: ticket 56.

Done when:
- [ ] `tickets.topic` is added by a migration; `yard ticket new --topic <id>` sets it and refuses an id that is not a thread (tests).
- [ ] `GET /api/topics/{id}` returns `refs[]` for `t-<n>` and for GitHub issue addresses in repos yard holds, each ticket once, with `made_here` and `waits_on_owner`; a ticket filed from the thread and never named in it is listed; a name the store does not hold is left out (tests through the HTTP server, with a thread naming one ticket twice, one filed and never named, and an unknown one).
- [ ] "Waiting on you" holds only questions put to the owner; an unanswered question to a role is not in it or in the count (test).
- [ ] The rail draws the sections in order, leaves out an empty one, and folds three or more done tickets into one row; a thread with nothing for the rail has no rail and no control (rendered tests).
- [ ] With the thread pane at 1,400px the rail is beside the thread and the control hides and shows it, kept after a reload; at 1,000px the rail is behind the control and drops down, closing on Escape and a click outside (tests).
- [ ] The control's count is the number of items in "Waiting on you", and its accessible name states it (test). Below 900px "Thread details" is the first line of the ⋯ sheet and opens the rail as a sheet (test at 390px).

### 61. The thread beside its channel, resizable

Replaces ticket 40, which is closed unbuilt. Depends on: tickets 31, 38 and 55.

Done when:
- [ ] At 1440px with no thread open, the channel fills the window beside the left column, its entries in a centred column at most 820px wide (rendered test).
- [ ] Opening a thread narrows the channel to 400px and marks the entry; the thread pane takes the rest (test).
- [ ] Dragging each handle, or moving it with the arrow keys, Home and End, changes that width within its limits; each width is kept after a reload; each handle is a `separator` with its values (tests).
- [ ] The expand control hides the channel and "Show the channel" brings it back; `?solo=1` restores it after a reload; the close control and Escape close the thread (tests).
- [ ] At 1000px the thread pane covers the channel and the left column stays; at 390px nothing changes (tests).
- [ ] Ticket 40's criteria on "Moving about", Needs you and the address pass here. `console/shots.sh` takes a channel at 1440px with no thread, with a thread, and with the thread by itself.

## Opening and closing text that is cut short

A long post shows its first 2,000 bytes and "Show more" (Amendment 2026-12-05 (2)); a code excerpt under "The whole change" shows its first lines and "<n> more lines" (Amendment 14). Opened, the control that closed it sat above the text it opened, so a reader at the end had to scroll back up to fold it (D-362-1).

- The control that closes sits at the foot of the opened text. While the text is open nothing is drawn above it; while it is closed, "Show more" or "<n> more lines" sits after the first part, as before.
- It reads "Show less", for posts and code excerpts alike.
- On close, "Show more" (or "<n> more lines") is brought fully into the part of the thread that the sticky header and the composer do not cover, by the least scroll, at once and never smoothly; when it is already fully there nothing scrolls. It then has focus.
- Each control is a button that carries `aria-expanded`: `false` on the one that opens, `true` on "Show less".

A card from `yardd` keeps "Show the detail" and "Hide the detail" (Amendment 14, "The detail"): its detail is a fold that holds a command and log names, not text cut short, and this section does not change it.

## Amendment 2026-12-08 (21): the phone's bars float over the content

Under 900px the console drew its controls as full-width strips: a header across the top of home, a bar across the top of each channel and thread, and a bottom bar along the foot. Settings was a gear at the top of home, so it could not be reached from inside a channel, and home's header and search row took the top of the screen even after the owner scrolled. A prototype tried on an iPhone settled the layout below. From 900px nothing changes.

| Item | Rule |
|---|---|
| Floating controls | Under 900px the bottom bar, the box and the controls at the top of a channel and a thread float over the content. Each is a panel with fully rounded ends, set 12px in from the screen's sides, with a soft shadow. Its corner radius is half its height, and its shadow is 0 4px 16px at 15% black. Its fill is the page's colour at 70% to 80% opacity, with the content behind it blurred by 16px to 24px. The content scrolls under the panels, and its first and last lines can be scrolled clear of them. When the device asks for reduced transparency, the fill is solid. Posts, rows and cards stay solid. A control that shows only an icon has an accessible name: "Back", "Search", "More". Focus moves through the top controls, then the content, then the box, then the bottom bar. With reduced motion asked for, controls appear and go without a fade |
| The bottom bar | Home, System, New thread and Settings, each an icon over its label and at least 44px tall. The current tab has a tinted pill behind it. System's icon is a pulse line with a green dot while the system runs. While it is paused, the label reads "Paused". The bar shows on every screen under 900px: home, a channel, a role's page, a thread, search, System and Settings. Its bottom edge sits max(10px, the bottom safe-area inset − 10px) above the screen's foot, so it is close to the home indicator but clear of the screen's rounded corners. On a screen with no inset, such as one held sideways or a narrow browser window, that is 10px |
| Home's top | "Yard", large and left-aligned, then the search row (Amendment 11). There is no bar above them and no status line; the system's state is on System's tab. Once the search row's bottom edge has scrolled above the top safe-area inset, two floating controls appear there: a pill on the left with Yard's mark and "Yard", and a round search button on the right that opens search as the search row does. Neither shows while any of the search row is in view. The pill does nothing when tapped |
| Home's rows | Each row is one line. Needs you is one row, "Needs you" with the number of threads the owner owes at its right as other counts are drawn, which opens the Needs you list; it replaces Amendment 5's card. With none it reads "Nothing needs you", with no count, and still opens the list. Then "Channels" and a row per channel, then "Direct" and a row per role holding its mark and name. A row holds no description and no activity line. Counts and bold follow Amendment 5. System is not a row: it is in the bar |
| A channel's top | A round Back button, a pill holding "# <name>" over one line of "<n> open, <m> need you": n counts the channel's threads that are not closed, and m those the owner owes. With m at 0 the line reads "<n> open"; with one, "1 needs you", a round search button that opens search with In set to the channel (Amendment 11), and a round ⋯. A role's page is the same, with the role's name and no "#". Back goes to home |
| A thread's top | A round Back button, the title in a pill on one line cut with an ellipsis, and a round ⋯. These are Amendment 19's controls below 900px, drawn as floating controls. Back goes to the channel, the role's page or the Needs you list the thread was opened from, or else to the thread's own channel |
| Back | The Back button goes to the place this table names, by setting the hash as any other move does. It does not step back through the browser's history. The browser's own back, and the system's back swipe, still step through the hash as the opening section rules. The page adds no swipe of its own |
| The box | In a channel and a thread the box is a one-line pill, 44px tall, floating above the bottom bar. On focus it opens to two lines and grows with its text to eight, as Amendment 2 rules, and Send shows while it is open or holds text |
| Channel entries | The reply line's marks are every member's mark, the owner's included, in order of the member's name |
| Times | A time follows the device's 12-hour or 24-hour setting, in figures of one width |
| The top inset | The top controls sit the top safe-area inset below the screen's top edge, applied once |
| What it replaces | Under 900px: the opening section's "the tabs in a bottom bar", and its `HH:MM` for times. Amendment 5's "Header" status line and its "Bottom bar" row. In Amendment 10's "The Archived list" row, "The bottom bar holds Home, System and the new-thread button". Amendment 13's gear at the top of home; Settings is reached from the bar. Amendment 5's "the marks of up to three roles that replied, latest first". Amendment 5's "Needs you" card of up to five rows, now one row. Amendment 2's reply box that "starts at two lines" while it is not focused. From 900px each of these stands |

Rejected: full-width bars at the top and foot. They are the simplest to build and mark the screen's edges plainly. But every screen reads as boxed in, and the list cannot use the space beside the controls. Rejected: a large title that shrinks into a thin centred bar on scroll, as iOS draws it by default. It moves the title from left to centre and still spans the width. Rejected: a fixed band holding the title and the search row. It is always in reach, and it costs about 110px of every screen. Rejected: Apple's Liquid Glass. Rune, the app's toolkit, has no iOS backend for the system's materials and cannot place a native view inside its own drawing. The blur here is drawn by the page, and the app can draw the same. Rejected: no bottom bar in a channel or a thread, to leave the foot to the box. Then Home, System and Settings are only reachable by going back, and with the box floating above the bar both fit. Rejected: Settings as a gear at the top of home. It cannot be reached from a channel or a thread, and the bar has room.

### Tickets

### 62. The phone's floating bars

Depends on: tickets 24, 30, 31, 42, 46, 47 and 56.

Done when:
- [ ] At 390px the bottom bar holds Home, System, New thread and Settings, each with its icon and label and at least 44px tall. It shows on home, a channel, a role's page, a thread, search, System and Settings (rendered tests of each screen).
- [ ] The bar, the box and the top controls of a channel and a thread are panels set 12px from the sides, with a radius of half their height, the shadow, and a fill of 70% to 80% opacity over a blur. Icon-only controls have their accessible names, and focus moves in the order the table gives. Content scrolled under them shows through the blur. With reduced transparency asked for, the fill is solid (rendered tests in both).
- [ ] The first and last entries of a channel, home and a thread can each be scrolled clear of the panels (tests at 390px).
- [ ] Home opens with "Yard" and the search row and no bar above them. The Yard pill and the round search button show only once the search row has scrolled under the top. The button opens search with the box in focus (tests at the top, with half the search row in view, and scrolled past).
- [ ] Home's rows are one line each, with Needs you as one row with its count, or "Nothing needs you" with none, no System row, no status line and no gear (test).
- [ ] A channel's top holds Back, the name and its open and needs-you line, search and ⋯. Its search opens with In set to that channel. The line reads "3 open", "3 open, 1 needs you" and "3 open, 2 need you" for those counts. Back goes to home (tests).
- [ ] A thread's top holds Back, the title cut to one line and ⋯. Back goes to the place the thread was opened from (tests from a channel, a role's page and the Needs you list, each landing there). The browser's back still steps through the hash (test).
- [ ] The box is one line above the bar, and on focus opens to two lines and grows to eight (test).
- [ ] An entry's reply line shows every member's mark in order of name (test).
- [ ] A time reads 9:08 PM with the device set to 12-hour and 21:08 with it set to 24-hour (test).
- [ ] System's tab reads "Paused" while the system is paused (test).
- [ ] At 1280px every screen renders as before (existing tests pass unchanged).
- [ ] `console/shots.sh` takes home at the top and scrolled, a channel and a thread at 390px in light and dark.

## Amendment 2026-12-08 (22): Slack style throughout, reactions, and the Mac without a home page

The console began as a forum: a list of threads, each a title with its headline, filed away when finished. Amendment 5 turned a channel into a chat, and Amendment 10 kept a done thread where it was, but rules from the forum stayed in force beside them. A done thread was dimmed and labelled, an entry was plain text cut at 600 bytes, a new thread's box arrived with `#<slug>` or `@<role>` typed in, muted threads sank to the foot of a list, and "All threads" and "Yours, nothing needed" survived from the three-column layout. A mock at Mac width settled what replaces them. Every rule below replaces a rule above where the two differ, at every width unless it names one.

### Every place reads as a chat

| Item | Rule |
|---|---|
| Order | A channel and a role's page are timelines: one entry per thread, open or done, by when the thread started, oldest at the top, with a line for each day. Each opens at the newest, and scrolling up loads older entries 30 at a time. Needs you and search results stay lists |
| An entry | The mark and name of who started the thread, the time, and the root post drawn as Markdown, as a post is (console-cards.md, Markdown in the page), cut at three lines when the place is at least 560px wide and two below, with no "Show more" and no "…" drawn by the page. Pressing the entry opens the thread. Under it the reply line of Amendment 21, at every width: every member's mark in order of name, the reply count and the time of the last reply |
| No title | An entry shows no title: the first post says what the thread is about. The title stays where a thread must be named in one line: the thread's bar, search results, Needs you, notifications and Forward's picker |
| A done thread | Drawn exactly as an open one: not dimmed and with no "Done" beside the name. It is never unread and never carries the "needs you" tag. Inside, one quiet event line at the foot names who marked it done, and the box's empty text reads "Reply (reopens the thread)" |
| A muted thread | Stays where it started, drawn as any other entry, with a small muted glyph after the name. Nothing sorts it last and no "Muted" heading is drawn. What mute stops is unchanged (Amendment 4, "Mute") |
| A role's post | Drawn in full in every thread, open or done, with "Show more" past 2,000 bytes. The headline is what a notification and search show. A card from `yardd` keeps its own "Show the detail" |
| Between roles, for the CLI | The page has no Between roles ("Every channel is one kind" below). `GET /api/topics?between=roles` stays for the CLI exactly as Amendment 16 gives it: latest post first, 50 to a page |
| What goes | The "All threads" link and view, and `all=1` as a list the page draws: search finds any thread. The "Yours, nothing needed" subheading, and the "Needs you first" ordering of a place: a thread that needs the owner carries the tag where it is, and Needs you lists them all |

### Words on the page

The page says what a thing is, in plain words. Railway words name the product, the roles and the machines (yard, switchyard, surveyor, roundhouse), never a state or an action. Every word the page shows, and the store's word under it:

| The page says | The store and this doc also say |
|---|---|
| Channel | piece of work, `works` row, place, stream |
| Thread | topic |
| Post | post |
| Direct | Direct conversation, standing topic |
| Needs you | the reader owes |
| Done | closed, archived |
| Reaction | reaction |
| Ticket | ticket |
| Parked | park |
| System | lanes, slots, waits, main's state, quota |

The page's places are Chat (Needs you, channels, Direct), Tickets, System and Reports. They are yard's, as an app; they are not what every app on Fiber has.

### Every channel is one kind, and shows every thread

| Item | Rule |
|---|---|
| What a channel lists | Every thread placed in it, the owner a member or not. A thread the owner is not in is drawn as any other entry; the owner's mark is absent from its reply line. It never makes the channel bold or adds to a count, and is never in Needs you unless the owner comes to owe in it. The owner's reply in it makes the owner a member |
| No streams | A stream is a channel. `works.kind` goes; a keeper and keyed threads (`--key`, one thread per thing, as flaky tests use) are options any channel may have. `yard work open --stream` becomes `yard work open --keeper <role>`, and a channel with a keeper does not leave the list when quiet. The page never shows "stream" |
| Between roles | Goes. Every channel lists every thread, so General already holds the role threads that have no channel of their own, and a role thread about a channel's subject is in that channel. `GET /api/topics?between=roles` stays for the CLI |
| Bold and counts | A channel is bold while a thread the owner is in holds an unread post. Its count is the threads in it that need the owner |

### Notices live on the ticket; chat is conversation

| Item | Rule |
|---|---|
| A notice to a role | Yard's notice about a ticket (a park, a stop, a repaired conflict, outside comments, a wait) is a line in the ticket's activity log and is delivered to the role as now. It opens no thread and is drawn in no channel |
| A ruling | `yard unpark`, `yard settle` and `yard park move` by a role require a reason (`--ruling`). It is stored as `ruling` on the event the command appends (`unparked`, `findings.settled`, `park.moved`; contracts.md) and drawn on that event's activity line. The command with no reason is refused: "a role's <command> needs --ruling: the reason, in one line" |
| A notice to the owner | Is in Needs you and opens the ticket's page with its park at the top. One with no ticket (main red, CI queued, GitHub not answering) is a post from coordinator in its Direct conversation |
| Existing notice threads | yardd's roots with no reply from a role or the owner are closed (done) by a migration; their lines stay in each ticket's log |

### The ticket page

One column at every width. In order:
- The park, when parked: its reason, then Unpark, Move to a role and Reply in a thread when it is the owner's.
- The title, then one line of facts, wrapping only when the column is too narrow: state, `t-<n>`, the pull request, Changes, the issue, review rounds, jobs with their cost, the goal with a flag mark, each label as a chip, and each thread that mentions the ticket as a speech mark and its place ("#flaky-tests", "Coordinator"). No fact carries a caption such as "Goal" or "Labels". The goal and each label open Tickets filtered to that goal or label; a thread mark opens the thread. A fact with no value is left out.
- Problem as prose, then Done when as a checklist, ticked once the ticket merges.
- Activity: one timeline, oldest first. Failed checks with their log, review findings inline, parks, a role's action with its reason, the merge, and threads about the ticket stand out. Routine steps are the rest: a claim, a job's start and end, a passed check, a push, passed CI and a review with no finding. Each run of them between two that stand out is one quiet line naming them, which opens to the steps.
- Decisions, Spend and Blocks are drawn only when they hold something.

### What a ticket carries

Every fact on a ticket is one of three sorts, by who sets it and what reads it.

| Sort | Facts | Rule |
|---|---|---|
| Kept by yard | State (queued, running, parked, waiting, done); what it waits on (a ticket, a hold's date, a park's role); who owes the next step; who filed it and when; jobs, rounds and spend; its issue, PR and thread | Never set by hand and never a label |
| Set at filing, read by code | Repo; kind (bug, task); tier; goal, one or none; priority | Fields, checked on entry, one value each |
| Added to find things | Labels: free text, any number. An area is a label, `area:<name>`, since it never finishes and a ticket can touch two | No code acts on a label |

A goal is what the work is for and finishes when its last ticket merges. Goals are rows of `goals` (`name`, `rank`); `yard goal rank <name> <n>` sets the rank, lower first, and a goal first named on a ticket is created ranked last. The migration creates one goal per existing milestone, ranked in the order the milestones were first used; a ticket with no goal ranks after every goal. A goal is, for Fiber, a release (`v0.0.2`), for yard a goal such as an amendment's tickets or `health`. Work runs in goal order, and within a goal by priority, which puts what needs the owner's iteration ahead of internals. Today's `milestone` becomes the goal, the empty `labels` field holds labels, the series word in a title ("Console 62:") becomes an `area:` label (the goal comes from the milestone), and the unused `works.kind = design` goes.

Rejected: labels for everything, as GitHub does. GitHub has no state machine, so its labels carry state (`blocked`, `needs-plan`); yard's state is kept by yard, and a field read by the dispatcher cannot be misspelled. Rejected: goal order alone, with no priority. Within a goal, the owner's loop needs to run ahead of internals.

### Channels are not tied to tickets

A channel is a place to talk, made when someone needs one. No channel follows a goal or a label, and a ticket names no channel. A thread with a post whose text names `t-<n>` is linked to that ticket: `GET /api/tickets/{id}` gives `threads[]`, `{topic, title, place}`, and the page lists them. A role continuing a ticket's conversation replies in the thread it is already in. With none, it starts one in the channel whose subject fits, and when no channel fits it opens a new one (`yard work open <name>`) rather than piling the thread into General. General is for what spans the whole factory.

Rejected: a channel per label (`#console` for `area:console`) or per goal. A ticket with two areas has no single home, and every labelling decision would also decide where people talk. With notices on the ticket's log, a ticket has little conversation, and its page gathers what there is.

### The Tickets place

| Item | Rule |
|---|---|
| Order | Newest first by ticket number, every ticket open or done, so any ticket is found here. A sort menu also offers oldest, recently updated (the time of the ticket's latest event) and goal order (goal rank, then priority, then number) |
| A row | GitHub's two lines. The first: a state mark, the title, then the ticket's labels and a `bug` mark for a bug. The second, quiet: `t-<n>`, "filed by <who> <age>", and the goal. At the right, what it is doing or waiting on, from the ticket read's `park`, `running`, `hold_until` and `blocked_by`: a park's cause and for whom; a running ticket's step and host; a hold's date; "waits on t-<n>" for the first open blocker |
| Above the list | A text filter; tabs with counts for Open, Running, Parked and Done; menus for Labels, Goal, Kind, Repo and sort. The Labels menu shows each label's open and done counts |
| No grouping | A label or a goal is a filter, not a group |
| Long titles | A title wraps in full, never cut with an ellipsis. A title too long for a row is fixed where it is written, not hidden in the list |
| A press | Opens the ticket page in the right pane |

### Fuel, in System

Amendment 13's subscription tiles become a fuel gauge. Quota is the fuel yard burns to do work; spend is what work cost, in dollars, and the two are reported apart.

| Item | Rule |
|---|---|
| A row | One per subscription: its name, its window (weekly, monthly) and reset day; a bar of what is left; "<n>% left", the burn rate as "<n>% a day" over the last 24 hours, and either "<n>% left at reset" or "runs out in <time>" |
| The projection | A tick on the bar at what will be left at reset at the current burn rate. A row whose projection is below empty is drawn in the warning colour with a mark and the words, never colour alone |
| The sentence | System's third sentence names the first subscription to run out before its reset: "At this rate <name>'s <window> quota runs out <when>, <n> days before it resets." Amendment 13's `quota_warn_pct` sentence is replaced by it |
| Needs you | Nothing. Yard checks fuel before it starts work; the gauge informs and asks nothing |
| Readings | yardd records a reading per subscription from the quota source (models.md section 2) at most every 15 minutes in `quota_readings` (`provider`, `quota_key`, `at`, `percent_left`, `resets_at`), kept 30 days |
| The burn rate | Over the readings of the last 24 hours, in order: the sum of each drop from one reading to the next, where a rise (a reset) counts as zero, divided by the hours the readings span and multiplied by 24. Projected at reset: `percent_left` minus the rate times the days to `resets_at`. Below zero, it runs out in `percent_left` divided by the rate, in days |
| Too few readings | With fewer than two readings in the window the row shows "<n>% left" alone: no rate, no tick, and the row is not named in the sentence |

Rejected: a gauge always drawn in the sidebar. Six subscriptions do not fit, the lowest alone hides the rest, and yard, not the owner, decides whether there is fuel to start work.

### Reports

| Item | Rule |
|---|---|
| Range | This week, 30 days, 90 days |
| The sentences | Up to four, as System opens: merged against filed and what that did to the open list; the median and one-in-ten time from filed to merged; parks, parks per merge and the two largest causes; spend in dollars, saying how many jobs have no cost recorded when any lack one |
| Charts | One per question, a bar per day: merged and filed side by side; parks stacked by cause, the four largest named and the rest as Other; spend in dollars. Each has a legend when it has two or more series, a value on each bar's total, and a hover with the day's numbers |
| Findings | Review findings by cause over the range, as one line of counts |
| Spend | Dollars from jobs' recorded cost. Quota is not here; it is fuel, in System |

Rejected: spend as quota used. Quota windows reset at different times and cannot be summed; dollars are absolute.

### Done is a state, not a button

| Item | Rule |
|---|---|
| What done means | Unchanged: the board's close. Nobody owes in the thread and it leaves every role's open list and Needs you |
| Who closes | Whoever finishes the work. A member role closes a thread once it owes nothing in it, the thread holds no unanswered question to the owner, and its piece of work, if any, is merged or closed; otherwise the close is refused naming the first that fails ("you owe a reply in it", "a question to the owner is open", "t-<n> is not merged or closed"); this now includes a thread the owner started. `yardd` closes its cards when they are handled, as today. This replaces "A topic the owner started is closed only by the owner or by `idle_close_days`" in "Closing" |
| The owner's control | "Mark done", the last item of the thread's ⋯ menu, under a separator. One press, no confirm and no Undo bar. A done thread's ⋯ holds "Reopen" in its place |
| Reopening | The owner's reply reopens and posts in one write, as Amendment 10 rules. A role reopens with `yard topic reopen --why` as today |
| What goes | Done in the header, on rows, in a swipe and in the hover controls; the foot line with Undo; the dimmed entry; every remaining "Archive" and "archived" word, Amendment 19's ⋯ list included, which now ends with Mark done |

### The box starts empty

| Item | Rule |
|---|---|
| Every box | Starts empty. Nothing is typed into it for the owner. Typing `@<role>` or `#<slug>` picks as Amendment 17 rules |
| Its empty text | Names where the message goes: "New thread in #<slug>" or "New thread in General" in a channel, "Message <Role>" on a role's page, "Reply" in a thread, "Reply (reopens the thread)" in a done one, and "New thread" from home, Needs you or System |
| A role's page | Its box starts a new Direct thread with that role (Amendment 5, "Writing"), with no role control |
| What it replaces | Amendment 17's "Where the owner starts". The empty texts in Amendment 17's "The role control" row. Amendment 5's "The role control of ticket 28 is in it". The standing-topic rule of "The Direct composer" |

### The Mac has no home page

| Item | Rule |
|---|---|
| From 900px | No home page. The console and the app open to the place the owner last had open, General on the first run. `#home` stays a known tab and opens that place too; a hash naming no known tab still shows Needs you. The left column is home: Needs you with its count, Channels, Direct, then a Yard section of Tickets (with the open count), System and Reports. Those three are yard's own places, as an app's screens: another app on the same primitives brings its own |
| Under 900px | Home stands as Amendment 21 draws it |

### A post's actions

| Item | Rule |
|---|---|
| The hover bar, from 900px | Replaces Amendment 20's. While a post or a channel entry is hovered or has focus: "+1", 👍 and 👀, each reacting in one press; Add reaction, which opens a picker of every emoji with a search field; Reply in thread; Forward; and ⋮. Each has a tooltip and an accessible name |
| Reply in thread | On a channel entry it opens the thread beside the channel with its box in focus. On a post in a thread it is Amendment 20's Reply, which quotes the post |
| ⋮ and the right click | One menu, as Amendment 20's: Quote (only with text in the post selected), Reply, Copy text, Copy link, then a separator and Share… |
| On iPhone | A swipe right on a post or an entry replies, as Reply in thread does. A swipe that starts inside a block that scrolls sideways (a wide table, a code line) scrolls it and does not reply, which answers Amendment 16's reason for rejecting the swipe; the system's back swipe from the screen's edge is unchanged. A long press on a post or an entry shows the reaction row ("+1", 👍, 👀, Add reaction) above the menu: Reply, Forward, Copy text, Copy link, Share…. Rows in lists have no swipe; a long press on one opens that thread's ⋯ menu |
| Share… | Opens the system's share sheet (`navigator.share` in the page) with the selected text or the whole post as a quote, then "— <Name>, in <place>". No link: the address works only for the owner. With no share sheet, it copies the same text and says "Copied" |
| Forward | Opens a picker of channels and roles. Choosing one opens a new thread there with the post quoted and "Forwarded from <Name> in <place>" linking the original, in the box, for the owner to add to and send |

### Reactions

Anyone in a thread may react to a post: the owner and every role. A reaction is delivered the way text is, so a role learns of it as it would of a reply, and yard gives no reaction a meaning of its own.

| Item | Rule |
|---|---|
| What is stored | One row per post, reactor and emoji, in `reactions` (`post_id`, `by`, `emoji`, `at`; key `post_id, by, emoji`). Any single emoji, and yard's own "+1", which is drawn as a "+1" chip and means agreement. 👍 means "go ahead" or "OK" and is a separate reaction. Reacting twice with the same emoji does nothing; removing one that is not there does nothing |
| Writes | `POST /api/posts/{id}/reactions` `{"emoji": "..."}` and `DELETE` with the same body, from the owner. `yard react <post> <emoji> --from <role>`, and `--remove`. A reactor must be a member of the thread, or the owner. A closed thread takes reactions and stays closed |
| Reads | Every post in a thread read, and each entry's root, carries `reactions`: a list of `{"emoji", "by": [...]}` in the order each emoji was first used |
| Drawn | Chips under the post: the emoji and its count, tinted when the owner is among them. Pressing a chip adds or removes the owner's reaction. Hovering it names who reacted |
| Delivered | A reaction reaches the post's author as an inbox item that reads "<Name> reacted <emoji> to your post <id>: <its first line>", and wakes the author as a post addressed to it would. It is sent 5 seconds after the reaction; removed within those 5 seconds, it is not sent, and several reactions in them arrive as one item. A reaction to one's own post, and a removal after the item is sent, send nothing. A reaction to the owner's post marks the thread unread and sends no notification. In a muted thread nothing wakes the owner |
| What a reaction is not | An answer to a question card, an approval of anything on the keep list, or a request. Nothing replies to a reaction. Roles' briefs gain one line: react "+1" to agree instead of posting agreement, and react as a person would, sparingly |

Settled in D-448-1:

1. Unread from a reaction. A thread is unread for the owner when Amendment 5's post rule holds, and also when it holds a reaction by anyone but the owner, to a post the owner wrote, whose `at` is later than the time on the owner's `reads` row; with no `reads` row, any such reaction counts. `POST /api/topics/{id}/seen` moves that time forward on every call, even when the post id does not change, so opening the thread clears the mark. The same test feeds every `unread` the reads give: thread rows, channel and Direct counts, and Inbox's unread list. They stay booleans and counts of threads, and no read gains a reaction id. Muted, closed and non-member threads are left out, as for posts. Removing the reaction ends the mark.
2. The window is one pending item per author and post, and it is fixed. The 5 seconds start at the first reaction to that post by anyone but its author and do not restart. When they end, one item is sent if any of those reactions is still there. A reaction after the item is sent opens a new window. Reactions to two posts are two items. With one reactor the item reads `<Name> reacted <emoji> to your post <id>: <its first line>`; with several, `<Name> reacted <emoji> and <Name> reacted <emoji> <emoji> to your post <id>: <its first line>`, the reactors in the order they first reacted, each with its emojis in order, joined by ", " and a final " and ". The pending window is a row in `reaction_windows`, written with the reaction, so the CLI and the console, which write through their own stores, open it alike; D-448-1 allowed it to be held in memory and lost on a restart. `yardd` sends the items due every 2 seconds, so an item arrives 5 to 7 seconds after the first reaction. The item is a `report` from `yardd` to the author that replies to the post and is in no thread.
3. The owner's reaction does not make the owner a member. It does not join the reply line, the thread does not count toward bold or unread, and nothing later wakes the owner because of it. The chip still shows the owner among the reactors.
4. One emoji is the string `+1`, or exactly one extended grapheme cluster of at most 32 bytes whose first scalar is U+00A9 or above and is not alphanumeric. Skin tones, ZWJ sequences and flags pass. `ab`, `:+1:`, `é`, a CJK character, two emoji, and a keycap that starts with an ASCII digit are refused. The CLI and both console writes refuse with the words `a reaction is one emoji, or +1`: `yard react` exits non-zero and the console write returns 400.
5. An item is sent only when the post's author is a configured role. The owner as author gets only the unread mark. `yardd`, a lane, and any name that is not a configured role get nothing: the reaction is stored and drawn. A role that wrote in the thread is a member, so it gets its item.

### What it replaces

Amendment 10's "A done entry is dimmed and reads 'Done' beside the name", its "Done" row's places and foot line, and "Opening a done thread"'s header. The ticket 38 criteria on the dimmed entry and the Done controls. Amendment 5's entry "cut at 600 bytes with 'Show more'", "the marks of up to three roles that replied, latest first" from 900px, and "One entry per open thread". The headline-first drawing of a role's post in "A thread" (Amendment 2) and Amendment 15's "in any open thread". The muted sort and "Muted" heading of Amendment 4. The "all threads" link, "Needs you first" and "Yours, nothing needed" of the three-column layout. Amendment 16's Between roles as a place in the page, and ticket 52's criteria for drawing it (the read and its paging stay for the CLI). Amendment 16's rejection of a swipe on a post for Reply. and "any other channel lists the owner's threads only". Every rule that sets a stream apart from a piece of work: a channel with a keeper keeps only what the table gives. Amendment 17's "Where the owner starts". Amendment 20's hover bar. Amendment 13's `quota_warn_pct` setting and its sentence in System. contracts.md's `milestone` field and `yard ticket milestone`, which become `goal` and `yard ticket goal`. `works.kind`, its `design` value included. Amendment 10's swipe left to Done and right to mute. Home from 900px.

Rejected: keeping Done as an owner button that files threads away. Needs you already clears itself when nothing is owed, so a Done button mostly repeats it, and it carries the forum's filing habit into a chat. Rejected: removing done entirely. Roles would have no signal that a conversation is finished, and every card from `yardd` would stay open in every list. Rejected: a channel listing only the owner's threads. Following a piece of work then means two places, and Between roles fills with every channel's role threads. Rejected: keeping streams as a second kind of channel. The owner cannot tell them apart on screen, and what made them different, a keeper and one thread per key, works as options. Rejected: an entry led by the thread's title. Titles written by roles run to several lines and repeat the first post, so each entry said the same thing twice. Rejected: yard's notices as threads, in General, in a #yard channel or in their work's channel. Of 920 such threads, 8 were ever answered, so they were a work queue drawn as chat. Rejected: the ticket's facts in a right rail. The ticket opens in a pane often 520 to 700 px wide, where a rail squeezes the log. Rejected: railway words for states and actions (a ticket as a car, parked as on a siding, System as the signal box). Each needs translating, for the owner and for anyone after. Rejected: grouping on Tickets, by state or by workstream. A list by number is the familiar scan, and a label or goal is a filter. Rejected: a Home page at Mac width. The left column is always in view and holds what a home page would, and a home page costs a press each time the app opens. Rejected: reactions that only the owner's wake. A role's text wakes another role, and a reaction is the same act made smaller. Rejected: a fixed set of reactions that act and others that only show: every emoji would need a meaning the owner has to remember. Rejected: 👍 for agreement. It reads as "go ahead", which is a different thing to say. Rejected: a link in Share. It opens only for the owner.

### Tickets

### 63. Slack style in the page

Depends on tickets 31, 38 and 52.

Done when:
- [ ] A channel and a role's page draw one entry per thread in started order with day lines, open at the newest, and load 30 older entries on scrolling up (tests of each with 45 threads).
- [ ] An entry's root is drawn as Markdown and cut at three lines from 560px and two below, with no "Show more" (tests with a list, code and bold).
- [ ] A done entry is drawn as an open one, with no dimming and no "Done"; a muted entry stays in started order with its glyph (test over a channel holding open, done and muted threads).
- [ ] Every box starts empty with the empty text its place gives (tests in a channel, General, a role's page, a thread, a done thread and from home).
- [ ] No "All threads", "Yours, nothing needed", "Muted" heading, "Archive" or "archived" is left in the page, and no store word from the right column of "Words on the page" is shown where its page word applies (test over the page's text, one case per row).
- [ ] From 900px there is no home page: the page opens to the last place, General on the first run, and `#home` goes there (tests).
- [ ] A yardd notice about a ticket opens no topic; it is a line in `GET /api/tickets/{id}`'s activity; a role's unpark, settle or park move without a reason is refused with the given text, and the reason is `ruling` on the event and on its activity line (store and CLI tests). A migration closes the existing notice threads no role or owner replied in (test).
- [ ] The ticket page has the order above, draws no empty section, and folds routine steps (page test).
- [ ] The page draws no Between roles and `between=roles` is unchanged for the CLI; a channel's read lists every thread in it, the owner a member or not, and only the owner's threads make it bold or count (store tests).
- [ ] `works.kind` is gone; `yard work open --keeper` makes a channel with a keeper and keyed threads, existing streams migrate to it with their keeper and their keyed threads (each thread's key unchanged), and no "stream" is left in the page or the CLI's help (tests).

### 64. Reactions in the store and the CLI

Done when:
- [ ] The `reactions` table; `yard react` and `--remove`, and the two console writes, store and remove reactions with the rules of "What is stored"; a non-member is refused (tests).
- [ ] Thread reads and entries carry `reactions` (tests).
- [ ] The author gets one inbox item 5 seconds after a reaction, which wakes it; a reaction removed in time sends none; several in the window send one; a reaction to one's own post sends none (tests with a fake clock).
- [ ] A reaction to the owner's post marks the thread unread and sends no notification (test).
- [ ] Role briefs carry the reaction line (test over the brief template).

### 65. A post's actions in the page

Depends on tickets 57 and 64.

Done when:
- [ ] From 900px the hover bar holds +1, 👍, 👀, Add reaction, Reply in thread, Forward and ⋮, with names and tooltips; ⋮ and a right click open Quote, Reply, Copy text, Copy link and Share… (rendered tests).
- [ ] Reaction chips draw under posts and entries, toggle the owner's reaction and name the reactors on hover (tests).
- [ ] Reply in thread on an entry opens the thread with its box in focus (test).
- [ ] Share… calls `navigator.share` with the quote and attribution and no link, and copies it where there is none (tests of both).
- [ ] Forward opens the picker, and choosing a place opens a new thread there with the quote and the line linking the original in its box (test).
- [ ] At 390px a long press shows the reaction row above the menu, a swipe right on a post or entry replies, and rows have no swipe (tests).
- [ ] Mark done is the last item of ⋯ and a done thread's ⋯ holds Reopen; the box of a done thread reads "Reply (reopens the thread)" (tests).

### 66. Roles close the threads they finish

Done when:
- [ ] A member role may close a thread the owner started once it owes nothing, no question to the owner is open and its piece of work, if any, is merged or closed; otherwise it is refused with the reason (store tests of each case).
- [ ] The close writes the event "<Role name> marked this thread done" (test).
- [ ] Role briefs say where a role's thread goes: the thread it is in; else the channel whose subject fits; else a new channel with `yard work open`, not General (test over the brief template).

### 67. What a ticket carries, in the store

Done when:
- [ ] Tickets carry `goal` (one or none) and `labels` (free text, any number); `milestone` becomes `goal` in a migration, and `yard ticket new` and `edit` take `--goal` and `--label` (repeatable), with `--milestone` refused naming `--goal`; `yard ticket goal <ticket> <name>` or `--clear` replaces `yard ticket milestone` (store and CLI tests).
- [ ] The migration turns a title's series word ("Console 62:") into an `area:<word>` label, lowercased, and leaves the title as it is; a title with no series word gains no label (test over fixture titles).
- [ ] The migration creates one goal per existing milestone, ranked in the order the milestones were first used (test with three milestones used out of name order).
- [ ] `works.kind = design` goes, with its rows migrated to plain channels (test).
- [ ] `yard goal rank <name> <n>` sets a goal's rank, a new goal ranks last, and the dispatcher orders work by goal rank (no goal last), then by priority within a goal; no code reads a label (tests of the order, and a grep test that no dispatcher path names `labels`).
- [ ] `GET /api/tickets` and `GET /api/tickets/{id}` give `goal` and `labels`, and the ticket read gives `threads[]` for every thread with a post naming the ticket; contracts.md names the fields and replaces `milestone` (tests).

### 68. The Tickets place, and the ticket page's facts line

Depends on tickets 63 and 67.

Done when:
- [ ] Tickets lists every ticket, open and done, newest first by number; the sort menu offers oldest, recently updated and goal order (tests over a fixture of 200 tickets).
- [ ] A row is GitHub's two lines as "The Tickets place" gives, with what it is doing or waiting on at the right; a title wraps in full and is never cut (rendered test with a 200-character title).
- [ ] The text filter, the Open, Running, Parked and Done tabs with counts, and the Labels, Goal, Kind, Repo and sort menus filter the list; the Labels menu shows open and done counts; nothing groups the list (tests).
- [ ] Pressing a row opens the ticket page in the right pane (test).
- [ ] The ticket page's facts line shows the goal with its flag mark and each label as a chip, with no caption; each opens Tickets filtered to it; each thread that mentions the ticket is a speech mark with its place and opens the thread; a fact with no value is left out (tests).
- [ ] Tickets, a ticket, System and Reports centre their content in a column of at most 1000px for a list and 720px for reading, with the title bar the pane's full width (rendered tests at 1440px and 1920px). `console/shots.sh` takes Tickets and a ticket at 1440px and 390px.

### 69. Fuel, in System

Done when:
- [ ] `yardd` records a reading per subscription from the quota source (models.md section 2) at most every 15 minutes in `quota_readings`, and keeps 30 days (store test with a fake clock).
- [ ] The burn rate and projection follow "The burn rate" exactly; with fewer than two readings the row has no rate and no tick and is not in the sentence (tests of each, a reset inside the window included).
- [ ] System draws one row per subscription as "Fuel, in System" gives; a row projected below empty is drawn in the warning colour with a mark and the words (rendered test).
- [ ] System's third sentence names the first subscription to run out before its reset, and `quota_warn_pct` and its sentence are gone from the config, the read and the page (tests).
- [ ] Nothing about fuel reaches Needs you (test).

### 70. Reports

Done when:
- [ ] `GET /api/reports?range=week|30d|90d` gives `{range, days: [{day, merged, filed, parks: {<cause>: n}, spend_usd}], lead_time: {median_hours, p90_hours}, findings: {<cause>: n}, jobs_without_cost}`, days in the owner's time zone; contracts.md lists the read (store tests over a fixture week).
- [ ] The page draws up to four sentences, the three charts with a legend for two or more series, a total on each bar and a hover with the day's numbers, and the findings line (rendered tests).
- [ ] Spend is in dollars only; no quota figure appears on Reports (test over the page's text).

## Amendment 2026-12-09 (23): Inbox, cards on the Mac, and the Tickets, ticket, Reports and System pages

Amendment 22 was written from one mock at Mac width. Mocks of every screen it named, at Mac and phone widths, were then reviewed one screen at a time, and the review changed parts of Amendments 13, 21 and 22. Needs you showed what the owner owed and nothing of what was merely new. The phone's bar held System and Settings, which are opened rarely, and not search. The Tickets row put chips where they wrapped onto a line of their own. The ticket page, the first report and System each read as one flat screen of equal weight. Every rule below replaces a rule above where the two differ, at every width unless it names one.

### Inbox

| Item | Rule |
|---|---|
| One page | Inbox replaces Needs you, as a page and as a word, at every width. Its route is `#inbox`, and `#needs` opens it. Its head reads "Inbox" and "<n> need you, <m> unread" |
| Needs you | The first section, headed "Needs you": every thread the owner owes, by the rule that filled Needs you. An entry is drawn in full, with its place ("#console", "Surveyor") after the name, and stays until the owner no longer owes. With none it reads "Nothing waits on you." |
| Unread | The second section, headed "Unread": every other thread the owner is in that holds an unread post, the latest post first. An entry is its root cut at two lines, then one quiet line of the latest post, "<Name>: <its first line>". Opening the thread marks it read as now, and it leaves the section at the next read. With none it reads "All read." |
| Its count | The count beside Inbox, in the left column and in the phone's bar, is the Needs you section's alone. Unread threads make Inbox bold and add no number |
| A notice to the owner | Amendment 22's notice that "is in Needs you" is in Inbox's first section |
| The read | `GET /api/inbox` gives `{needs: [...], unread: [...]}`, each an entry as a channel's read gives, with `place` and, for unread, `last: {by, line}` |

### Where a title shows

An entry shows no title (Amendment 22). Neither does an Inbox entry, nor the thread's bar, which reads "Thread" and then the thread's place: "#<slug>" with no space, or the role's name. The title stays in search results, notifications and Forward's picker, and Rename stays in the thread's ⋯ menu because those three show it. This replaces the title in Amendment 19's bar and in Amendment 21's "A thread's top", and "the thread's bar" and "Needs you" in Amendment 22's "No title" row.

### An entry

| Item | Rule |
|---|---|
| Its length | The root is cut at eight lines, at every width, with "Show more" where it is cut and "Show less" at the foot once opened ("Opening and closing text that is cut short"). An entry that fits shows neither. An entry the owner owes in is never cut. This replaces Amendment 22's cut at three lines and two with no "Show more" |
| The reply line | The marks of the first three members in order of name, then "+<n>" for the rest; the reply count; "Last reply <time>"; and a dot when the thread holds an unread post, which has the accessible name "Unread". This replaces "every member's mark" in Amendments 21 and 22 |
| No markers | The page draws no line that describes its own working: nothing such as "Older threads load as you scroll up" or "<n> done tickets continue below" |
| A thread's members | The thread's bar shows up to three members' pictures, overlapped, and the member count |

### Marks keep their colours apart

A role picks its own picture and mark (Amendments 6 and 13). A mark that is derived takes, of the eight colours, the free one farthest in hue from the colours other roles already hold, the earliest in the set on a tie, with the roles taken in order of name. This replaces "the later name takes the next free one" in Amendment 13 for the colour; the glyph rule stands.

### One set of status marks

A status is drawn the same way wherever it appears: the health dot, System, a report, a machine's row.

| Status | Mark | Its word for yard | Its word for a judgement |
|---|---|---|---|
| Good | A disc holding a check | Running | On track |
| Watch | A triangle holding "!" | none: a watch is named by its own sentence | At risk |
| Bad | A disc holding "!" | Down | Off track |
| Paused | A grey disc holding two bars | Paused | none |
| Last known | A hollow grey ring holding a check | none: it marks a reading taken before `yardd` stopped answering | none |

One set of colour tokens serves all of them, in light and in dark, and each mark's inner sign has a contrast of at least 4.5:1 against its fill. A status is never colour alone: a dot with no room for a sign has its word beside it or as its accessible name. A ticket's state marks ("Tickets" below) are a separate set.

### The Mac's shell, from 900px

| Item | Rule |
|---|---|
| The left column | Sits flat on the window's base, with no card. In order: "Yard" and the health dot; a search capsule reading "Search" with "⌘K"; Inbox with its count; "Channels" and a row per channel; "Direct" and a row per role; "Yard" and its rows, Tickets with the open count drawn as plain quiet figures, System, Reports; and at the foot Amendment 13's gear |
| The health dot | Beside "Yard": good while yard runs, the paused mark while paused, bad while `yardd` is not answering. Paused and down also show the word. It opens System. The System row shows the same dot and word while yard is paused or down, and nothing while it runs |
| A new channel | "+" beside the "Channels" heading, named "New channel". From 900px it is drawn while the heading or a channel row is hovered or the button has focus, and it is always in the focus order. It opens a sheet for the name and the scope, which sends Amendment 2's `POST /api/works`. Direct has no "+" |
| A card | Each content pane is a card on the base: a hairline border, corners of 14px, and a header row 52px tall holding the pane's title at 17px, one quiet line after it, and its controls at the right. A line is drawn under the header only while the content is scrolled. From 900px nothing floats over content |
| Two cards | A channel beside its thread (Amendment 20, whose resizing stands), and Tickets beside one ticket. The second card is 560px wide at first and at least 460px |
| The thread card | Its header holds, on one line level with the channel's: "Thread" and the place, the members, ⋯, Expand and Close. Expand hides the channel's card and centres the thread at the channel's reading width; the button then reads "Collapse thread" and puts the channel back. Both have accessible names, and the state lasts until the thread is closed |
| Widths | A chat column and System are at most 860px wide, a report 760px, the Tickets list 1000px, and a ticket 680px with its rail beside it. This replaces the 1000px and 720px of ticket 68 |

A role's row under Direct follows Amendment 22's channel rule, so one rule covers every row in the column: its count is `direct[].needs_you`, and it is bold while `direct[].unread` is above zero (D-279-1). This replaces the count in Amendment 5's Roles row.

Rejected: rounded panels that float over the content at Mac width, as the phone's do. A window has room for a header row, and floating panels cover text the reader is scrolling to. Rejected: a card round the left column. It is the frame the cards sit in, and a second border beside the window's own adds a line with no meaning.

### The phone, under 900px

| Item | Rule |
|---|---|
| The bar | Home, Inbox with its count, Tickets and Search: what is used from every screen. Home carries the health dot while yard is paused or down. This replaces Amendment 21's Home, System, New thread and Settings, and its "Paused" label |
| A new thread | On home, a round 52px button, "+", named "New thread", floating above the bar at the right. In a channel and on a role's page the box starts one. No other screen offers it |
| Settings | A gear at the top right of home, named "Settings". This restores Amendment 13's place for it, which Amendment 21 had replaced |
| Home | "Yard", large, with the health dot and its word after it. No search row: search is in the bar. Once "Yard" has scrolled under the top, the Yard pill of Amendment 21 shows; its round search button goes. Then Channels, Direct, and a "Yard" list of Tickets with the open count, System with the dot and its word, and Reports |
| Home's channels | "+" beside the heading, always drawn, opens the new-channel sheet. Channels that need the owner or hold an unread post come first, then the rest by latest activity. Six are shown, then "More channels", which opens the rest and reads "Fewer channels" |
| A channel's top | Back, the pill and ⋯. Amendment 21's round search button goes |
| A thread's top | Back, "Thread" with its place, and ⋯ |
| Search | The field is a capsule, the shape of the other floating controls |

Rejected: System in the bar. It is opened when something is wrong, and the dot on home and on the bar says when that is. Rejected: New thread in the bar. Where a thread can be started, the box or the "+" is already on the screen.

### Tickets

Amendment 22's goal is what the page calls a milestone: "Milestone" joins "Words on the page" beside the store's `goal`.

| Item | Rule |
|---|---|
| A row | A state mark; the title on the first line, wrapping in full; and a quiet second line: `t-<n>`, its age, the pull request while it has one open, the milestone or "no milestone", then its chips. Chips sit on the second line after the facts and wrap with it, never on a line of their own. At the right, across both lines, what it is doing or waits on, as Amendment 22 gives; a park is drawn in the warning ink with its role, cause and age. This replaces Amendment 22's "A row" |
| Chips | "urgent" first, then labels, then "bug", each 18px tall |
| States | Ready: nothing holds it, drawn as a grey ring. Running: a ring with a centre dot. Parked: a filled disc in the warning colour. Blocked: a ring holding a bar, for a ticket that waits on another. Held: a dashed ring, for a hold with a date. Done: a disc holding a check. Each mark has its state as its accessible name |
| Above the list | The tabs Open, Running, Parked and Done with counts; the text filter; then the State, Labels, Milestone, Kind and Repo menus and the sort menu. The State menu lists "All states" and each state with its mark and count, so it is also the legend, and no other legend is drawn. A menu with a choice made shows the choice and an accent border |
| When narrow | By the card's own width: under 1080px the filter shortens; under 920px Labels, Milestone, Kind and Repo fold into one "Filters" menu; under 760px the tabs fold into one menu naming the current tab and the filter into a search button |
| Order | Newest first, as Amendment 22 gives, with its other orders in the sort menu. The menu also offers "By milestone", which replaces Amendment 22's "No grouping" row: the list is grouped under each milestone in goal order, then "No milestone". A group's header holds a chevron, the name, "<n> of <m> done" and a thin bar of that share, and folds; the first two open groups start open. Inside a group: parked, running, ready, blocked, held, then by priority, then by number |
| A press | From 900px, opens the ticket in a second card beside the list ("Two cards"), whose header holds `t-<n>`, "Open as a page", ⋯ and Close. Under 900px it opens the ticket's page |

Rejected: grouping by milestone as the standing view. It counts tickets and says nothing of what is working or failing, which is what a report is for.

### The ticket page

This replaces Amendment 22's "The ticket page" and its rejection of a rail, and Amendment 13's journey.

| Part | Rule |
|---|---|
| Two zones | Where the page's own width is 900px or more: a main column of at most 680px and beside it a rail 240px wide that stays in view while the main column scrolls. Narrower, as in the second card: one column, with the facts as a tinted panel between the head and the body, in two columns of label and value |
| The head | "← Tickets" on a page and nothing in the second card; the title; then the status block |
| The status block | The state's mark, one sentence of what the ticket is doing, and where it helps a quiet second line. Running: the step and host, then "Started <time>". Merged: "Merged <date> after <n> review rounds." Ready, blocked and held: what it waits on. Parked: the block is filled in the soft warning colour with a bar at its left; the sentence is "Parked for <role>: <cause>.", the second line gives the park's reason and since when, and Unpark and Answer are at the right. They are the page's only buttons; Move to a role is in ⋯ |
| The facts | In the rail, each a quiet label over its value, in this order: State, Milestone, PR, Review, Cost, Labels, Threads, Filed. Then links to Changes and the issue. A fact with no value is left out, and Cost with no recorded cost reads "<n> jobs, not recorded". This replaces the one line of facts with no captions |
| Sections | Problem as prose, then "Done when" and "Activity", then Decisions, Spend and Blocks when they hold something. Each section has a hairline above it and a heading with a quiet count: "<n> of <m>" for Done when, "<n> steps, <m> failures" for Activity |
| Done when | A box per line. A ticked box's accessible description, shown on hover and on focus, says who claimed it and which review confirmed it |
| Activity | Phases down one line, oldest first: Filed, then one per entry of a stage (Build, Review round 1, Fix, Review round 2, Merged). A phase's row holds its mark, its name, its outcome in a few words, its span of time and a chevron. A phase starts open when it is the current one or holds a failure, a finding, a park or a running step; the rest start folded. "Expand all" opens every phase |
| A step | Routine steps are quiet and indented under their phase. Four stand out in the text colour: a failure, with a link to its log; a park; a review finding, as a card holding its severity, its file, its text and how it was resolved; and a role's action, with the role's mark and its reason |
| The read | `GET /api/tickets/{id}` gains `phases[]`: `{name, state, from, to, outcome, steps: [...]}` with `state` one of `done`, `now`, `parked`, `merged`, each step an activity entry with `stands_out`; and `closed_at`, stored when the ticket closes. `journey[]` goes |

Rejected: one column at every width with the facts on one line. With eight facts the line wraps to three and reads as noise above the problem. Rejected: a rail in the narrow card. Under 900px it squeezes the text, which is why the facts become a panel there.

### Reports

| Item | Rule |
|---|---|
| The page | A list at the left and the open report beside it. The list has two groups: "Standing", one report per repo that names a report owner, and "Weekly", Amendment 22's report, named "The week", unchanged |
| Who writes a standing report | The role that owns the repo's health: `[repos."<owner>/<name>".report] owner = "<role>"` and `title = "<name on the page>"`, kept settings. Yard does not write it. A figure may come from `yard query`, and the judgement is the role's |
| Its form | A byline, "Written by <role>, <time>". A verdict: the status mark with "On track", "At risk" or "Off track", and one sentence. Optionally the path: the stages toward the goal, the current one marked. Then findings, then folded detail |
| A finding | One line that can be read without opening it: its status mark; the claim; at the right a figure, with a small line of its history when one is given; and under the claim "Doing: <what>", with the tickets linked, or "Nothing to change." Opened, it holds the reasoning in Markdown, ending with what would change the judgement, and its evidence |
| Folded detail | Named sections, each a row with its name and a one-line summary, that open to Markdown: tables of every number the findings rest on |
| An old report | A standing report written more than 24 hours ago carries the watch mark in the list and "written <n> days ago" in its byline |
| The write | `yard report write --repo <owner>/<name> --file <json> --from <role>`, from that repo's report owner or admin; anyone else is refused, "only <role> writes <title>'s report". The file is `{verdict: {state, line}, path: [{name, note, here}], findings: [{state, claim, doing, figure: {value, unit, series}, body}], detail: [{name, summary, body}]}` with `state` one of `good`, `watch`, `bad`; `path`, `figure` and `detail` are optional, and a file that breaks the shape is refused naming the field. Each write is kept in `reports` (`repo`, `by`, `at`, `body`), and the page shows the latest |
| The reads | `GET /api/reports/standing` gives `[{repo, title, by, at, state, line}]`, and with `?repo=` the latest report whole |
| Not here | What a report measures and when its owner writes it. Those are the owning role's, by its charter |

Rejected: a standing report generated by yard. Yard can count; it cannot say which count matters this week or what is being done about it. Rejected: one report for the whole factory. Each repo's health has a different owner and a different goal.

### System

This replaces Amendment 13's System table, except its "Trouble" and "Not here" rows, and the "A row", "The projection" and "The sentence" rows of Amendment 22's "Fuel, in System". Readings, the burn rate, "Too few readings" and "Needs you: nothing" stand. Every line of the page starts at one left edge.

| Part | Rule |
|---|---|
| The head | "System" and the state in one word. Its ⋯ menu holds "Pause Yard…", with the sheet Pause has today |
| The status sentence | One sentence led by its status mark. Running with no trouble: "Yard is running." With trouble: "Yard is running, with <n> things to watch", and with one, a colon and that one's sentence. Paused: "Yard is paused: <who> paused it <why>. Nothing new starts; running jobs finish.", with Resume beside it |
| The vitals | One line under it, each a status mark and a few words: how long `yardd` has been up; main, "main green" or "main red in <repo>"; the backup's age, watch past 24 hours and bad past 36 or failed; "<n> machines connected", or "<k> of <n> machines connected" as bad; and, only when there is one, "<role> silent <time>" as watch. An item and its mark never part at a wrap |
| A silent role | A role is silent while a post it owes on has waited longer than `[console] silent_minutes` (an operating setting, 10 to 1440, default 120). The time shown is the oldest such post's age |
| The facts line | Quiet: "<version>, deployed <time>, <size>": the version, when it was deployed, and the database's size. No doc records who deploys `yardd`, so it names no one (D-489-1) |
| Needs attention | A card of rows, worst first: each trouble (Amendment 13), each subscription that runs out before its reset, and each host whose lanes are all taken while tickets wait. A row holds its mark, what is wrong, and one line of what is being done or what it holds up, and opens its ticket, thread or section. With none: "Nothing needs attention." Nothing here reaches Inbox |
| Machines | A table, one row per host: Machine, Lanes, Builds, Jobs, Disk, Memory, Worker. Lanes, Builds and Jobs are a dot per slot, filled when in use and a ring when free, with no figures; the cell's accessible name and tooltip give them, "<u> of <c> lanes in use, <n> tickets waiting". Filled dots are the good colour, full or not. They turn the watch colour only while tickets wait for that resource, with "+<n> waiting" after them. Disk and Memory are a status mark and "<n> GB free": bad past the host's floor (`hosts[].past`), watch within twice it. Worker is the worker's version and thread count, and when `hosts[].worker_token` is not null (identities.md, ticket 22) its line with the watch mark, or the bad mark once expired |
| A machine not connected | Its row holds the bad mark, its name and "not connected since <time>" across its cells; the vitals count it; and Needs attention has a row for it saying what its lanes hold up |
| Work | A heading with "<n> running, <m> parked, <k> waiting" and a switch between the three lists, Running first. A row is one line: the ticket's id, its title, and for Running the step, the host and the time so far; for Parked the cause, the role and the park's age, newest first; for Waiting why it has not started. Waiting is every ready ticket that has no lane. A row opens the ticket |
| Fuel | A heading with "<k> of <n> run out before their reset". One row per subscription: its name; "<n>% left"; a runway; the outcome; and "resets <day>". Rows are ordered by what will be left at reset, least first |
| The runway | A bar from now to the reset. Where the quota lasts, it is filled to the end in the good colour and the outcome reads "lasts, <n>% to spare". Where it runs out, it is filled in the watch colour to that moment, hatched from there to the end, with the watch mark at the break, and the outcome reads "runs out <day and part of day>, <n> days early" in the watch ink. "now" and "reset" are written under the first row's bar only. The row's tooltip gives the burn rate. With too few readings the row has no runway and no outcome |
| `yardd` not answering | When a read fails, the page keeps its last read. The sentence is bad: "yardd is not answering since <time of the first failed read>. Nothing is running." The vitals become "Last known at <time>" and the last readings with the last-known mark, in the quiet colour, without the uptime or a silent role. Under them: "Start it on <host> with `<command>`. The <n> running jobs pick up where they left off.", the command from `[console] start_command` (a kept setting; with none the line names no command). Needs attention is not drawn. Machines, Work and Fuel keep their last values, dimmed, each summary ending "as of <time>" |
| The read | `GET /api/system` gains `up_since`, this run's `started_at`; `deployed: {at}`, the `started_at` of the earliest run with the running version, which `yardd_runs` (worker.md 6b) now records as `version` when a run starts; `db_bytes`; `silent: [{role, since}]`; `start_command`, null with none set; on each of `hosts[]`, `connected`, `since` (when it connected, or when it went away), `jobs` (its job slots), `jobs_busy`, `waiting: {lanes, builds, jobs}` (distinct tickets whose open `ticket_waits` row names the host with reason `lane_cap`, `build_slot` or `job_cap`; a row with no host counts on none) and `worker: {version, threads}` (for a host not connected, the last it sent, null if never); and on each of `waiting[]`, `why`: the ticket's open `ticket_waits` row, `{reason, host, cause, detail, since}`, which the page words from worker.md 6b's reasons, null before its first tick ("Not looked at yet"). `merged_today` and `quota_warn_pct` go (D-489-1) |

Rejected: a bar for every reading. Slots are counted things and read faster as dots, and a disk needs a number, not a shape. Rejected: the count beside the dots. The dots are the count. Rejected: marking a full set of lanes as a warning. Full lanes are what a busy yard looks like, and the warning is tickets waiting. Rejected: showing the last readings as current while `yardd` is down. A green "main green" beside "not answering" claims what the page cannot know.

### What it replaces

Needs you as a page and its word wherever the page shows it, the `#needs` route as a page of its own, and Amendment 21's Needs you row on home, which is the bar's Inbox. Amendment 21's bar, its "Home's top" search row and round search button, the search button in "A channel's top", and the title in "A thread's top". Amendment 22's entry cut at three and two lines; "every member's mark" in the reply line; "the thread's bar" and "Needs you" as places a title shows; its "A row", "No grouping" and "A press" rows of "The Tickets place"; its "The ticket page"; and the three rows of "Fuel, in System" named above. Amendment 13's System table but for "Trouble" and "Not here", its journey on the ticket screen and `journey[]`, and the next-free colour of a derived mark. The widths in ticket 68.

### Tickets

Tickets 46, 62, 63, 68, 69 and 70 are not built. Each is built to this amendment where it differs: 46 and 69 to "System"; 62 to "The phone, under 900px"; 63 to "Inbox", "Where a title shows" and "An entry", and without its ticket-page criterion, which is ticket 73's; 68 to "Tickets", without its facts-line criterion; 70 as the weekly report inside ticket 74's page.

### 71. Inbox

Depends on ticket 63.

Done when:
- [ ] `GET /api/inbox` gives `needs[]` and `unread[]` as above; a thread the owner owes is only in `needs`; a thread read leaves `unread` (store tests).
- [ ] The page draws the two sections with their headings and empty texts; a Needs you entry is in full with its place; an Unread entry is two lines and the latest post's line (rendered tests at 390px and 1280px).
- [ ] The count beside Inbox is the Needs you section's; unread threads make it bold and add no number (test).
- [ ] `#inbox` and `#needs` both open it, and "Needs you" is left only as the section's heading and an entry's tag (test over the page's text).

### 72. The Mac's cards, and one set of status marks

Depends on tickets 61 and 63.

Done when:
- [ ] From 900px the left column is flat with the rows in the order given, the search capsule, the health dot and the gear; each content pane is a card with the border, the corners and the header row, and the header's line shows only while its content is scrolled (rendered tests in light and dark).
- [ ] The health dot and the System row show running, paused and down as given, with the word for the last two (tests of each).
- [ ] "+" beside Channels shows on hover and focus from 900px and always under 900px, is in the focus order, and its sheet opens a channel through `POST /api/works`; Direct has none (tests).
- [ ] The thread card's header is one line with Expand and Close; Expand hides the channel and centres the thread, and "Collapse thread" restores it (test).
- [ ] An entry is cut at eight lines with "Show more" and "Show less", shows neither when it fits, and is never cut when the owner owes in it; the reply line shows three marks and "+<n>" (tests).
- [ ] One set of tokens colours every status mark; each mark's sign meets 4.5:1 on its fill in light and dark (a test over the tokens); the five marks render as the table gives (rendered test).
- [ ] A derived mark's colour is the free one farthest in hue from those held (test with three, six and nine roles).
- [ ] The page's text holds no line describing its own loading (test over the page's text).

### 73. The ticket page

Depends on tickets 67 and 72.

Done when:
- [ ] `GET /api/tickets/{id}` gives `phases[]` and `closed_at` as above and no `journey[]`; a stage entered twice is two phases; fixtures hold a merged ticket, a running one, a parked one, and a ready, a blocked and a held one (store tests).
- [ ] At a page width of 900px or more the page is the main column and the rail, and the rail stays in view on scroll; narrower it is one column with the facts panel (rendered tests at both, and in the second card).
- [ ] The status block is drawn for each fixture as given; a parked ticket's block is filled, holds Unpark and Answer, and no other button is on the page (rendered tests).
- [ ] The facts are in the order given with their labels, and one with no value is absent (test).
- [ ] A phase starts open only when current or holding a failure, a finding, a park or a running step; "Expand all" opens every phase; the four kinds of step stand out and the rest are quiet (tests).
- [ ] A ticked Done-when box says who claimed and which review confirmed it, on hover and on focus (test).

### 74. Standing reports

Depends on ticket 70.

Done when:
- [ ] `[repos."<owner>/<name>".report]` loads `owner` and `title`; a role that is not configured is refused at load (test).
- [ ] `yard report write` stores a report from the repo's report owner or admin, refuses anyone else with the given text, and refuses a file that breaks the shape naming the field (tests of each).
- [ ] `GET /api/reports/standing` lists the latest of each repo, and with `?repo=` gives it whole; contracts.md lists the command, the table and the reads (tests).
- [ ] Reports draws the list with its two groups and the open report beside it; a standing report draws the byline, the verdict, the path when given, findings that open, and folded detail (rendered tests with a report of each verdict).
- [ ] A report over 24 hours old carries the watch mark and its age (test with a fake clock).

### 75. System: the read

Depends on ticket 45.

Done when:
- [ ] `GET /api/system` gives the fields "The read" lists, and no `merged_today` or `quota_warn_pct`; fixtures hold a quiet state, a paused one, a host not connected, a host with tickets waiting for a lane, and a silent role (store tests).
- [ ] A role is silent by the rule above, with `silent_minutes` loading at its default and settable within its bound (tests with a fake clock).
- [ ] `[console] start_command` loads as a kept setting and is in the read (test).

Tickets 46 and 69 depend on it.

## Amendment 2026-12-09 (24): a Direct thread is the owner and one role

A Direct thread has two members, the owner and one role ("The place", Amendment 19). The box let the owner end that without meaning to: a tag or a copy of a second role in a Direct thread adds a member, so the thread stops being Direct and moves from the role's row to General. Two other shapes were mocked and turned down: a Direct thread that keeps a second role, and group rows under Direct. A talk with several roles is a thread in a channel.

| Item | Rule |
|---|---|
| The `@` panel in Direct | In the Direct composer and in the reply box of a Direct thread, the panel lists the thread's own role and no other. Under it is one line of text, not a control: "For another role, start a thread in a channel." Letters that match only another role show that line alone |
| Copy | The same: the panel's "Copy" control is on no other role's row, because no such row is drawn |
| A name typed or pasted | Plain text, as Amendment 17 has it. It tags nobody |
| A draft | A draft restored into a Direct box drops a pick of another role and keeps its text. The name stays as plain text |
| Bringing a role in | Forward (Amendment 22) on any post of the thread opens a new thread in a channel or with a role, quoting the post. It is the one route the page offers, and it is unchanged |
| "Direct" in the left column | No "+", on the Mac or the phone. "Channels" keeps its own |
| A role's own tag | Unchanged. A role that tags or copies another role into a Direct thread through `yard post` adds a member, and the thread shows in General from then (D-382-1) |
| The API | Unchanged. `POST /api/topics` and a reply take `tags` and `cc` as before; the page stops sending another role's name from a Direct box |

Rejected: a Direct thread that keeps a second role and stays in the first role's row. The thread is then found under one role and not the other. Rejected: group rows under Direct, made with a "+" and a sheet of roles. A group is a channel without a name, and a channel named for its subject says more. Rejected: refusing the tag in the store. A role pulling another role in is how work is handed on, and the thread's move to General already says what it became.

### 76. A Direct box tags one role

Depends on ticket 53.

Done when:
- [ ] In the Direct composer and a Direct thread's reply box, `@` lists the thread's role only, with the line of text under it; letters matching another role show the line alone (rendered tests, Mac and phone widths).
- [ ] No "Copy" control for another role is reachable there by pointer or by Tab (test).
- [ ] A draft holding a pick of another role, restored into a Direct box, sends no `tags` or `cc` for it and keeps its text (test).
- [ ] In a channel thread and in a new thread's box the panel lists every role, as before (test).
- [ ] "Direct" has no "+" at any width (rendered test).

## Amendment 2026-12-09 (25): the store keeps `milestone`, and its order is set by hand

Amendment 22 renamed a ticket's `milestone` to `goal` in the store, the CLI and the API, and Amendment 23 then had the page call it "Milestone". One word is enough, and it is the one already in use. This amendment takes the rename back and says how the order is changed.

| Item | Rule |
|---|---|
| The name | `milestone`, everywhere the code names it. Where Amendments 22 and 23 and tickets 67, 68 and 73 say `goal` as a field, a table, a flag, a command or a menu, read `milestone`: the ticket's `milestone`, the table `milestones` (`repo`, `name`, `rank`; D-451-1), `--milestone`, `yard ticket milestone`, the API's `milestone`, the "Milestone" menu and "By milestone" |
| No rename | No migration renames the column, and `--milestone` and `yard ticket milestone` stay as they are. The migration only creates `milestones` from the names in use, ranked in the order each was first used. That order is a starting point and nothing more. D-451-1: a repo's `[repos."<owner>/<name>"] milestones` list is read once, at the first start after the migration: its names rank first, in its order, then the other names by first use. After that only the table orders; the config still loads with the key, and `yard doctor` says it is no longer read |
| A new milestone | Created the first time a ticket names it, ranked last |
| Changing the order | `yard milestone rank <name> <n> --why <text>` moves the milestone to place `n`, counted from 1, and the ones between move by one place, so ranks stay 1 to the count with no gap and no tie. An `n` past the end is the end. Any role or admin; a lane is refused. D-451-1: ranks are per repo; `--repo <owner>/<name>` is needed only when more than one repo has a milestone of that name, and is refused without it |
| Reading the order | `yard milestone list` prints each milestone in order with its rank and its open and done ticket counts, grouped by repo; `--repo` lists one (D-451-1) |
| When it takes effect | At the dispatcher's next tick. A ticket already running is not stopped for one that now ranks ahead of it, as with priority (order.md section 3) |
| The record | `milestone.ranked` {`repo`, `name`, `from`, `to`, `by`, `why`} (D-451-1 adds `repo`) |
| What the order does | D-451-1 (DECISION-C77-2), replacing Amendment 22's goal rank: urgent tickets first, by the time `urgent` was set, with a red main's marked fix ahead of them (order.md section 3); then milestone rank, no milestone last; then normal before low; then id. A ticket's milestone is the earliest-ranked among its own and those of every open ticket it blocks. No code orders by a label |
| Area labels | D-451-1: the migration gives a ticket whose title has a series word the label `area:<word>`, and leaves the title. The series word is the text before the title's first colon when its last token holds a digit: the words before that token, lowercased and joined by hyphens ("Console 62:" gives `area:console`, "Review rounds 3:" `area:review-rounds`), or, when the token is the only one, its letters ("RR11:" gives `area:rr`). "docs:" and "Host fails test:" give none |
| The page | Shows the order and does not change it. Changing it from the console would be one more signed write, for an act done a few times a year |

Replaced: in Amendment 22, "`milestone` becomes `goal` in a migration", "`--milestone` refused naming `--goal`", "`yard ticket goal`" and "`yard goal rank`", and the same lines of ticket 67. In Amendment 23, "beside the store's `goal`".

Rejected: `goal` in the store and "Milestone" on the page. Two words for one thing, and a migration to get there. Rejected: order fixed at creation. The first milestone made is rarely the first that matters. Rejected: a free rank number per milestone, as Amendment 22 had it. Two milestones can then share a rank, and moving one ahead of another means renumbering by hand.

### 77. Milestones keep their name and take an order

Changes ticket 67; build it with ticket 67 or after it.

Done when:
- [ ] The store, the CLI and the API name the field `milestone`; no `goal` column, flag, command or API field exists (a grep test over `src/` and `console/`).
- [ ] The migration creates `milestones` from the names tickets hold, ranked in the order each was first used; a milestone first named later ranks last (tests).
- [ ] `yard milestone rank` moves a milestone to its place and shifts those between, leaving ranks 1 to the count; an `n` past the end is the end; a lane, an unknown name and a missing `--why` are each refused (tests, one moving up and one moving down).
- [ ] `yard milestone list` prints the order with open and done counts (test).
- [ ] The dispatcher's order follows a new rank at its next tick, and a running ticket is not stopped (test).
- [ ] `milestone.ranked` is appended with its fields, and contracts.md names the table, the two commands and the event.

## Amendment 2026-12-10 (26): sessions

The session log (harness.md, section 3) keeps what each run of a session was told, what it wrote and the commands it ran. The owner read it by command only. This amendment puts it on the console: a ticket's runs on its page, one run on a page of its own, and a search over every run, as Amendment (11) said session logs would be added, as a kind. D-225-1 settled the three choices below.

| Decision | Chosen | Rejected |
|---|---|---|
| Search | Sessions is a third kind in the search panel of Amendment (11). The kind chip gains "Sessions". The place and sender chips do not apply to a session hit: with Sessions the only kind chosen they are not drawn, and with all kinds they narrow threads and tickets only. So `GET /api/sessions/search` keeps `q` and `limit` and takes no other parameter | A search of its own with chips for a ticket, a role and a time. It is a second search box for the owner to learn, and the three chips are already the command's flags |
| Where a run is reached | From its ticket's page, and any run through search; a run found by search opens the same run page | A list of runs on a role's page. A role's activations are already listed there, and search finds a role's run by its words |
| A run that has not ended | The page reads the events after the last it holds on each refresh, as the ticket page reads its current stage, and appends them. A reader at the end stays at the end; a reader scrolled up is not moved | A Refresh control: one more thing to press, for a page the poll already keeps current |

These three reads want a reader, unlike the console's others: the owner's console session, or a job's bearer token, which the readers of harness.md section 3 then apply. Without one the answer is 401 `sign_in`, and the page offers Sign in in that place, never "Could not reach yardd". On a run page already drawn, a read that fails later (the session ended while the run was open) puts that notice above the events, which stay, and a good read clears it.

### GET /api/tickets/{id}/sessions

A ticket's runs, newest first. Fixture: `fixtures/tickets/*/sessions.json`. 401 with no reader; 403 for a reader the store refuses, such as a job of another ticket.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `ticket` | string | `t-<n>` | |
| `runs[].id` | integer | The run's number; its page is `#<view>/s/<id>` | session_runs.id |
| `runs[].job` | string | The job's key | session_runs.job |
| `runs[].session_id` | string or null | The harness's session id | session_runs.session_id |
| `runs[].ticket` | string or null | `t-<n>` | session_runs.ticket |
| `runs[].role` | string or null | The role, for an activation | session_runs.role |
| `runs[].kind` | string | The job's kind: `build`, `fix`, `review`, `activation`, `helper` and the rest | session_runs.kind |
| `runs[].side` | string or null | `author` or `review`, for a ticket's job | session_runs.side |
| `runs[].outside` | bool | Whether the ticket holds outside text | session_runs.outside |
| `runs[].harness`, `runs[].model` | string or null | Which harness ran it, on which model | session_runs |
| `runs[].started_at` | ms | When its first event was written | session_runs.started_at |
| `runs[].ended_at` | ms or null | When its `end` event was written; `null` while it runs | session_runs.ended_at |
| `runs[].removed` | integer | Secrets removed from its events | session_runs.removed |
| `runs[].events` | integer | Events stored | session_runs.events |
| `runs[].pruned_at` | ms or null | When its events were deleted by age (`[session_log] keep_days`); the row stays | session_runs.pruned_at |

On the ticket page, a "Sessions" card under Decisions lists them, one row each: the kind, "review" for a review-side run, the model, when it started and "running" or when it ended, and the count of events. A row opens the run's page. With no run the card says "No sessions yet."

### GET /api/sessions/{run}/events

One run and its events, oldest first. Fixture: `fixtures/sessions/*/events.json`. `after=<n>` gives the events numbered above `n` only; the run is always given whole. 404 for no such run; 403 for a run the reader may not read.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `run` | object | The run, with the fields of `runs[]` above | session_runs |
| `run.id`, `run.kind`, `run.started_at`, `run.events` | integer, string, ms, integer | As above | session_runs |
| `run.ended_at` | ms or null | `null` while it runs: the page reads again with `after` on each refresh | session_runs.ended_at |
| `events[].run` | integer | The run's number | session_events.run |
| `events[].n` | integer | Its number in the run, from 0 | session_events.n |
| `events[].at` | ms | When it was written | session_events.at |
| `events[].kind` | `told`, `said`, `tool`, `compacted`, `usage`, `end` | harness.md section 3 | session_events.kind |
| `events[].text` | string | What the session was told, what it said, a tool's input, or the harness's own error or limit message at the end | session_events.text |
| `events[].meta` | object | The rest of the event: for a tool its `name`, `result` (its first lines), `failed` and `left_out` (bytes cut); for `compacted`, `before` and `after`; for `usage`, the four token counts; for `end`, `status`, `ended`, `limit` and `retries`; and `removed`, the secrets removed from it, when any were. A job reading its own ticket's run gets a tool's `name` alone | session_events.meta |

The run's page has a header "Session <id>", then one line: its ticket's id as a link to the ticket, or the role's name; its kind; its model and harness; when it started; "running" or when it ended; and the count of secrets removed, when any were. Then its events in order, each with its time:

- Told: "Told", and the text whole, as plain text.
- Said: "Said", and the text whole, as plain text.
- Tool: the tool's name, "failed" when it failed, its input in the fixed-width face, its result's first lines under it, and "<n> bytes left out" when the cut left any.
- Compacted: "Context compacted", with the sizes before and after when the harness gave them.
- Usage: one quiet line of the four token counts.
- End: "Ended", the status, the limit when one stopped it, the retries when there were any, and the harness's message.

Nothing in an event is drawn as Markdown or as a link: its text is what a session was given or wrote, and can be outside text. A run whose events were deleted by age says so in place of its events.

While `ended_at` is `null` the page asks `after=<the last n it holds>` on each refresh and appends what comes. When the end of the events was in view before the append it is in view after it; otherwise the reader's place does not move. Once `ended_at` is set the page stops asking.

### GET /api/sessions/search

Events whose text holds every word, newest first, in the runs the reader may read. Fixture: `fixtures/sessions/search.json`. `q`, the words, is required: 400 without it. `limit` caps the hits, 50 by default. No other parameter: the place and sender chips do not narrow session hits.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `hits[].run` | integer | The run; the hit opens its page | session_events.run |
| `hits[].n` | integer | The event's number; the page opens at it | session_events.n |
| `hits[].kind` | string | The event's kind | session_events.kind |
| `hits[].ticket` | string or null | The run's ticket | session_runs.ticket |
| `hits[].title` | string or null | That ticket's title; `null` for a run with no ticket | tickets.title |
| `hits[].role` | string or null | The run's role, for an activation | session_runs.role |
| `hits[].at` | ms | When the event was written | session_events.at |
| `hits[].snippet` | string | The matching text, each word found between `[` and `]` | session_events_fts |

A session hit's row in the search panel: the ticket's id and title, or the role's name for a run with no ticket; the event's kind; when; and the snippet, with the found words bold. It opens the run's page at event `n`, scrolled to it and marked. The keys of Amendment (11) work on these rows as on the others: Down from the box to the rows, Up and Down through them, Return opens, Escape closes. The query rules of Amendment (11) hold: asked 200 ms after the last key, under 2 bytes asks nothing, and an answer to an older query is dropped.

Until ticket 42 builds the panel's other kinds, the panel holds Sessions alone: "Search" in the left column, or Command-K (Control-K off the Mac), opens it in the list column, with the kind chip reading Sessions and no place or sender chip. Ticket 42 adds Conversations and Tickets beside it.

### 78. Sessions on the console

Harness H11; after H8.

Done when:
- [ ] This section, and the fixtures for its three reads.
- [ ] The ticket page lists its runs; a row opens the run's page (tests).
- [ ] The run's page draws each kind of event as ruled; a run that has not ended reads `after` the last event it holds and appends, keeping a reader at the end at the end and leaving one scrolled up in place (tests).
- [ ] Search finds sessions as a kind; a hit opens the run at its event; an answer to an older query is dropped (tests).
- [ ] A 401 on any of the three offers Sign in, and is not "Could not reach yardd" (test).

## Amendment 2026-12-13 (27): a stop's post leads with what happened

A park post read, to the coordinator it was sent to:

```
wait_ci parks ci_missing on a conflicting PR instead of repairing the co… (t-596) is stopped: The machine or a tool failed, not the change

It waits on coordinator.

Nothing is needed from you: coordinator has it.
```

Four faults, all in the template. The ticket's title leads, cut mid-word, ahead of the news. The cause is the reason's fixed headline, while the fact the reader needed (the box was at load average above 100 and the test never started) sat in the detail. It told the coordinator that the coordinator has it and that nothing is needed from the coordinator. And it gave no next step.

### The park post

| Part | Rule |
|---|---|
| Headline | `<id> stopped in <step>: <cause>`, such as `t-596 stopped in diagnose: the box was overloaded`. `<step>` is the park's step as recorded; a park at merge reads `stopped before merge`, one with no step `stopped`. Cut to 140 bytes in the cause only, at a character boundary with "…" |
| Cause | The `summary` of the job's form when the job that stopped wrote one; otherwise the per-reason cause below, which names the thing yard holds; otherwise the reason's headline in the table above |
| Body, first paragraph | What happened, in at most three sentences: the job's `details` (or `question`, cut to 400 bytes at a sentence end), or for a park no job wrote, the facts the per-reason cause is built from |
| Body, next step | One line starting `Next:` with what ends the stop for this reason and the command, such as `Next: unpark when the box is quieter (yard unpark t-596).` Fixed per reason, in the per-reason table |
| Body, whom it waits on | Only when the reader is not the taker: `It waits on <taker>.` To the taker it says nothing of this: the post is addressed to it |
| Body, last line | `Ticket: <full title>`, never cut |
| To the owner | The same headline and body, and when the owner is the taker, the two controls of Amendment (14) after the next step; "Nothing is needed from you" is said only to a reader who is not the taker |
| Detail | Unchanged |

This replaces the park rows' rule "<Title> (<id>) is stopped: <the reason's headline>" and the park topic's part of D-116-1's "a ticket by its title with its id after". A stop's post names the id in the headline in every thread, the owner's included: it is the one handle a reader types into a command, and the title follows in the body.

### The job writes the cause

The form of `yard job end` (pipeline.md, section 2) gains `summary` on the `blocked` and `question` outcomes: one line of at most 80 bytes saying what stopped the job, in words a reader with no context follows, such as "the box was overloaded", "the test needs a GitHub state the fake can't give", "two findings still open in drive.rs". Required on both. A form whose `summary` is blank, over 80 bytes or holds a newline is refused with the rule, and the job corrects it in the same session, as with any refused form.

Each brief that lists the `blocked` and `question` outcomes (`build.md`, `fix.md`, `merge.md`, `diagnose.md`, `questions.md`, `questions-task.md`) gains, word for word:

> Add `summary`: one line of at most 80 bytes saying what stopped you, for a reader who has not seen the ticket. Say the thing, not the category: "the box was overloaded", not "an environment problem".

### Parks no job wrote

| Reason | Cause | Next |
|---|---|---|
| `merge_conflict` | `conflicts with main in <first file> and <n> more files` | `Next: repair the conflict, or unpark to let a fix job try (yard unpark <id>).` |
| `ci_failed` | `<check name> failed after a fix` | `Next: read the failing check, then unpark with a ruling (yard unpark <id> --ruling).` |
| `ci_missing` | `no check started on <short sha>`, with `: the PR conflicts with main` when GitHub reports it | `Next: unpark once checks can run (yard unpark <id>).` |
| `merge_refused` | `GitHub refused the merge: <GitHub's message, first line>` | `Next: fix what GitHub names, then unpark (yard unpark <id>).` |
| `head_moved` | `someone else pushed to <branch>` | `Next: decide whose commits stay, then unpark (yard unpark <id>).` |
| `finding_stuck` | `still open after two fixes: <the finding's first line>` | `Next: settle the finding (yard settle <id>) or unpark with a ruling.` |
| `round_limit`, `no_progress` | `<n> rounds without progress` | `Next: rule on what is left, then unpark (yard unpark <id> --ruling).` |
| `spend.stopped` | `reached its spending limit of <limit>` | `Next: unpark if the rest is worth it (yard unpark <id>).` |
| `workflow_edit` | `it edits <workflow path>` | `Next: the owner approves the workflow change.` |
| `pr_closed` | `its pull request was closed without merging` | `Next: reopen it and unpark, or close the ticket.` |
| `nothing_built` | `the builder made no change` | `Next: rule on what to build, then unpark (yard unpark <id> --ruling).` |
| `stopped` | `stopped by <actor>: <first line of --why>` | `Next: unpark when it should run again (yard unpark <id>).` |
| `pass_failed` | `yard failed three times on this: <last error, first line>` | `Next: fix yard, then unpark (yard unpark <id>).` |
| `host_lost` | `lost <host> at <clock time>: <the worker's last error or "no word from it">` | `Next: unpark once <host> reconnects, or it runs on another host when one fits (yard unpark <id>).` |
| `host_fit`, `ready_failed`, `imported`, any other | The reason's headline in the table above | `Next: read the detail, then unpark or close (yard unpark <id>).` |

A job-written park (`questions`, `question`, `spec_gap`, `environment`, `denied`, `main_red`, `job_failed`) uses the job's `summary` and the next steps: questions `Next: answer it (yard answer <id>).`; environment `Next: unpark when the host is fixed or quieter (yard unpark <id>).`; denied `Next: rule on the command (parks.md, denied).`; job_failed `Next: read the log, then unpark or close (yard unpark <id>).`

### The other posts `yardd` writes

The same rules hold for `yardd`'s `report`, `note` and `alert` posts to a role: the news first, with the ticket id where there is one; no line telling the addressee what it already is; a ticket's title, when given, on the body's last line in full and never cut in the headline. The `closed` and `event` rows are unchanged.

Rejected: rewriting the fixed per-reason headlines only. It costs no form field, but the headline would still say "the machine or a tool failed" when the news is "the box was overloaded", and the reader opens the detail for most stops. Rejected: a model writing each headline (the Headlines section's rejection holds).

### Tickets

### 79. A stop's post leads with what happened

- [ ] `yard job end` takes `summary` on `blocked` and `question`, required, at most 80 bytes, no newline; a bad one is refused with the rule (tests).
- [ ] The six briefs carry the `summary` paragraph word for word.
- [ ] A park post's headline is `<id> stopped in <step>: <cause>`, the cause from the job's `summary`, then the per-reason cause, then the reason's headline (tests: an environment park with a summary; a merge_conflict park; an unknown reason).
- [ ] The body: what happened, the `Next:` line by reason, `It waits on <taker>.` only to a reader who is not the taker, and `Ticket: <full title>` last (tests: to the taker, to another role, to the owner as taker with the two controls).
- [ ] `yardd`'s report, note and alert templates to a role put the news first and the title last, uncut (tests on t-232's conflict report and the main check alert).

## Amendment 2026-12-13 (28): the board is a chat between peers

The board's threads become a chat. Anyone posts in any thread, a subscriber gets every post, and threads never close. This replaces membership (Amendment 2 of 2026-12-03 and its later rules), owing, copies, mutes, `--quiet`, questions inside a thread, closing, and the park thread. Where an earlier amendment or contracts.md, Board, disagrees, this one holds.

| Part | Rule |
|---|---|
| A thread | A root post and every post that replies to it, as now. Threads never close: `yard close`, `closed` posts, `[console] idle_close_days` and every rule on who may close are removed. Lists sort by last post |
| Who may post | Any configured role and the owner may post in any thread. A lane never posts: its token is refused `post` (identities.md ticket 13), because its text can come from a repository. A lane asks through its job's `question` outcome, which parks the ticket with reason `questions` for its taker (parks.md section 2, the role that filed the ticket, else surveyor); the park's notice wakes that role, and `yard answer` sends the lane on. So a lane needs no tag and no thread, and cannot choose who it wakes |
| Subscriptions | Table `subscriptions` (`topic`, `name`, `since`). A name is subscribed when it starts the thread, is the root's addressee, posts in it, or is tagged in it. `yard topic subscribe <id>` and `yard topic unsubscribe <id>` change it, and the console shows the thread's subscribers and an Unsubscribe control in place of Mute. A root addressed to `all` subscribes only its writer |
| Who gets a post | Every subscriber but its writer, the owner and roles alike. For a role that means it returns from `yard wait --for <role>` and starts an activation, under the existing bound: a role's post starts nothing for a role with no `max_tokens_per_day`, and nothing past the role's day's cap. A root addressed to `all` reaches every name once, as now |
| Tags | `--tag <name>` subscribes a configured role or `owner` who is not subscribed, so it gets this post and the rest. A tag is how to bring someone in, never needed to get an answer from a subscriber |
| Kinds | Three kinds keep their own meaning. A `question` to the owner, which an `answer` answers, because keep-list approvals and signed answers hang off it; it is a root, and it stays in Needs you until answered. A team `decision`, with its ratification. An `alert` from `yardd`, resolved when its cause ends, shown on the thread and not closing it. Every other post is a `post`: `note`, `reply`, `report` and `action` fold into it, and whether it starts a thread is already recorded by `reply_to` |
| The headline | A post's first line is its headline: at most 140 bytes, refused when longer. `--headline` and `posts.headline` are removed; `yardd`'s templates (Amendment 27 among them) write the headline as the first line |
| Needs you | Questions to the owner with no answer, parks the owner takes, and alerts to the owner whose cause is open. Every other post is unread in its thread, and the thread list marks it |
| Stops | A park opens no thread. It is an entry in the ticket page's Activity and a notice addressed to its taker in no thread, which wakes the taker as any post to it does; a park the owner takes is in Needs you. `yard unpark --why <text>` records why on the Activity entry; the hand push of a held workflow commit (identities.md section 5) records its sha there, in place of the post on the park. `yardd`'s other notices about one ticket (reports, conflict notes) go to its Activity, as "A ticket is a page" already says |
| What `yardd` posts | Only what someone must act on: a stop's notice to its taker, an alert, and a question to the owner. A notice that asks nothing of its reader (a report, a merge, a repair started, a pause) is an Activity entry or a line on System, never a post. Roles' posts are not limited this way: a role opens a thread about a ticket, or anything else, whenever it needs to talk |
| Kept | `--seen` and the stale check on every post into an existing thread, and an activation's check against what its session has read; each role's `max_tokens_per_day`; work streams; a role alert's escalation to the owner after `owner_after_minutes` |
| Removed | `topic_members`, `--cc`, mute, `<name> added by <by>` events, `--quiet`, the reply's derived addressee and `--to` on a reply, the two-member and more-than-two-member rules, `owes` and every read built on it (`--open-topics` becomes the name's subscribed threads with unread posts first), questions inside a thread, `yard read --open-questions` for anything but the owner's questions |

The activation preamble (roles.md section 3, "What an activation posts") gains, in place of its `--quiet` sentences: "Post only when you add something. Do not acknowledge, and do not restate agreement or which side you are on: a post that says only that you agree is not posted."

Why. In 3,387 posts to 2026-12-13, 151 replies went from one role to another, each waking the other through `yard wait`. Six were bare acknowledgements and the longest run of role posts with no owner post between was six, each a step of real work (a decision, three edits, a ratification). Roles did not loop. The cost was echo in threads of several roles: five roles agreeing in turn in one thread, and the owner's "You guys don't have to keep repeating which side you're taking in every post". That is a rule for the preamble, not for waking. Meanwhile the owner had to tag each role to get an answer, a tagged role that was not a member could not reply, and a role recording a hand push on a park the owner takes was refused. `yardd` opened 1,010 park threads for 336 tickets and closed 1,024 threads; the owner replied in none.

Rejected:
- Waking a role only for a post that tags it, so roles tag each other and only the owner's posts reach every subscriber. It guards against loops the data does not show, and leaves a role that forgets to tag unheard.
- A thread per ticket that `yardd` opens and fills. A ticket has no channel ("A ticket is a page"); its page is where its stops and activity are read. A role or the owner opens a thread about a ticket whenever there is something to discuss, with `--ticket`, and the page lists it, as now.
- Keeping close for threads. What it did is done by unread marks and unsubscribing, and by the stop, alert or question's own state.
- Membership with writing as a way in. It keeps the count rules that made a third poster change who owes.

### 80. Subscriptions replace membership; every post reaches every subscriber

- [ ] Migration creates `subscriptions` from `topic_members` (muted rows dropped) and drops `topic_members`; starting, being the root's addressee, posting and a tag subscribe; `yard topic subscribe` and `unsubscribe` (tests).
- [ ] Any configured role and the owner post in any thread; a lane token is refused `post` (tests).
- [ ] Every post reaches every subscriber but its writer through `yard wait` and starts an activation for each subscribed role, under `max_tokens_per_day`; an unsubscribed name gets nothing; a root to `all` reaches every name once (tests).
- [ ] `--cc`, mute, `--quiet`, `added by` events, a reply's derived addressee and `--to` on a reply are gone; `owes` and its reads are gone, `--open-topics` lists subscribed threads with unread first (tests).
- [ ] The activation preamble carries the "Post only when you add something" paragraph word for word.

### 81. Kinds, headlines and no close

- [ ] `note`, `reply`, `report` and `action` are stored as `post`, existing rows migrated; `question`, `answer`, `decision` and `alert` keep their kinds; a `question` is a root to the owner only (tests).
- [ ] The first line is the headline, at most 140 bytes; `--headline` and `posts.headline` are gone, and `yardd`'s templates write the headline as the first line (tests on Amendment 27's park notice).
- [ ] `yard close`, `closed` posts, `idle_close_days` and the close rules are gone; an alert shows resolved when its cause ends; old `closed` rows stay in history and are left out of reads (tests).

### 82. A stop opens no thread

- [ ] A park writes an Activity entry and a notice to its taker in no thread; the taker is woken by it; a park the owner takes is in Needs you (tests).
- [ ] `yard unpark --why <text>` records the text on the Activity entry; identities.md section 5's hand push records its sha there (tests, and identities.md says so).
- [ ] `yardd` posts only a stop's notice to its taker, an alert and a question to the owner; its reports and notes, about a ticket or not, go to Activity or System, never a post (tests on each template `yardd` posts today).

### 83. The console and contracts.md

- [ ] A thread shows its subscribers and Unsubscribe; no Close, no Mute; Needs you holds what Amendment 28 lists; unread threads are marked (page tests).
- [ ] contracts.md, Board, and roles.md section 3 say what Amendment 28 says; the rules it removes are gone from them.
- [ ] Every other document and brief that leans on a removed rule is brought to Amendment 28: roles.md (the commitment trigger `topic:<id>:closed` becomes `question:<id>:answered`, plus triggers on a park released and an alert resolved; the standing thread with the owner), parks.md and identities.md section 5 (the park thread and the post on it), console-cards.md, harness.md, pipeline.md, settings.md, spec.md, workos.md and app.md (owing, mute, close), and the briefs `activation.md`, `triage.md` (copies), `standup.md` (close) and `improve.md` (the `report` kind). Each change is one that removes or renames; one that would add a rule goes to design first.
- [ ] Amendment 27's park post is the park's notice to its taker: its `It waits on <taker>.` line is dropped, since only the taker gets it.
