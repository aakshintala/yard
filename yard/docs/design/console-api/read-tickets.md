### Model picks

The owner's model and effort preference for one owner thread (roles.md section 10, "Owner threads").
It chooses the model and effort of the thread's later runs, by the rules there under "The owner's pick".

- A model pick is `auto`, `haiku`, `sonnet` or `opus`; an effort pick is `auto`, `low`, `medium` or `high`.
  Both are `auto` until set, are kept per thread root, apart from each other, in `thread_picks`, and so survive a restart.
  In Direct the thread is the message's, so each message's pick is its own.
  A thread that continues another has its own pick, `auto` until set.
- `POST /api/topics` and `POST /api/topics/{id}/reply` take `model` and `effort`, both optional; one left out keeps what is stored.
  `POST /api/topics/{id}/model` changes them without a post and takes one or both; `{id}` is any post in the thread.
  Its auth is a reply's.
- 400, with nothing written, for an unknown value, for `/model` with neither field, and for a pick on a thread the owner did not start or on a standing topic itself.
- `posts[].model`, in the thread read, is `Haiku`, `Sonnet` or `Opus` for a Claude model of that name, from the model recorded for the activation that wrote it; other models, including Fiber models, are given by their id.
  Null when none is stored.
- `model_pick`, `effort_pick` and `model_now` are in the thread read and in Direct's `topics[]` rows.
  All three are null unless the thread is an owner thread of a role with `owner_threads`: the role the root is addressed to, else its first subscriber with the setting.
  `model_now` is shown as `posts[].model` is: what a next run that needs no more would take by the rules that start it (roles.md section 10, "Owner threads"): the model the owner picked, or `model` for a pick the role has no entry for; under `auto`, the role's `model` once the thread has moved, has run on it or when its session is from before the setting, else the entry its session took, else the entry `start` names.
- Nav's `direct[].models` is the role's `owner_threads` entries, plus `opus` when the role's own model is Claude Opus; it is empty when the setting is off.
  A stored `opus` pick without an entry still selects the role's own model, even when not offered.
  `direct[].efforts` is `low`, `medium`, `high`, and empty when the setting is off or none of its entries has an `effort`.
  These are independent of the current thread's picks.

### GET /api/tickets

Every open ticket, blocked and held ones included (D-713-1); closed tickets come only on request (t-1189, D-1189-1).
With no query the read gives every ticket whose state is not closed, `{"tickets": [...]}`; `?state=open` is the same.
The open list stays well under 100 KB where every ticket was over 700 KB.

`?state=closed` gives closed tickets, newest close first (the time of the last `after_merge.done` or `close.requested` by event sequence; ties newest id first, tickets without either event last by id), in a fixed page of 50 read from `closed_order`, so a page costs its 50 rows, not the closed tickets there are, as `{"tickets": [...], "next_before": "t-<n>" or null}`.
`next_before` is the page's last ticket while the page is full, else `null`; pass it as `?state=closed&before=t-<n>` for the next page.
There is no limit parameter.
`repo=<owner/name>` keeps the read to one repository's tickets (t-1706): it combines with `before`, a page is still 50 of that repository's tickets, `next_before` walks them all, and a repository with no closed ticket gives an empty page.
A `before` that names an open or unknown ticket answers 404; any other key, a repeated key, an unparsable id, an empty `repo`, or `before` or `repo` without `state=closed` answers 400.
The app's Done tab reads the first page when the owner opens it and the next as the list's end scrolls into view.

Why: the full list was 721 KB and up to 3.7 s, nearly all of it closed tickets whose history was read to draw them; the open list's cost grows with the open tickets only.
Fixture: `fixtures/tickets.json`, which holds done rows beside the open ones, as the open list and a closed page drawn together.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `tickets[].id` | string | `t-<n>` | tickets.id |
| `tickets[].repo` | string | Repo name | tickets.repo |
| `tickets[].repo_full` | string | The repository as `owner/name`, which the app filters, keeps its choice and asks closed pages by (t-1706) | tickets.repo |
| `tickets[].title` | string | Title | tickets.title |
| `tickets[].group` | `flight`, `parked`, `ready`, `done` or null | The frozen page's segment; `null` for an open ticket that is blocked or held and unclaimed, which no segment shows | `done`: tickets.state `closed`, whenever it closed. `parked`: live claim and last record `parked` or `spend.stopped`. `flight`: live claim otherwise. `ready`: `ready_list` |
| `tickets[].state` | `ready`, `running`, `parked`, `blocked`, `held`, `done` | The state "The Tickets place" draws and filters by | `done`: any closed ticket. `running`, `parked`, `ready`: as `group` `flight`, `parked`, `ready`. With no group: `blocked` while an open ticket blocks it, else `held` while a hold has not ended, else `ready` |
| `tickets[].milestone` | string or null | Its milestone | tickets.milestone |
| `tickets[].milestone_rank` | integer or null | The milestone's place in its repo's order, for the milestone sorts; `null` with no milestone | milestones.rank |
| `tickets[].kind` | `task`, `bug` | Its kind; a sweep reads `task` | tickets.kind |
| `tickets[].pr` | integer or null | The open pull request's number; `null` once closed or before one is opened | `open_pr.done`.pr |
| `tickets[].hold_until` | integer (ms) or null | When its date hold ends; `null` with none | holds.until |
| `tickets[].blocked_by` | string array | Its open blockers, `t-<n>`; `[]` with none | deps (`blocked_by`) |
| `tickets[].external` | object array | The other repos' issues and pull requests it is held on (move.md, section 3): `{url, name, state, checked_at}`, `name` as `<owner>/<repo>#<n>`, `state` one of `open`, `closed`, `merged` (a merged pull request), `checked_at` the time in ms of the last read that worked, an unchanged one included. None is ever `null`; a failed read changes neither `state` nor `checked_at`. `[]` with none, and for a closed ticket | external_holds |
| `tickets[].created_at` | integer (ms) | When it was filed, for a row's age | tickets.created_at |
| `tickets[].host` | string or null | The host of its newest run while `state` is `running`; `null` otherwise | runs.host |
| `tickets[].park` | object or null | While `state` is `parked`: `{taker, reason, cause, since}`, the role or owner that takes it, the reason in words, the park alert's Cause and when it parked; `null` otherwise or with no open park | parks |
| `tickets[].updated_at` | integer (ms) | The time of its latest event, for the "recently updated" sort; its filing time with none | events.at |
| `tickets[].position` | string | Where it is, in a few words; the running members while a group runs (Running members) | `position()` over events, plus the last event's payload; for `done`, `merge.done`.pr |
| `tickets[].tone` | `normal`, `warn`, `bad`, `good` | Colour of the position | `bad`: parked for a reason other than an edge wait; `warn`: parked on an edge (`questions`, `surveyor`); `good`: done |
| `tickets[].labels` | string array | The ticket's labels; `improve` marks one a self-improvement run filed (roles.md section 4) | tickets.labels |
| `tickets[].priority` | `urgent`, `normal`, `low` | The ticket's own level (order.md section 2) | tickets.priority |
| `tickets[].priority_effective` | `urgent`, `normal`, `low` | The level in effect: the highest of its own, its `fixes_main` mark's while its repo's main or release run is red, and that of every open ticket it blocks (order.md sections 3 and 4); its own for a closed ticket | `Store::effective_priorities` |
| `tickets[].priority_by` | string or null | Who set its own level; `null` for a level nobody set | tickets.priority_by |
| `tickets[].priority_why` | string or null | Why, in one line; `null` when none was given | tickets.priority_why |
| `tickets[].priority_from` | string or null | The ticket, `t-<n>`, whose level is in effect when it is neither the ticket's own nor its mark's; `null` otherwise | `Store::effective_priorities` |
| `tickets[].fixes_main` | boolean | Marked as the fix for its repo's red main (order.md section 4); the mark makes it urgent only while main or the release run is red | tickets.fixes_main_at not NULL |
| `tickets[].fixes_main_by` | string or null | Who marked it; `null` when unmarked | tickets.fixes_main_by |
| `tickets[].fixes_main_why` | string or null | Why, in one line; `null` when unmarked | tickets.fixes_main_why |
| `tickets[].summary` | string or null | One plain line, at most 140 bytes, on what the change does for the owner (descriptions.md section 2); `null` for a ticket filed with none: one filed before t-1180, imported, or filed by yard itself. A `null` draws no summary line, never the title again or a placeholder | tickets.summary |
| `tickets[].visible` | boolean | Whether the owner will notice the change; `false` when nobody said, and for every ticket with no summary | tickets.visible |

An open ticket that is blocked or held and unclaimed is in none of the groups: it is listed with `group` `null`.

For a fix in flight, the position says "fixing 1 review finding" or "fixing 2 review findings" when findings are open; otherwise it says "fixing failed CI" when a CI failure is recorded on the head, or "fixing" with neither.
It never reports zero findings.
The ticket page, system page and status note use the same words; the host is added as before, and past steps do not change.

The app's open count on the Tickets row is the tickets the open list gives, those with `group` `null` included.
The app keeps the last count while the read fails.

Priority is shown in two places, both only while `priority_effective` is `urgent`: the "urgent" chip on a Tickets row ("The Tickets place" under "Tickets") and the Priority row in the ticket page's Details ("The ticket page").
The chip's tooltip and accessible name say why, first that applies: the ticket's own `urgent`, "set by <by>: <why>"; its mark, "marked as the fix for main by <role>: <why>"; or the ticket in `priority_from`.
No "low" or "fixes main" chip is drawn.
The owner can set priority through the session write below (order.md, on priority).

### GET /api/tickets/{id}

One ticket.
Fixture: `fixtures/tickets/*.json`.
Unknown id: 404.
Every ticket the store has gets a detail, listed or not: one closed before today has `group` `done`, and an open ticket that is blocked and unclaimed has `group` `null` and `position` `blocked by t-<n>` (`held` for one only held).

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `repo`, `title`, `group`, `position`, `tone`, `labels`, `priority`, `priority_effective`, `priority_by`, `priority_why`, `priority_from`, `fixes_main`, `fixes_main_by`, `fixes_main_why`, `summary`, `visible` | | As in the list | As in the list |
| `host` | string or null | Host running it | runs.host of the newest run |
| `pr` | integer or null | PR number | `open_pr.done`.pr |
| `pr_url` | string or null | PR link | built from tickets.repo and `pr` |
| `issue` | integer or null | GitHub issue number | tickets.github_issue |
| `issue_url` | string or null | Issue link | built from tickets.repo and `issue` |
| `problem` | string or null | The text under the body's `## Problem` heading (descriptions.md); `null` when the heading is absent | tickets.body |
| `after` | string or null | The text under the body's `## After this` heading; `null` when the heading is absent | tickets.body |
| `intro` | string or null | The body's text before `## Done when` (all of it without that heading); `null` when blank. The page shows it only when `problem` and `after` are both `null` and `has_done_when` is false ("Overview" under "The ticket page") | tickets.body |
| `sections[]` | `{title, text}` | The body's other `## ` sections in its order: every one but Problem, After this and Done when. A line inside a code fence is text, never a heading; `[]` with none | tickets.body |
| `filed_by` | string or null | Who filed it: a role, the owner, a lane, or `yardd`; `null` when nobody was recorded (`unknown` in the store) | tickets.filed_by |
| `body` | string | The whole ticket text as stored | tickets.body |
| `hold` | object or null | The first active start hold, or null: `{kind: "date", until: <timestamp>}`, `{kind: "sighting"}` or `{kind: "issue", issue: <number>}` | holds |
| `holds[]` | object[] | All active start holds in date, sighting, then issue order; empty with none | holds |
| `repo_milestones`, `repo_labels` | string[] | The repo's milestone names in rank order and its labels in use in name order | milestones, tickets.labels |
| `revision` | integer | The ticket's revision: 1 when filed, raised by each text edit, which names it in `at` | tickets.revision |
| `review` | object or null | The review, once one is recorded; `null` before | see below |
| `review.tier` | `small`, `standard`, `deep` | The review's tier | tickets.tier, `tier.raised` |
| `review.tier_words` | string | The tier as the page shows it: `quick`, `standard`, `thorough` | fixed map |
| `review.reviewers` | string[] | Each review job's model, by the `display` of its own entry (models.md: the job's step, at the tier it ran under), else the model id; the family where no model is recorded | jobs.model, jobs.family, `[models]` |
| `review.round` | integer | The newest round: 1 for the first review, one more for each fix round | events |
| `review.findings_open` | integer | Findings still open, across rounds | findings |
| `review.findings_closed` | integer | Findings not open, across rounds | findings |
| `rounds` | integer | Fix rounds so far: one per `fix.done` (review-rounds.md, section 1e) | `position()`'s round count |
| `findings[].id` | integer | Finding id, oldest first | findings.id |
| `findings[].cause` | `implementation`, `regression`, `branch`, `spec_gap`, `test_gap`, `environment`, `older`, `disputed` | Current cause; `implementation` for a finding recorded before causes | findings.cause |
| `findings[].state` | `open`, `closed` | | findings.state |
| `findings[].text` | string | First line of the finding | findings.body |
| `findings[].raised` | integer | Round it was raised in: 0 for a finding of a review before any fix, `n` for one the verify of round `n` added | the first `review.done` or `verify.done` that names it |
| `findings[].closed` | integer or null | Round whose verify closed it (a verify is sent every finding open when it starts, so a retried verify can close one an earlier verify added), or the round in which a settle closed it; `null` while open | `verify.done`, `findings.settled` |
| `round_causes[].round` | integer | The fix round, from 1 | `fix.done`, in order |
| `round_causes[].causes[]` | `{cause, share}` | Each cause of the findings the round's fix was sent, with the fraction of the round it takes: 1/`n` per finding of `n`, by the cause the store holds now. The shares of a round sum to 1; a round sent no findings (a CI fix) has none | `fix.done`.findings, findings.cause |
| `note` | string or null | Why a ready ticket waits, such as a hold | not stored yet (a hold is a role's post today); `null` until it is |
| `done_when` | string[] | The ticket's done-when list | the `## Done when` list in tickets.body |
| `has_done_when` | boolean | Whether the body has a `## Done when` heading, with a list under it or not | tickets.body |
| `phases[].name` | string | `Filed`, then one per entry of a stage: `Build`, `Review round <n>`, `Fix`, `Merged`, or `Closed` for a close with no merge. A stage entered twice is two phases | events, in record order: `claim.done` enters Build, a code or behaviour `review.done` or a `verify.done` enters the round after the fixes so far, each `fix.done` a Fix, `merge.done` Merged; a ticket in flight enters the phase of the step it is at |
| `phases[].state` | `done`, `now`, `parked`, `merged` | `now` for an open ticket's last phase, `parked` for a parked one's | events and `position()` |
| `phases[].from`, `phases[].to` | ms; `to` ms or null | Its span: from its first step to the next phase's start, or to its last step; `to` is null while it is `now` or `parked` | events.at, tickets.created_at for Filed |
| `phases[].outcome` | string or null | In a few words: what it is doing or waits on while `now` ("Held until 2027-01-01", or "Held until 2026-12-25 4:00 pm PST" for a hold that does not end at midnight in the owner's time zone), the park while `parked`, "PR #<n>" for Merged, else its last step that stands out, or its last step | events, holds and `position()` |
| `phases[].steps[]` | activity entries | Each `{at, source, kind, text, post, stands_out, run, finding, reason}`, oldest first: `source` `yardd` or the role, `kind` the event's name, or `filed`, `finding`, or `running` for the step a ticket in flight is at. A review, behaviour, verify or second review job that ran on a family that wrote the change (`job.model_picked` `author_family`, models.md section 3) adds "on a family that wrote the change" to the `text` of the step where it ended; a plan verify on the planner's family adds "on a family that wrote the plan". With none, the line reads as before. `yard ticket show` prints one line per such job, naming the job and model, and its `--json` lists them as `author_family_jobs` | events.name and payload, written by yardd |
| `phases[].steps[].stands_out` | null, `failure`, `park`, `finding`, `action` | Null for a routine step. `failure`: a failed local check, command, CI run (`wait_ci.failed`), merge check or merge. `park`: a park or a spend-brake stop. `finding`: one per finding a review or verify raised. `action`: a role's act with a `by`, such as an unpark, a settle, a place, a stop or a close | events, findings |
| `phases[].steps[].run` | integer or null | Null but on a `failure`: the session run of the job that failed, whose log it links; null for a check job or CI | jobs.key, session_runs.job |
| `phases[].steps[].finding` | `{severity, file, text, resolution}` or null | Null but on a `finding`: `severity` `blocks` (every recorded finding blocks the merge), `file` the path its first line starts with or null, `text` its first line, `resolution` `Open`, `Closed` or `Deferred to t-<n>` | findings |
| `phases[].steps[].reason` | string or null | Null but on an `action`: the ruling, why, reason, decision, note or cause it gave | the event's payload |
| `closed_at` | ms or null | When it closed: its last `after_merge.done` or `close.requested`; null while open, and once a quiet close is reopened | events.at |
| `park` | object or null | The last park, while parked | the last `parked` event |
| `park.step` | string | Step it parked on | `parked`.step |
| `park.reason` | string | Why | `parked`.reason, in words |
| `park.seen` | string | What the conductor saw | `parked`.seen |
| `park.who` | string or null | Who has it: the park's taker, a role or the owner, by name. A moved park names the one it moved to; `null` when no park topic is open | the open `park` topic's addressee |
| `park.unparks` | string or null | `unparks when <trigger>`, on a park a `yard job stop --until` holds (parks.md section 2); `null` on any other | the stop's pending trigger |
| `park.sweep_wait` | `{since, at}` or null | Waiting for the taker's shared sweep: Unix ms when this wait began and its due boundary. A frozen part not yet launched keeps its boundary; an overdue boundary is not rolled forward. Null after launch, lift, close or two clean unhandled runs, for immediate stops, or with the shared sweep off | `stop_waits`, unlaunched `role_batch_members`, and the current stop |
| `blocked_by[]` | array | The tickets this one waits on, `{ticket, title, state}`: `state` is that ticket's `group` as `tickets[]` gives it (`null` for one that is itself blocked and unclaimed). Open ones first, then by id; `[]` with none | deps (`blocked_by`) |
| `blocks[]` | array | The tickets that wait on this one, in the same form and order | deps (`ticket_id`) |
| `question` | integer or null | The open question topic about this ticket, if any | posts (as in needs-you) |
| `decisions[].id` | string | `D-<n>-<k>` | decisions.ticket_id, decisions.n |
| `decisions[].text` | string | The decision in one sentence | decisions.text |
| `decisions[].kind` | `owner`, `team`, `role` | Kind | decisions.kind |
| `decisions[].decided_by` | string or null | Role that decided | decisions.decided_by; `null` for a decision recorded before the column |
| `decisions[].ratified_by` | string or null | Role that ratified | decisions.ratified_by |
| `decisions[].at` | ms | When it was recorded | decisions.at |
| `decisions[].replaced_by` | string or null | `D-<n>-<k>` of the decision that replaced it | not stored yet: always `null` |
| `decisions[].asked` | string or null | The question it answered, as asked: the words stored with an owner's answer, else, for an answer that released a `questions` or `question` park, that park's `seen`. `null` for any other decision, and the page then offers no question | decisions.asked, else the last `parked` before the decision |
| `spend` | object | What the ticket's jobs used: the sum of the values they recorded | jobs of the ticket's runs, every one but a check, ended or running; a running job has given nothing yet |
| `spend.jobs` | integer | How many jobs the sums are over | as above |
| `spend.cost_usd` | number | Cost in USD, estimated or not | jobs.cost_usd |
| `spend.cost_jobs` | integer | How many of `spend.jobs` gave a cost; fewer means the cost is partial ("3 of 5 jobs") | jobs.cost_usd not NULL |
| `spend.no_cost_jobs` | integer | How many of `spend.jobs` ran and ended with no cost given. A job that still runs, or never started, is not counted; a recorded cost of 0 is a cost | jobs.state, jobs.cost_usd NULL |
| `spend.estimated_usd` | number | How much of `spend.cost_usd` is the runner's estimate; a cost with no flag counts as estimated | jobs.cost_estimated |
| `spend.tokens[].kind` | `input`, `output`, `cache_read`, `cache_write` | Kind of token, in that order | |
| `spend.tokens[].total` | integer | Tokens of that kind | jobs.input_tokens, output_tokens, cache_read_tokens, cache_write_tokens |
| `spend.tokens[].jobs` | integer | How many of `spend.jobs` gave that kind; fewer means the total is partial | that column not NULL |
| `jobs_without_session` | integer | How many of the ticket's jobs ran and ended with no session run, checks included: they have no row in `GET /api/tickets/{id}/sessions`. A job that never started, or still runs, is not counted; 0 with none | jobs, session_runs.job |
| `checks_without_session` | integer | How many of those jobs are checks. The rest are model jobs from before yard kept sessions | jobs, session_runs.job |
| `waiting` | object or null | Why the ticket waits now: its open row of `ticket_waits` (worker.md, section 6b); null with none | ticket_waits |
| `waiting.reason` | string | The reason | ticket_waits.reason |
| `waiting.host` | string or null | The host in question | ticket_waits.host |
| `waiting.cause` | string or null | What within the reason held it, such as `t-12 priority` or `memory` | ticket_waits.cause |
| `waiting.detail` | string or null | The refusal's own words | ticket_waits.detail |
| `waiting.since` | ms | When the row opened | ticket_waits.started_at |
| `comments` | object | The ticket's comment thread (Comments on a ticket): `{topic, to, count}`. `topic` is its root, `null` before the first comment; `to` the role the next comment goes to, `null` when the repo has none; `count` the thread's posts, events aside. The posts are read with `GET /api/topics/{id}`, and the thread is in `threads[]` once. Overview draws them with the shared thread message list and composer | ticket_comments, posts, config |
| `merge_hold` | object or null | The ticket's merge hold (move.md, section 3), `{by, why, since}` with `since` in ms; `null` with none | merge_holds |
| `external` | object array | As `tickets[].external` of the list. While it is not empty the held text reads `waiting on <owner>/<repo>#<n>`, parked or not | external_holds |
