## Settings

Settings holds what is administration: passkeys, backups, recorded answers, settings and the stopping controls.
From 900px it is reached from the gear at the foot of the left column; under 900px from a gear at the top right of home, named "Settings".
The route is `#settings`.
The app's menu holds "Settings…" on Command-comma (app.md).
The web Settings page at `/settings` offers Skills: the grouped targets, counts, sizes, search, read-only skill text, immediate signed saves and failure rollback follow app.md, Skills.
It reads the collection on opening and after a save, and signs in with the owner's passkey when needed.

In the app each row but "Theme" and "Text size" opens a screen of its own.
Models and Limits and timeouts show each operating setting as a row: a setting whose `input` is `int`, `bytes`, `model`, or `role` without `many` is edited on that row (see "Changing an operating setting"), and every other setting's row opens a screen of its own.
Model values on list rows and on a setting's own screen use the choices' display names in order, joined by ", then "; an unknown model keeps its name.
Roles use display names, kinds a comma-separated list, bytes their size and numbers their unit.
On list rows and on a model setting's own screen, a default line appears only when the value differs from the default or was set; list rows show the setter and reason when present.
On a setting's own screen, list defaults use display names for models and comma-separated values for other lists, never raw JSON brackets or quotes.
Models names steps by their word, groups tiers under the step, and names roles by their display names.
Limits groups keys by the part before their last dot, using the last part as the row name; keys without a dot go last under "Other".
Each row's accessibility label is its full key.
The groups stand in the order of the table.

In the app each group is a section at every width: its heading in the base text colour at medium weight, above one rounded, bordered box of its rows with a hairline between rows.
From 900 points the content of Settings, and of every screen opened from it, is one column centred in its pane, at most 680 points wide at 100% text; the maximum grows with the text size.
A narrower card fills it.
The scroll bar stays at the pane's edge, the header row is unchanged and the foot lines up with the column.
While the reads are out, "What you see" is already in place at the top and "Reading" stands below it; a failed read keeps its line inside its own section.

| Group | Rows |
|---|---|
| What you see | In the app, "Theme": "System", "Light" or "Dark", chosen on the row (app.md, Theme). "Text size": changed on the row (app.md, Text size). "Notifications": the notification sheet. "Hidden channels": the list of hidden channels by latest post, each opening its channel, or "No hidden channels" (a list still being read says "Loading", and one that cannot be read says "Could not read it", never "No hidden channels"); it also stays reachable at the foot of Channels. "Your picture": the picture sheet |
| How Yard runs | "Models", "Limits and timeouts": the operating settings (settings.md), each with its value, its default, who set it and why. In the app, "Skills": which skills each role and job type uses (app.md, Skills). "Files": space used of `files_max_total_bytes`, read as "<used> of <limit> used", the kinds and the script hosts. |
| The record | "Answers recorded for you": the list, with "Not what I said". A keep-list answer only its recorder acts on holds at once and is here, never on a confirm card. "Backups": the last one, the nightly one, and where they go. The nightly line reads "Nightly push <time>" when the latest push worked, "Nightly push failed, last worked <time>" when it failed (`<time>` is `nightly_at`), "Nightly push failed, none has worked" when it failed and `nightly_at` is null, and "No nightly push yet" when `nightly_ok` is null; a failed push is drawn as bad. The Backups row on the list reads "Last <time>" of the newest copy ("None yet" with none), and "Last <time> · nightly push failed", drawn as bad, while the latest push failed. A stale or missing copy is not marked here: home raises it as trouble |
| Your devices (the app's name for this group) | One row per passkey: its label and when it was last used. "Add a device", the "Add another passkey" flow in the app: it opens the "Enrol with a code" sheet (`app.md`, Sign-in), and the list is read again once the passkey is added. Designed and not built: it asks for the passkey and shows a QR code for the new device instead (`app.md`, Add a device). A passkey's screen renames it and removes it; the last one cannot be removed. A kind that is `unknown` is not drawn |
| Stopping things | "Restart a role", "Stop a lane", "Restart the workers", each with its sheet. The last two are drawn in red |
| Foot | The version of `yardd` and the console's address |

| Item | Rule |
|---|---|
| Changing an operating setting | The owner may set any operating setting from its row, or from the screen its row opens, within the bound settings.md gives, with a reason. It is `yard set` by `owner`, and the value is held as one admin set: a role cannot change it. "Use the default" clears it, and a role may set it again. The rules that let a role move a value one way only do not bind the owner, as they do not bind admin. A role's refused `yard set` names who holds the value and since when ("set by owner at <time>"), and `yard settings` and the row show the same. In the app, a row that is edited in place sends nothing when its value changes: it opens to show the bound's words, the required "why" field, Set, Cancel and, when the setting is set, "Use the default". A press on the name opens it with no change, and it still needs a reason. Set sends the write; Cancel puts the value back. One row is open at a time: changing another while one has an unsent change leaves the first as it is and says "Set or cancel the change above first" ("below" when it is below). A refusal shows on the row in the console's words and keeps what was typed, a read that lands does not overwrite an unsent change, and leaving the page drops it. The screens list rows open have no Cancel: Back drops the change |
| How a value is edited | Each operating setting is edited, on its row or on its screen, with the control its `input` names (`GET /api/settings`), never a free text field. `int`: a number with its unit beside it and a stepper, held within `min` and `max`; the keyboard on iPhone is the number pad. With `off`, 0 is also held and the stepper goes from `min` down to 0 (off) and from 0 up to `min`. `bytes`: a number and a unit menu (KB, MB, GB), held within `min` and `max`. `models`: the list in order, each row a model's `display` with a handle to move it and a control to remove it, and "Add a model" opening a menu of `choices` not already in the list; with `family`, a removal or an addition that would leave the config without a reviewer family outside the authors' is not offered (under `[models] review_family = "prefer_different"` no input has `family`, so every edit config load accepts is offered). `model`: a menu of `choices` with "None" first; a value the menu cannot show (a fallback list of several, or tiers) is kept as it is until the owner picks a model or None. `role`: a menu of `choices`; with `many`, each choice is a switch, in the order picked, the first takes the alert and the rest get copies, and at least one stays on; a list read from the file is kept as it is until the owner changes it. `kinds`: one switch per kind in `choices`, at least one on. A tiered step has no row of its own: each tier (`models.<step>.small`, `.normal`, `.deep`) is a row, grouped under the step's name. On a row the control is at the row's side, or wraps under the name where it does not fit. The bound's words are under the control, on a row once it is opened. A value the control cannot reach is not offered, so a refusal for the bound never happens from the app |
| A kept setting | Shown with its value and the line "Changed in the config file". Never a secret: a key file's path and a token are not in the read |
| An empty group | A row with nothing to show says so on the row ("None in 30 days") and still opens |

| Where | Rule |
|---|---|
| `GET /api/settings` | `operating[]`: `{key, value, default, bound, input, set_by, why, at, ignored}`, where `input` is how the value is edited: `{"kind": "int", "min", "max", "unit"}` with `unit` one of `count`, `seconds`, `minutes`, `hours`, `days` or `percent` and `max` null when unbounded, and `"off": true` when 0 is also allowed, to turn the setting off; `{"kind": "bytes", "min", "max"}`, where for `console.file_max_bytes` `max` is the lower of 100 MiB and `files_max_total_bytes` in force, and for `console.files_max_total_bytes` `min` is the larger of 1 KiB and `file_max_bytes` in force; `{"kind": "models", "choices": [{name, display, family}], "family"}`, the file's pool, with `family` for `models.build`, `.fix`, `.review`, `.behaviour` and `.verify`, left out under `[models] review_family = "prefer_different"` (models.md section 1): `{"as": "author", "authors": [family], "reviews": [[family]]}` for a build or fix list, the families of the author lists the key leaves as they are and of each review, behaviour and verify list, each of which needs a family outside the authors' once the edit is in; `{"as": "reviewer", "authors": [family]}` for a review, behaviour or verify list, the families of every author list, of which it needs one outside; `{"kind": "model", "choices": [{name, display, family}]}`, one model from the pool or none, for `roles.<name>.model`; `{"kind": "role", "choices": [name]}`, the configured roles, for `console.yardd_replies_to`, and for `alerts.*` with `"many": true`, where the value may be a list of roles; `{"kind": "kinds", "choices": [kind]}`; `input` is null for `service.pages`, for `repos.<name>.share_milestones`, a list of milestone names, and for `repos.<name>.pr_title` and `repos.<name>.commit_message`, subject templates, which `yard set` alone changes; `kept[]`: `{key, value}` for the kept settings the rows name, exactly `console.file_script_hosts`, `console.push_hosts` and `service.backup_dir` as `{host, directory}`; `files`: `{used_bytes}`, the bytes `files/` holds now, by the same count the upload check uses. With no `[console]` table, `operating[]` still lists `console.file_max_bytes`, `console.files_max_total_bytes` and `console.file_kinds` with their built-in defaults as both `value` and `default`, the ones the upload check uses (D-583-1); `yard set` refuses them until the table is there. No secret is in it |
| `POST /api/settings` | A session write: `{"key", "value", "why"}`, or `{"key", "clear": true, "why"}`. `why` is required in both, as `yard set` requires it. Refused as `yard set` refuses, with the same words |
| `POST /api/passkeys/{id}` | A session write: `{"label"}` renames; `{"remove": true}` removes, refused for the last one |
| `POST /api/passkeys/codes` | Not built. Issues a one-time code for a new device; always with a fresh passkey assertion (Passkey, A code for another device) |

### A role's sheet

Opened from the name atop the role's Direct page (D-1426-1) or a role's row in a thread's subscriber list, and from nowhere else.
It shows what `GET /api/roles/{name}` returns, and nothing on it is editable: the owner changes a lesson or a commitment only by a note to the role (roles.md, "What the owner sees").
A head, Now, "Waiting on" and four tabs, in this order (D-584-1, t-1425):

| Opening and closing | Rule |
|---|---|
| The button | The pill at the top of the Direct page, holding the role's name and its thread count, is one button. It carries no picture: the sheet shows that |
| From 900px | The sheet opens in the right pane, where a thread goes, under an "About" bar with a close button. The conversation stays in view and usable, and the name shows pressed. Unlike a thread, the sheet never covers the conversation here: where a thread would not fit beside it ([A narrow window](screens-shell.md#the-thread-beside-its-channel-from-900px)), the conversation keeps 320px, the sheet takes what is left, less than a thread's 460px, and the boundary between them does not drag. The name again, Escape or the close button shuts it |
| A thread | A thread whose home is this Direct page goes over the sheet, and closing it brings the sheet back. A thread that lives in a channel opens in that channel |
| From a thread | From 900px the sheet takes the thread's place and size in the right pane, under its About bar, without changing the main column. Close, Escape and Back return to the thread with its scroll and draft. Below 900px it is a screen over the thread, with Back to the thread. A sheet already under that thread does not leave a second copy on the stack. Moving to another place closes a sheet opened from a thread; the place keeps its thread, not the sheet |
| Leaving the page | The page keeps its open sheet for the session, on the same tab, as a place keeps its thread (app.md, On the Mac) |
| Under 900px | The sheet is a screen of its own, with Back to the conversation where it was left. A thread opened from it is pushed over it, and going back shows the sheet |

| Part | What it shows |
|---|---|
| Head | The role's picture or mark, its name, and its state in words. `working`: "Working for <time>" from the earliest `started_at` in `running` ("Working" with none). `idle`: "Idle since <time>" from `idle_since`, or "Idle" when it is null. `stuck`, by `cause`: "Stuck: its last job failed" (`failed`), "Stuck: its last job ran out of time" (`timeout`), "Stuck: a job has waited over 10 minutes" (`waited`), and "Stuck" for any other. No `state`: no words |
| Now | One line per entry of `running`, its `subject`, the oldest first. With none running, `doing` and "since <how long ago>", or "Nothing running" when the role set no line. Then "<n> queued" when `queued` is over 0 |
| Waiting on | One line per entry of `waiting`; the part is left out when there is none |
| Tabs | Today, Threads, To do and Lessons, each with its count; the sheet opens on Today |

| Tab | What it shows | Count | A closed row's mark | With nothing |
|---|---|---|---|---|
| Today | Today's decision and alert posts, newest first. Opening a decision adds its id, and "ratified by <role>" when ratified | the posts | the time and "Alert" or "Decision" | "No decisions or alerts today" |
| Threads | `GET /api/topics?state=any&role=<name>`, newest last post first, each with that post's time and opening its thread. "Show older" reads the next page (`before=next_before`) while there is one. Refresh reads the first page and then the pages already opened from the new cursors, removing threads no longer on the list and using the last new cursor for "Show older"; if a read fails, the last list stays | `total` | (a row is its title and time) | "No threads with you" |
| To do | The commitments, as trigger and text, then the repo decisions. Opening a repeating commitment adds its fire count and tokens, and a repo decision its repo and doc | both together | "fired <how long ago>" for a fired commitment, "lapsed" for a lapsed decision | "Nothing to do" |
| Lessons | "<n> changed this week" (`lessons_changed_7d`), then the lessons, newest first. Opening one adds its scopes | the lessons | the kind | "No lessons yet" |

| Item | Rule |
|---|---|
| A closed row | In Today, To do and Lessons, the first line of its words and its one mark. A press opens the whole text and what the tab adds; a second press closes it |
| The head's time | One unit, rounded down: "under a minute", "4 min", "2 h", "3 d" (D-1425-1). A screen reader says the words in full ("2 hours") |
| Idle since | The time of day when it is today, else the day and time |
| A time | "since" under Now and "fired" read as how long ago, never as a date: "just now" under a minute, then whole minutes, hours and days ("2 hours ago", "1 day ago") (D-584-1). A time of today's post is the time of day; a thread's is as "Times" says |
| The tabs | On one line at any width, count and text size, scrolling sideways when they do not fit |
| A read that fails | The sheet: "Could not read it". The threads alone: Threads has no count and reads "Could not read it", and the rest shows. An older page: "Could not read older threads", and "Show older" stays |

## Reports

The look: `mocks/mac/mock-reports.html`.

Reports is System's fifth tab, under System's head and status block, with no page or row of its own in the left column or on Home (t-1759).
A last place kept as Reports opens System on this tab.
The tab reads only while it is the open one, and a read that fails leaves the head and the other tabs as they are.

The tab holds "The week".
While at least one standing report is written, they are listed above it under "Standing", one row per repo, and "The week" is then headed by name.
A row opens its report: pushed on iPhone, beside System where the window is wide enough.
A report is at most 760px wide.

### The week

| Item | Rule |
|---|---|
| Range | This week, 30 days, 90 days |
| The sentences | Up to four, as System opens: merged against filed and what that did to the open list; the median and one-in-ten time from filed to merged; parks, parks per merge and the two largest causes; spend in dollars, saying how many jobs have no cost recorded when any lack one |
| Charts | Labels use the chart's actual card width, including after the sidebar is resized with no standing report open. One per question, a bar per day: merged and filed side by side; parks stacked by cause, the four largest named and the rest as Other; spend in dollars. Each has a legend when it has two or more series, This week: a value on each bar's total, always. With 30 and 90 days: a value on the highest bar and on the latest day only, and every day's numbers in the hover (on iPhone, press and hold), and as one VoiceOver element per day (app.md, Reports in the app) |
| Findings | Review findings by cause over the range, as one line of counts |
| Spend | Dollars from the recorded cost of jobs and of activations, which are absolute. Quota is not here; it is fuel, in System. An activation whose cost is its session's running total (`cost_per_session`), resumed from an earlier run, adds what the total grew by since the last earlier run that recorded one |
| Repository choice | At the top, when at least two repos are configured, a switch offers All repos followed by each configured repo; it opens on All repos and is not remembered. Choosing a repo reads the current range again; changing range keeps the choice and stale answers are dropped. An open report of another repo closes. An answer without `repos`, or with fewer than two, draws no switch |
| Spend chart | Stacked by day from bottom to top in kind order, with a legend and six theme colours. Each bar's value is its total; the hover or hold box and VoiceOver name every nonzero kind with its dollars. Under the chart, nonzero kinds have a swatch, name, dollars and whole-percent share, largest first, ties in kind order. On All repos only, a nonzero amount not tied to a repo is a separate line. An answer without `spend_by_kind` draws the original one-series chart without kind lines; an absent `not_tied_usd` draws no line |
| Kinds of work | Five, in this order: Build (`build`), Fix (`fix`), Review (`review`, `review-behaviour`, `verify`), Prepare (`questions`, `diagnose`, `plan`, `plan-verify`), Roles (activations and `helper` jobs). A kind none of them takes is Other, so the parts add up to the total |
| Spend's repo | A job's is its ticket's. A `helper` job, which has no ticket, takes the repo its row names (`slot_repo`, or `repo` in its `edit` JSON), else its `parent` activation's repo, else none, as one a `caller` started (D-1756-1); it is in Roles in every case. An activation's is its ticket's, else the one repo whose `[repos.<name>] role` is its role, else none when the role runs none or several. A repo the config no longer names counts as none. Spend with no repo is in all repos only, and is given as `not_tied_usd`, shown as "Not tied to a repo", so the repos and that amount add up to the total |
| Written reports with one repo | With one repo chosen, the page lists only that repo's written report, and nothing when it has none. The app filters the list: `GET /api/reports/standing` does not change (D-1756-1) |
| The read | `GET /api/reports?range=week|30d|90d` gives `{range, repos: [<owner/name>], days: [{day, merged, filed, parks: {<cause>: n}, spend_usd, spend_by_kind: {build, fix, review, prepare, roles, other}}], lead_time: {median_hours, p90_hours}, findings: {<cause>: n}, jobs_without_cost, not_tied_usd}`, days in the owner's time zone. `repos` lists all configured repositories in name order, unchanged by the choice. `not_tied_usd` is over the whole range, and 0 with a repo. An optional `repo=<owner>/<name>` narrows every figure to that repo. Another range, or none, or a repo the config does not name, is a 400 |
| The days | `week` is the last 7 calendar days in the owner's time zone, today included; `30d` and `90d` are 30 and 90 days the same way (D-1591-1). Every day has an entry, oldest first, with zeros and an empty `parks` when nothing happened. A day runs midnight to midnight, so a day the clocks change is 23 or 25 hours |
| What is counted | Every repo yard serves, or the one `repo` names. A ticket counts in `filed` the day it was filed and in `merged` the day of its first `merge.done`. A park counts the day it began, under its reason. `spend_usd` and `jobs_without_cost` take a job or an activation the day it ended; a check, which runs no model, and a job or activation that never started are not ones without a cost. `findings` counts every finding of a review in the range, whatever became of it |
| Lead time | Hours from filed to merged over the tickets merged in the range, the median and 90th percentile by nearest rank; both null when none merged |

### Standing reports

Yard can count; it cannot say which count matters this week or what is being done about it.
So a repo's health is reported by the role that owns it.

| Item | Rule |
|---|---|
| Who writes it | The role that owns the repo's health: `[repos."<owner>/<name>".report] owner = "<role>"` and `title = "<name on the page>"`, kept settings; a role that is not configured is refused at load. Yard does not write it. A figure may come from `yard query`, and the judgement is the role's |
| Its form | A byline, "Written by <role>, <time>". A verdict: the status mark with "On track", "At risk" or "Off track", and one sentence. Optionally the path: the stages toward the goal, the current one marked. Then findings, then folded detail |
| A finding | One line that can be read without opening it: its status mark; the claim; at the right a figure, with a small line of its history when one is given; and under the claim "Doing: <what>", with the tickets linked, or "Nothing to change." Opened, it holds the reasoning in Markdown, ending with what would change the judgement, and its evidence |
| Folded detail | Named sections, each a row with its name and a one-line summary, that open to Markdown: tables of every number the findings rest on |
| An old report | A standing report written more than 24 hours ago carries the watch mark in the list and "written <n> days ago" in its byline |
| The write | `yard report write --repo <owner>/<name> --file <json> --from <role>`, from that repo's report owner or admin; anyone else is refused, "only <role> writes <title>'s report". The file is `{verdict: {state, line}, path: [{name, note, here}], findings: [{state, claim, doing, figure: {value, unit, series}, body}], detail: [{name, summary, body}]}` with `state` one of `good`, `watch`, `bad`; `path`, `figure` and `detail` are optional, and a file that breaks the shape is refused naming the field. Required, and refused by name when missing, null or of the wrong type: `verdict.state`, `verdict.line`, `findings` (may be `[]`); in each finding `state` and `claim`; `figure.value` when `figure` is given; `name` in each stage; `name`, `summary` and `body` in each detail section. Required text that is empty or only spaces is refused too. Optional: `path`, `detail`, a stage's `note` and `here`, a finding's `doing`, `figure` and `body`, a figure's `unit` and `series`; left out and null mean the same. An unknown field at any level is refused, naming it with its place, such as `findings[1].dong`, and the other refusals name the place the same way. A `doing` that is empty or only spaces is refused: leave it out when there is nothing to change. Each write is a new row in `reports` (`repo`, `by`, `at`, `body`), so two writes at once both stay, and the page shows the latest. A refused write stores nothing |
| The reads | `GET /api/reports/standing` gives `[{repo, title, by, at, state, line}]`, and with `?repo=` the latest report whole, `{repo, title, by, at, verdict, path, findings, detail}`, in the write's shape, with what the write left out filled in, since the app's shapes don't take null everywhere: `path`, `detail` and `series` are `[]`, `here` is false, `unit` and `body` are `""`, and `note`, `doing` and `figure` are null. `?repo=` is a 404 for a repo that names no report owner or has no report yet. `title` is the config's; `by` is who wrote that report, so after the owner setting changes the old report stays listed under the role that wrote it until the new owner writes |
| No report | The list leaves out a repo with no report, and the tab says nothing of standing reports for an empty list; a failed read is "Could not read it". A repo that names a report owner and has no report yet is one of those left out |
| Not here | What a report measures and when its owner writes it. Those are the owning role's, by its charter |
