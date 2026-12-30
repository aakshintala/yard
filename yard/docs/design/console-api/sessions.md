## Sessions

The session log (harness.md, section 3) keeps what each run of a session was told, what it wrote and the commands it ran.
The console shows a ticket's runs on its page, one run on a page of its own, and a search over every run as a kind in the search panel.
A run is reached from its ticket's page, and any run through search; a run found by search opens the same run page.
A role's runs are not listed on its page: its activations already are, and search finds a role's run by its words.

These three reads want a reader, as every console read does (Passkey, Every read wants a reader): the owner's console session, a role's token, or a job's bearer token, which the readers of harness.md section 3 then apply.
They are the only console reads a job's token reaches.
Without one the answer is 401 `sign_in`, and the page offers Sign in in that place, never "Could not reach yardd".
On a run page already drawn, a read that fails later (the session ended while the run was open) puts that notice above the events, which stay, and a good read clears it.

### GET /api/tickets/{id}/sessions

A ticket's runs, newest first.
Fixture: `fixtures/tickets/*/sessions.json`.
401 with no reader; 403 for a reader the store refuses, such as a job of another ticket.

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
| `runs[].host` | string or null | The host its job ran on; `null` for an activation or a helper with no host, and to a job's token | jobs.slot_host, jobs.host, else runs.host |
| `runs[].machines` | object | Selected/actual route, delivery and blocking state, as specified above; all machine metadata is null to a job's token, with empty deliveries | role placement reads, session reader |
| `runs[].machines.selected_host`, `runs[].machines.actual_host` | string or null | Selected and actual execution machines; both null to a job's token | immutable routes, session reader |
| `runs[].cost_usd` | number or null | What its job cost in USD, estimated or not; `null` until the job gives a cost, for an activation, and to a job's token | jobs.cost_usd |
| `runs[].outcome` | `done`, `failed`, `stopped` or null | How its job ended; `null` while the job runs and for an activation. A job that ended with a question or with findings is `done`: both are normal ends | jobs.state, jobs.reason |

On the ticket page, the Runs tab lists them, newest first, two lines each (D-1501-1).
The first line is the kind, with "review" for a review-side run, and at its right end how long it took, or "Running" with the time so far.
The second, quiet, is the host, the model, the cost and when it started, and says "Failed" or "Stopped" first when the job ended so.
A value yard does not have is left out, never "unknown" or $0.00, and the second line wraps rather than drops anything.
A row opens the run's page, which has the end time and the count of events.
With no run the tab says "No sessions yet."

### GET /api/sessions/{run}/events

One run and its events, oldest first.
Fixture: `fixtures/sessions/*/events.json`.
`after=<n>` gives the events numbered above `n` only; the run is always given whole.
404 for no such run; 403 for a run the reader may not read.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `run` | object | The run, with the fields of `runs[]` above | session_runs |
| `run.machines` | object | As `runs[].machines`, including job-reader redaction | role placement reads, session reader |
| `run.machines.selected_host`, `run.machines.actual_host` | string or null | Route labels, both null to a job's token | immutable routes, session reader |
| `run.id`, `run.kind`, `run.started_at`, `run.events` | integer, string, ms, integer | As above | session_runs |
| `run.repo` | string or null | `<owner>/<name>` of the run's ticket, which a bare `PR #<n>` in its messages is of; `null` for a run with no ticket. A job's token gets it too: a job knows its ticket's repo (D-1570-1) | tickets.repo |
| `run.ended_at` | ms or null | `null` while it runs: the page reads again with `after` on each refresh | session_runs.ended_at |
| `events[].run` | integer | The run's number | session_events.run |
| `events[].n` | integer | Its number in the run, from 0 | session_events.n |
| `events[].at` | ms | When it was written | session_events.at |
| `events[].kind` | `told`, `said`, `tool`, `compacted`, `usage`, `call1_usage`, `permission`, `reviewer_usage`, `end` | harness.md section 3 | session_events.kind |
| `events[].text` | string | What the session was told, what it said, a tool's input, the reason of a `permission`, or the harness's own error or limit message at the end | session_events.text |
| `events[].meta` | object | The rest of the event: for a tool its `name`, `result` (its first lines), `failed` and `left_out` (bytes cut), and on Fiber its `action`; for `permission`, `action`, `decision`, `decided_by`, and `reviewer_model` and `stage` when the reviewer decided; for `reviewer_usage`, `generation`, `purpose`, `action`, `model`, the four token counts, `cost` and `subscription`; for `compacted`, `before` and `after`; for `usage`, the four token counts; for `call1_usage`, nullable `input`, `cache_read` and `cache_write`; for `end`, `status`, `ended`, `limit` and `retries`; and `removed`, the secrets removed from it, when any were. A job reading its own ticket's run gets a tool's `name` alone | session_events.meta |

The run's page has a header "Session <id>", then the totals, then one quiet line: its ticket's id as a link to the ticket at its Runs tab, or the role's name; its kind; its model and harness; when it started; "running" or when it ended; the count of events; and the count of secrets removed, when any were.

The totals come from the run and the events the page holds.
A total that isn't known is left out, never shown as 0:

- How it ended and how long it took: `run.outcome` as "Done", "Failed" or "Stopped", the Runs tab's words, or "Running" and the time so far, brought up to date by each refresh.
  A run that ended with no outcome (an activation) has its time alone.
  The end event's status and limit are on its own line, not here (D-1570-1).
- Its cost, from `run.cost_usd`.
- The commands and how many failed: "24 commands, 2 failed", or "none failed".
  When any command does not say whether it failed, the number of commands is alone.
- The tokens, all four kinds of every `usage` event added up, and the share read from cache: cache read over input, cache read and cache write.
  With no input side there is no share.
  A kind that any `usage` event leaves out is not known, so a total or share that needs it is left out.
  `call1_usage` is the first call's part of `usage`, so it is not added, and `reviewer_usage` is the reviewer's part of it, so it is not added either.

Then its events in order, each with its time.
`usage`, `call1_usage`, `permission` and `reviewer_usage` are not listed.

- Told: folded to one line, "Instructions" and their first words, for the first instructions and later ones alike.
  The line is a button, named by those words, with an open or closed state, and works from the keyboard.
  Open, the text whole is under it, drawn as a message is.
- Said: the message whole, with no name.
- Tool: a command, folded to one line that says what it did, and opening to what went in and then what came out.
  Commands with no other listed event between them are one group, folded to one line together (both below).
- Compacted: one quiet line, "Context compacted", with the sizes before and after when the harness gave them.
- End: "Ended", the status, the limit when one stopped it, the retries when there were any, and the harness's text, as plain text, when it isn't the last message again.

**Group.**
Two or more consecutive commands make a group, folded at first to one line: the count, "<n> failed" in the danger colour when any did, and how long they took, as "3 commands", "1 failed", "4 min".
Only a listed event ends a group: `usage`, `call1_usage`, `permission` and `reviewer_usage` between or after commands are inside it.
A failed command is folded like the rest.
A command with no other beside it is shown as the command itself, with no group line.
Events keep the order of their numbers, whatever their times.

- Its time runs from its first command to the next listed event after it.
  With none after it, a running run shows the time so far, brought up to date by each refresh, and an ended run the time up to `ended_at`, usage events after its last command or not (D-1572-1).
  A time that isn't known is left out: a job that ended while its run has no `ended_at` gives none.
- The line is a button named by its words ("3 commands, 1 failed, 4 min"), with an open or closed state, and works from the keyboard.
  Open, a line for each command is under it, each folding and opening by itself.
- While the run goes on, a new command joins the last group, or starts the next one after a message.
  When a second command joins a lone one, the group is folded, unless the reader had the lone command open: then the group is open with that command still open, so what was being read stays in view and doesn't move (D-1572-1).
  Once formed, the group folds and opens like any other.

**Command.**
The line is "Ran" and the command, "Read" and the path, "Edited" or "Wrote" and the path, otherwise the tool's name and its input as stored, and "Failed" in the danger colour when it failed.
It is one line, cut with "…", and at larger text sizes wraps as other cut lines do; it says the first line that isn't blank, and no more than 120 characters of it.
It is a button with an open or closed state that works from the keyboard, and its name is the words the line draws at its width, up to the "…" where it is cut, and ", Failed" when it failed; never the words the cut hides.
Open, it shows in the fixed-width face, as plain text, in this order:

1. What went in: the command, the path or the input, whole.
2. The input's other fields, one to a line as `<name>: <value>`: the lines a read asked for, an edit's `replace_all`, a shell's time limit.
   The search reads the whole input, so a hit in any field has to be there to see.
   None adds nothing.
3. For an edit whose input holds both, its old lines, each after "−", then its new lines, each after "+", in the danger and success colours.
   An edit that holds only its new text (Cursor's) and a write show that text with no marks: the page doesn't know what was there before, and does not read the diff in Cursor's result, which is cut.
4. The first lines of its output, whether it passed or failed.
   Empty output adds nothing.
5. "<n> more bytes were not kept" when the cut left any, of its input and output together.

The line is read from the input by the tool's name and fields: a shell is `Bash`, `bash` or `shell` with `command`; `read`, `edit` and `write`, in any case, name a path as `file_path` or `path`; an edit holds `old_string` and `new_string`, or its new text as `streamContent` or `content`, as a write does.
UNVERIFIED: what Fiber names the text of its edits and writes; if it is none of these, they show as stored.
Input that was cut short, isn't JSON or has any other shape is shown as stored, under the tool's name, so nothing of it is lost.
A call the reader gets the name of alone is that name, with nothing to open.

A message and opened instructions are drawn exactly as a post on the board is, by the same code: Markdown, with links, and `#<n>`, `t-<n>` and the rest going where they go in a post of the run's ticket; HTML shows as text and no picture is loaded.
The same agents write the posts, so a run's messages need no stricter rule.
A command's input and output stay plain, because they are not Markdown.
A run whose events were deleted by age says so in place of its events.

While `ended_at` is `null` the page asks `after=<the last n it holds>` on each refresh and appends what comes, as the ticket page reads its current phase.
What was opened stays open.
When the end of the events was in view before the append it is in view after it; otherwise the reader's place does not move; the run's last events are no exception.
Opening or folding instructions, a command or a group leaves its line where it is.
A search hit in folded instructions or a folded command, in what went in or what came out, opens it, and the group it is in, scrolls to its line and marks it.
Once `ended_at` is set the page stops asking.
There is no Refresh control.

### GET /api/sessions/search

Events whose text holds every word, newest first, in the runs the reader may read.
Fixture: `fixtures/sessions/search.json`.
`q`, the words, is required: 400 without it.
`limit` caps the hits, 50 by default.
No other parameter: the place and sender chips do not narrow session hits.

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

Until the panel's other kinds are built, the panel holds Sessions alone: "Search" in the left column, or Command-K (Control-K off the Mac), opens it in the list column, with the kind chip reading Sessions and no place or sender chip.
