### GET /api/skills

Returns `configured`, `version`, `read_at` and `skills` from the last read of the configured pack.
Each skill has `name`, `description` and `bytes` (the size of `SKILL.md`).
Without `[skills]`, `configured` is false, `version` and `read_at` are null and `skills` is empty.
When configured but not yet read, `configured` is true with the same empty values.
The response also has `roles` and `pipelines`, from the settings in force, including names absent from the collection.
Each role has `name`, `display_name` (falling back to the id) and `skills`, an object from selected skill names to `useful` or `always`.
Each pipeline has `name`, `repos` (every configured repo using it for any ticket kind), and `nodes`; each job or review node has `name`, `label` (its brief or review kind in plain words), and `skills` in the same form.
An absent skill is off; a selected name absent from `skills` in the collection is missing and can only be turned off.
The lists are still present without a collection; clients may show only the no-collection message then.

Fixture: `fixtures/skills.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `configured` | bool | Whether the config has `[skills]` | config |
| `version` | string or null | The pack version of the last read | the skills pack |
| `read_at` | ms or null | When the pack was last read | the skills pack |
| `skills[].name` | string | The skill's name | the pack's index |
| `skills[].description` | string | Its description | the pack's index |
| `skills[].bytes` | int | The size of its `SKILL.md` | the pack's index |

### GET /api/skills/{name}/text

Returns `name` and `text`, what the skill's `SKILL.md` says at the version last read, without its front matter.
It is read only: no endpoint changes a skill's text.
A name not in the collection, or no collection, returns 404; a collection that cannot be read returns 500.

Fixture: `fixtures/skill_text.json`.

### GET /api/roles

Built by t-3059: [role-machines.md](../role-machines.md), section 9's placement reads separate selected and actual machines, including unreachable, waiting-for-machine and stop-pending states.
The owner/admin placement writes are built by t-3058 (Write endpoints).
Fields are additive for existing clients; remote placement remains disabled.
The shared machine object is specified above under "Role machine fields".

Fixture: `fixtures/roles.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `roles[].name` | string | Role name | the keys of the config's `[roles]` tables, and the roles `[repos.<name>] role` names (`Config::role_names`) |
| `roles[].doing` | string or null | The one line the role sets; `null` until it sets one | role_status.doing, set by `yard status --role <name> --doing <s> [--waiting <s>]...` |
| `roles[].machines` | object | Default, saved placements and active machine routes; never execution inferred from a default | role placement reads |
| `roles[].machines.default_host` | string or null | Chosen default machine; null for a role with a `hosts` list, whose `machines` also has that list as `hosts`, string[], first choice first | role_defaults |
| `roles[].machines.placements`, `roles[].machines.active` | array | Saved overrides and active activation machine objects, as specified above | role_placements, activations |
| `roles[].since` | ms or null | When it set that line; setting the same line again keeps the time | role_status.since |

### GET /api/roles/{name}

A role's status sheet.
Fixture: `fixtures/roles/*.json`.
Unknown role: 404.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `name`, `doing`, `since` | | As in the list | As in the list |
| `machines` | object | As in the role list: default, saved placements and active routes | role placement reads |
| `machines.default_host` | string or null | As in the role list, with `hosts` beside it for a role with a list; not an actual process | As there |
| `machines.placements`, `machines.active` | array | Saved overrides and queued/running activation machine objects | role_placements, activations |
| `waiting` | string[] | What it waits on, as the role wrote it; `[]` until it sets any | role_status.waiting |
| `state` | `working`, `idle`, `stuck` or null | As `direct[].state` in `GET /api/nav` ("A role's state"); `null` for a role yard does not run as jobs | activations, config |
| `cause` | `failed`, `timeout`, `waited` or null | Why it is stuck ("A role's state"); `null` unless `state` is `stuck`. The app reads a cause it does not know as plain "Stuck" | activations |
| `idle_since` | ms or null | When its newest job ended, for an `idle` role that has had one; else `null` | activations.ended_at |
| `running[]` | array | Its running jobs, the earliest started first; `[]` with none | activations |
| `running[].subject` | string | What the job is about, in words, at most 140 bytes (below) | |
| `running[].started_at` | ms | When it started | activations.started_at |
| `running[].ticket` | string or null | The ticket `subject` names, for the app to link | activations.ticket |
| `running[].post` | integer or null | The post or thread `subject` names, when it names no ticket; a sweep of one alert gives it beside the ticket | posts.id |
| `queued` | integer | Its jobs that are queued, counted apart from the running ones | activations |
| `posts[].id` | integer | Post id | posts.id |
| `posts[].at` | ms | When posted | posts.at |
| `posts[].sender` | string | The role | posts.sender |
| `posts[].kind` | `decision`, `alert` | Kind | posts.kind |
| `posts[].ticket` | string or null | Ticket it is about | posts.ticket |
| `posts[].lines` | string[] | The body, one entry per line | posts.body split on newlines |
| `posts[].decision` | object or null | For a decision post | |
| `posts[].decision.id` | string or null | Decision id | the first `D-<ticket>-<n>` in the post's body that the decisions table holds; `null` when it names none (a decision with no ticket has no id in the store) |
| `posts[].decision.ratified_by` | string or null | Ratifying role | decisions.ratified_by of that decision |
| `posts[].decision.ratified_at` | ms or null | Stored ratification time in milliseconds; null when unratified | decisions.ratified_at of that decision |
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

A running job's `subject` (D-1424-1) is what the job has, from these.
A thread, post or promise that is on a ticket still reads as itself and links as its own row says; the ticket stands in only when its words are blank:

| The job is about | `subject` | `ticket`, `post` |
|---|---|---|
| a ticket: its stop, its event, or the new ticket | its id and title, "t-924 Pull down to refresh" | the ticket, null |
| a thread | the thread's title | null, its root post |
| a post | the post's headline line | null, the post |
| a promise come due, a repeating one's fire included | the promise's first line | null, null |
| a sweep of alerts | "Checking " and what its alerts cover, each once, comma separated: "stopped tickets", "failed jobs", "open findings", "hosts", "GitHub and CI", "token caps". When no alert's cover is known, the first one's headline | when the sweep holds one alert, its ticket and the alert post; else null, null |
| an improvement run, a status note or the run before one | "Its improvement work", "Its status note", "Its work before a status note" | null, null |
| none of these, or blank words | "Its work" | as the row that applied |

Posts are today's posts sent by the role, of kinds `decision` and `alert`.
The sheet's threads with the owner, and their `total`, come from `GET /api/topics?state=any&role=<name>`.

### GET /api/roles/{name}/activations

A role's usage per day in the owner's time zone (`[console] time_zone`) and its activations in those days (`docs/design/roles.md`, section 6).
Fixture: `fixtures/roles/*/activations.json`.
Query `days`, 1 to 90, default 7; anything else is 400.
Unknown role: 404.
Cost and unprompted notes are in `yard activation cost` only.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `days[].day` | string | `YYYY-MM-DD` in the owner's time zone; every day of the range, newest first | |
| `days[].activations` | integer | Activations that ended that day | activations.ended_at |
| `days[].tokens_in`, `days[].cache_read`, `days[].cache_write`, `days[].tokens_out` | integer or null | Sums over those activations; `null` when none recorded it | activations |
| `days[].wall_ms` | integer or null | Sum of their wall times | activations.wall_ms |
| `days[].misses_by_role`, `days[].misses_by_others` | integer | Misses marked that day against the role's posts, by the role itself and by anyone else | misses.by, posts.sender |
| `days[].session` | object or null | The long session's recorded day | session_days |
| `days[].session.tokens_in`, `days[].session.cache_read`, `days[].session.cache_write`, `days[].session.tokens_out`, `days[].session.wall_ms`, `days[].session.turns` | integer | As recorded | session_days |
| `rows[].id` | string | `A-<id>`; each activation queued or ended in the range, newest first, so every activation a day's totals count is listed | activations.id |
| `rows[].subject` | string | Its subject as `yard activation list` prints it: `<kind>` or `<kind>:<id>`; `alerts:<batch id>` is a role's fixed 10-minute alert sweep, and `due:S-<part id>` a part of its shared sweep (roles.md section 3). Posts and their fields do not change | activations.subject_kind, subject_id |
| `rows[].ticket` | string or null | `t-<n>` | activations.ticket |
| `rows[].end_reason` | string or null | `settled`, `waiting`, `unsettled`, `timeout`, `failed`, `stopped`, `compacted`, `interrupted` (roles.md, How an activation ends); `null` until it ends | activations.end_reason |
| `rows[].resumed` | bool | Whether it resumed an earlier harness session | activations.resumed |
| `rows[].started_at` | ms or null | When it started | activations.started_at |
| `rows[].tokens_in`, `rows[].cache_read`, `rows[].cache_write`, `rows[].tokens_out`, `rows[].wall_ms` | integer or null | From its job record; `null` when the record lacks it | activations |
| `rows[].machines` | object | Selected and immutable actual route, delivery and blocking state, as specified above | role placement reads |
| `rows[].machines.selected_host`, `rows[].machines.actual_host` | string or null | Actual requires a recorded start; a missing legacy snapshot stays null | activation_placements, role_routes |
| `rows[].stable_hash` | string or null | First 8 hex of its stable part's hash | activations.stable_hash |

The System tab reads `days=7` of this endpoint for each role (not `owner`) and shows one table, "Misses marked, last 7 days": a row per role with the sums of `misses_by_role` and `misses_by_others`.
A role whose read failed is left out of the table.

### GET /api/activity

Today's record: yardd's events and roles' decisions and alerts, newest first, without pushes and CI results; `?all=1` returns those too, for debugging.
Fixture: `fixtures/activity.json`.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `items[].at` | ms | When | events.at or posts.at |
| `items[].source` | string | `yardd` for its own record, else the posting role | posts.sender |
| `items[].kind` | `merge`, `park`, `main`, `ticket`, `button`, `decision`, `alert`; `ci` only with `?all=1` | Row label and filter | see below |
| `items[].ticket` | string or null | The row opens this ticket | events.ticket_id or posts.ticket |
| `items[].text` | string or null | One line, for a yardd row | written by yardd from the event |
| `items[].role_machines` | array | For a post, its thread's per-role selected placements and active session/delivery/blocking states; empty for a yardd event with no post | role placement reads |
| `items[].post` | object or null | For a role's post: the post, as in `roles/{name}`.posts | posts |

yardd rows come from: owner `ticket.edited`, `ticket.owner_change`, `ticket.priority`, `ticket.merge_hold` and `close.requested` (ticket, naming the owner); `merge.done` (merge); `after_merge.save_unused`, a save on the branch no job laid over, noted when the branch is deleted (merge, t-697); `parked`, `unparked`, `spend.stopped` (park); main turning red or green (main; from the `main_states` record, so it survives a restart); `main.hold_passed`, a marked fix merged through a red main or release run, with who marked it and why (main); `push.done`, `wait_ci.done`, `wait_ci.rerun`, `ci_fix.sent` (ci, with `?all=1` only); and the owner's own writes: posts, answers and button presses (button).

A role's row is one of its `decision` or `alert` posts, and yardd's own alert posts to `owner` show the same way, with source `yardd`; other posts by roles are on the board, not in the activity.
A decision post's `decision` is the first `D-<ticket>-<n>` its body names that the store has, with every field `null` when it names none.

### GET /api/status

The payload also includes `github`: entries for `agents` and `reviewer`, each `{app, account, allowance, routes}`, one per owner account seen in the last hour or with a current allowance.
An App with no such account has one entry, with `account` null; rows logged before accounts were kept show only there.
`allowance` is `{remaining, limit, reset}` with reset in Unix seconds, or null with no current figure.
Only the account's newest complete installation-token `core` response supplies it, and it expires at reset.
`routes` contains `{app, account, method, route, count, caller}` for the last hour, aggregated in SQL, largest count first (ties by app, account, method, route, caller).
`caller` names the part of yard that requested it when known, otherwise null.
Retries count; `gh-token` handout rows do not.
The sibling `github_callers` and `github_tickets` arrays aggregate across apps and routes for the last hour, with `{name, charged, unchanged, unanswered}`: `charged` counts non-304 responses as a conservative proxy, `unchanged` counts 304s, and `unanswered` counts requests with no response.
A null name means unknown caller or no ticket; ticket names are decimal strings.
The arrays sort by charged count then 304 count descending, then name.
`yard status` text shows the same figures and route counts and explicitly says when no current allowance exists.

The status payload also has `work_in_progress`: `{total, limit, repos}`, where `limit` is null when unset and `repos` maps repo names to counts, including zero for configured repos.
Text status shows the same total, limit and per-repo counts.
The definition and live setting are in settings.md; this reporting slice does not hold starts.

The whole `yard status` payload (contracts.md, Service): `host`, `paused`, `red`, `running`, `parked` (the ids this host holds that are stopped), `parks` (every parked ticket as `{ticket, reason, taker, since, unparks, sweep_wait}`; `sweep_wait` is `{since, at}` in Unix ms or null, as `park.sweep_wait` on the ticket page), `lanes` (`{in_use, cap}`, the lane cap's count), `builds` and `outage` (`{from, to, text}`, times in ms, or null: the last gap of more than an hour without yardd, shown for 24 hours after it ends; the rule is identities.md, "Sleep and restarts", and `text` is the line `/pause` and `yard status` show).
Any reader but a job's token (Passkey, Every read wants a reader).
Fixture: `fixtures/status.json`.


Text `yard status` also shows each configured off-host backup push destination's last successful push start time in the owner's time zone, or `never`, and marks a latest failed push while retaining the last successful time.
With none configured it says no destination is configured.
This adds no field to the status payload; the push and its schedule are in contracts.md, Off-host push.

### Running members

A ticket whose `group` members run at the same time (pipeline.md section 1, "Groups") stays one entry in every list, and no field is added (t-1739, D-1736-1).
`position` and `running[].step` name each member whose job is started and not ended, in `members` order, node names with spaces: `check, code review`.
A member still waiting for its slot is not named, and one that ended drops out; before any member's job starts they say `waiting to start`, `yard status` lists the id alone and `yard ticket show` has no `running:` line.
`running[].host` is the lane's host and `running[].since` the start of the newest job still running, as for one job.
`running` in the `yard status` payload stays a list of ids; the command's text adds the names (`running: t-1 (check, code review), t-2`), and `yard ticket show` has a line `running: check, code review` while the ticket is claimed and not parked.
