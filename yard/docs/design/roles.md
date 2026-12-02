# Design: roles as charter, memory and activations

Status: proposal, 2026-12-02. Changes spec 4.7 ("three persistent role agents") for any role moved to this model. Items marked UNVERIFIED are claims nobody has checked. Choices for the owner are in "Open questions".

## The problem

A role today is one model session that runs for days.

| Fault | Cause |
|---|---|
| Rules drift | Each compaction paraphrases the role's rules |
| Operational lessons are lost | Compaction keeps what looks relevant now |
| The state file grows without bound | It is an append-only prose log, trimmed by hand |
| Orchestration state drifts | Live state is held as prose in the session, not in the store |
| An idle wake is expensive | After the cache lifetime, the whole context is written to the cache again |

State kept in the store with one writer does not drift. State kept as prose does. This design moves a role's durable state into `yardd` and makes each session short.

Rejected: keeping the long session with a structured state file. A file the session edits is still prose one writer cannot check.
Rejected: commitments as lesson text. `yardd` cannot fire a sentence.

## 1. What a role is

| Part | What it is | Who writes it | Where it lives |
|---|---|---|---|
| Charter | Stable text: what the role is responsible for and what it may decide | The owner | A file named by `[roles.<name>] charter` |
| Identity | The role's name in records and its token | Admin issues the token | `docs/design/identities.md`, unchanged |
| Memory | Commitments, decisions and lessons (section 2) | The role, through `yard` commands | The store |
| Activations | Short sessions `yardd` starts, one per subject (section 3) | `yardd` | The `activations` table; jobs through the worker |

Nothing else outlives an activation. A role keeps no state file.

### Config

One table per moved role. A role with no `[roles.<name>]` table, or with `activations = false`, is a long session as today.

| Key | Default | Meaning |
|---|---|---|
| `activations` | `true` | `yardd` starts activations for this role |
| `charter` | required | Path of the charter file, relative to `yard.toml` |
| `charter_max_bytes` | `12000` | Config load fails when the charter is larger |
| `model`, `effort` | required | Passed to `delegate`; the model picks the harness |
| `lessons_cap` | `25` | Live lessons at most |
| `commitments_cap` | `30` | Open commitments at most |
| `parks` | `[]` | Park reasons that start an activation for this role, such as `["round_limit", "spend.stopped", "no_progress", "pass_failed"]` |
| `wake_on` | `[]` | Standing triggers (section 2), owner-set, such as `["ticket:*:new"]` |
| `max_parallel` | `2` | Activations of this role running at once |
| `activation_max_minutes` | `30` | An activation running longer is stopped, end reason `timeout` |
| `max_tokens_per_day` | none | Past it, `yardd` starts no activation for the role and posts an alert to `owner` |
| `resume_within_secs` | `3300` | A reply resumes the earlier session only when it ended less than this ago; `0` never resumes |
| `review_every_hours` | `24` | The scheduled review (section 4); `0` turns it off |
| `brief_max_bytes` | `81920` | Hard cap on a brief (section 6) |
| `review_brief_max_bytes` | `131072` | Hard cap on a review brief |

The charter file sits with `yard.toml`, owned by `yard`, mode 0644. The role user can read it and cannot write it.

Rejected: the charter in the store, editable by the role. A role would rewrite its own rules.

## 2. Memory

### 2a. Commitments

A commitment is "when <trigger> then <text>". `yardd` watches for the trigger and fires the commitment.

Trigger forms. Each names something `yardd` already records.

| Trigger | Fires on |
|---|---|
| `ticket:<id>:closed` | `after_merge.done` on the ticket |
| `ticket:<id>:merged` | `merge.done` on the ticket |
| `ticket:<id>:parked` | The next `parked` on the ticket |
| `ticket:<id>:parked:<reason>` | The next `parked` with that reason |
| `ticket:*:new` | A new ticket (standing triggers in `wake_on` only) |
| `post:<kind>` | The next post of that kind addressed to the role or `all` |
| `post:<kind>:<ticket id>` | The same, about that ticket |
| `topic:<id>:closed` | The `closed` post of that topic (issue #66) |
| `at:<YYYY-MM-DDTHH:MMZ>` | That time, on the dispatcher's tick |
| `in:<n>m`, `in:<n>h`, `in:<n>d` | Stored as `at:` at add time |

Rules:
- A commitment fires once. A standing wake is config (`wake_on`), not a commitment, so a role cannot raise its own wake rate.
- A ticket or post trigger fires in the same transaction as the write that matches it. The match runs inside the store call that appends the event or the post, so no write is missed and none fires twice.
- `add` is refused when the trigger can no longer happen: the ticket is closed, the topic is closed, or the time is past. The error names the reason, so the role acts now instead.
- When a ticket closes, each open commitment with a trigger on that ticket other than `closed` fires anyway, with the line "ticket closed before <trigger>". Nothing is left waiting on a ticket that is gone.
- Firing writes a post of the new kind `due`, from `yardd` to the role, with the ticket, the commitment's id and text, the trigger and what matched it. Later (ticket R5), a fired commitment also starts an activation.
- A fired commitment stays `fired` until the role runs `done` or `drop`. One left `fired` for 24 hours counts as missed (section 9).

Table `commitments`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `C-<id>` |
| `role` | Owning role |
| `trigger` | The trigger as written, after `in:` is turned into `at:` |
| `ticket` | Ticket the trigger names, or NULL |
| `fire_at` | Ms, for `at:` triggers; NULL otherwise |
| `text` | What to do, at most 400 bytes |
| `state` | `open`, `fired`, `done`, `dropped` |
| `created_at`, `created_by` | Ms; the actor |
| `activation` | Activation that added it, or NULL |
| `fired_at`, `fired_post` | Ms; the `due` post |
| `closed_at`, `closed_by`, `closed_text` | Set by `done` or `drop` |

Commands:

| Command | Effect |
|---|---|
| `yard commitment add --role <r> --when <trigger> --then <text>` | Adds an open commitment. Refused at `commitments_cap` |
| `yard commitment list [--role <r>] [--state open\|fired\|all]` | Lists them, oldest first |
| `yard commitment done <id> [--text <s>]` | Marks it done |
| `yard commitment drop <id> --why <s>` | Marks it dropped |

`--role` is trusted text until identities enforcement is on, as `--by` is today. From then the role is the actor. Inside an activation the CLI sends `YARD_ACTIVATION`, and `yardd` takes the role from the activation.

### 2b. Decisions

Decisions stay where they are: decision posts on the board and the `decisions` table on tickets. No new storage. What changes is the guard in section 5.

### 2c. Lessons

A lesson is one short operational fact the role learned, such as "a `pass_failed` park after a `yardd` restart clears with `yard unpark`; do not file a ticket".

Table `lessons`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `L-<id>` |
| `role` | Owning role |
| `text` | At most 400 bytes, one paragraph |
| `created_at`, `created_by`, `activation` | Ms, actor, activation or NULL |
| `replaces` | The lesson this one replaced, or NULL |
| `retired_at`, `retired_by`, `retired_why` | Set when replaced or retired |

Rules:
- Live lessons per role never exceed `lessons_cap`. At the cap, `add` without `--replaces` is refused, and the error lists the live lessons.
- `--replaces <id>` retires that lesson in the same transaction. It is refused unless the lesson is live and the role's own, so two activations replacing one lesson cannot both succeed.
- Lessons are never edited. A change is a replacement, so the history shows each step.

Commands:

| Command | Effect |
|---|---|
| `yard lesson add --role <r> --text <s> [--replaces <id>]` | Adds a lesson |
| `yard lesson retire <id> --why <s>` | Retires one with no replacement |
| `yard lesson list [--role <r>] [--history]` | Live lessons by id; `--history` adds retired ones |

Rejected: evicting the oldest lesson automatically at the cap. The loss would be silent; naming the replaced lesson makes the trade a choice.
Rejected: retrieving lessons by similarity to the subject. The brief would differ per subject, breaking the cached prefix, and need an embedding dependency.

### What the owner sees

`GET /api/roles/{name}` gains three lists. The console's role sheet shows them; the owner changes them only by a note to the role.

| Field | Source |
|---|---|
| `lessons[]`: `id`, `text`, `created_at`, `replaces` | Live lessons |
| `lessons_changed_7d` | Lessons added or retired in 7 days |
| `commitments[]`: `id`, `trigger`, `text`, `state`, `fired_at` | Open and fired commitments |
| `activations[]` | Section 6 |

`due` posts show in the activity tab as kind `due`.

## 3. Activations

An activation is one session `yardd` starts for one subject.

| Subject kind | Starts when | Subject id | Ticket |
|---|---|---|---|
| `topic` | A topic is opened to the role, or a reply makes the role owe the next post (issue #66) | Root post id | The topic's ticket |
| `post` | An `alert` or `decision` post is addressed to the role (a decision to ratify) | Post id | The post's ticket |
| `park` | A ticket parks with a reason in the role's `parks` | The `parked` event's seq | The ticket |
| `due` | A commitment fires, or a `wake_on` trigger matches | Commitment id, or the matched record | The trigger's ticket |
| `review` | The scheduled review is due (section 4) | None | None |

### The brief

`yardd` assembles the brief from the store. It is the session's first prompt. Order and caps are in section 6.

1. `briefs/activation.md`: how an activation works, which commands it uses, and when to stop. Same for every role.
2. The charter.
3. The live lessons, by id.
4. The open commitments, by id.
5. The subject: a topic's posts in order; a post; a ticket's title, done-when list, last 40 events and park report; a fired commitment and what matched it.
6. Recent decisions that name the same ticket: the 10 newest decision posts and `decisions` rows.
7. The ask: what settles this subject.

### How an activation ends

The session ends when its process exits. The preamble tells it to stop once the subject is settled, or once it has posted and now waits on someone. On exit, `yardd` records the end reason from the store:

| End reason | When |
|---|---|
| `settled` | The topic is closed, the post answered or ratified, the ticket unparked or closed, the commitment done or dropped, the review report written |
| `waiting` | The subject is a topic and the other party owes the next post |
| `unsettled` | Neither |
| `timeout` | Stopped at `activation_max_minutes` |
| `failed` | The job failed (`delegate` status other than `DONE` or `DONE_WITH_CONCERNS`) |

An `unsettled`, `timeout` or `failed` activation is started once more, fresh, with the earlier activation's final text added to the subject. A second one in a row on the same subject posts an `alert` to `owner` and starts nothing more.

### Resume

A reply in a topic whose last activation ended `waiting` starts a new activation row with `resumes` set.
- When that earlier activation ended less than `resume_within_secs` ago and its job can be resumed, the job is `delegate resume <job> <prompt>` and the prompt is the posts since.
- Otherwise it is a fresh session with a full brief.

Reason: past the cache lifetime, a resumed session writes its whole context to the cache again, which is what the long session pays now. A fresh brief is capped; a resumed context is not.

### Only writes outlive an activation

What an activation learns survives only as: posts, decisions, commitments, lessons, and ticket actions (`unpark`, `answer`, `settle`, `ticket new`, `ticket close`). It has no file of its own. Its final text is kept as the job's `log` for the review to read; no brief includes it except an immediate restart.

Table `activations`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `A-<id>` |
| `role` | The role |
| `subject_kind`, `subject_id`, `ticket` | Section 3 |
| `resumes` | Activation this one resumed, or NULL |
| `state` | `queued`, `running`, `ended` |
| `end_reason` | As above |
| `key`, `handle` | The job runner's key (`activation:<role>:<id>`) and handle |
| `model`, `family` | As recorded on jobs |
| `brief_bytes`, `stable_bytes`, `stable_hash` | Brief size, size of the stable part, SHA-256 of the stable part |
| `seen_at` | Ms: the latest point the activation has read decisions to (section 5) |
| `queued_at`, `started_at`, `ended_at` | Ms |
| `tokens_in`, `cache_read`, `cache_write`, `tokens_out`, `wall_ms` | Section 6; NULL when the job record lacks them |
| `log` | Path of the final text |

Activations are not rows in `jobs`: `jobs.run_id` needs a run, and a run needs a ticket.

Commands:

| Command | Effect |
|---|---|
| `yard activation list [--role <r>] [--days <n>]` | Rows, newest first |
| `yard activation show <id>` | One row and its log path |
| `yard activation brief --role <r> --subject <kind>:<id>` | Prints the brief it would send, starting nothing |
| `yard activation start --role <r> --subject <kind>:<id>` | Starts one by hand (admin or owner) |
| `yard activation stop <id>` | Cancels its job; end reason `timeout` |
| `yard activation cost [--role <r>] [--days <n>]` | The per-day table of section 6 |
| `yard activation record --role <r> --day <YYYY-MM-DD> --in <n> --cache-read <n> --cache-write <n> --out <n> --wall-ms <n>` | Admin: records a long session's day as a row with `subject_kind = session`, for the comparison |

## 4. The scheduled review

Every `review_every_hours`, `yardd` starts one `review` activation per role. It replaces the cross-subject awareness a long session had.

It reads, for the period since the last review:

| Input | Cap |
|---|---|
| Each activation: subject, ticket, end reason, tokens, first 600 bytes of its final text | 60 rows |
| Posts sent by or to the role | 80 posts, 300 bytes each |
| Decisions it made, and decisions by concurrent activations of the role with no ticket (section 5) | All |
| Commitments added, fired, done, dropped, and fired but not done | All |
| Parks routed to it and how each ended | All |
| `misses` rows against its posts (section 9) | All |
| Live lessons with their age | All |
| The last review's report | 1 |

It may write:

| Write | Command |
|---|---|
| Add, replace or retire lessons | `yard lesson add`, `yard lesson retire` |
| Add or drop commitments | `yard commitment add`, `yard commitment drop` |
| One report addressed to the role itself, at most 2,000 bytes | `yard post --kind report --to <role>` |

It may not answer topics, decide, unpark or touch tickets. Once identities enforcement is on, a review activation's token carries scope `review-memory`, which permits only the commands above. Before that, the preamble says so and the review reads every write.

## 5. Two activations of one role at once

| Rule | How |
|---|---|
| One activation per subject | A subject with a `queued` or `running` activation gets no second one; a new post in it waits for the running one to end, then starts a resume |
| One activation per ticket | Activations of one role with the same `ticket` run one at a time, in `queued_at` order |
| At most `max_parallel` per role | Others wait as `queued` |
| Decisions read before deciding | Below |
| Lessons and commitments | Conditional writes: `--replaces` needs a live lesson; `done` and `drop` need state `open` or `fired` |

The decision guard. An activation's `seen_at` is set when its brief is built, and moved to now each time it runs `yard read --decisions [--ticket <id>]`. `yard post --kind decision`, `yard answer` and `yard settle` from an activation are refused when the same role recorded a decision on the same ticket after `seen_at`. The error lists those decisions. The activation reads them, which moves `seen_at`, and decides again. Reading is the acknowledgment; there is no flag to skip it.

Decisions with no ticket are not serialised. The review lists every pair made by activations of the role whose run times overlapped, so a conflict is found within one period.

Rejected: one activation per role at a time. One slow subject would block every other.
Rejected: leases on decisions. The `seen_at` check catches the same race with no lock to expire.

## 6. Cost

A long session that idles past the cache lifetime writes its whole context to the cache on the next wake. A fresh activation re-reads a brief. The brief is built so its first part is the same bytes every time, and so is read from the cache when another activation of the role ran within the cache lifetime.

UNVERIFIED: each harness's cache lifetime, and that it caches a prompt prefix across separate sessions of one account.

Brief layout and caps:

| Order | Part | Cap (bytes) | About (tokens) | Stable |
|---|---|---|---|---|
| 1 | `briefs/activation.md` | 6,000 | 1,500 | Yes |
| 2 | Charter | 12,000 (`charter_max_bytes`) | 3,000 | Yes |
| 3 | Lessons: 25 × 400 | 10,000 | 2,500 | Yes |
| 4 | Open commitments: 30 × 400 | 12,000 | 3,000 | No |
| 5 | Subject | 32,000 | 8,000 | No |
| 6 | Decisions: 10 × 400 | 4,000 | 1,000 | No |
| 7 | The ask | 1,000 | 250 | No |
| | Total | 77,000, within `brief_max_bytes` 81,920 | 19,250 | |

Rules for the stable part:
- Parts 1 to 3 hold no time, id of the activation, subject or count that changes between activations. Lessons render as `- L-<id>: <text>`, sorted by id.
- It changes only when the preamble, the charter or a lesson changes. `stable_hash` records each activation's, so the console shows how often it changed.
- A subject over its cap keeps its first post or event and its newest ones, and replaces the middle with "<n> posts left out; `yard read --topic <id>`".

Recorded per activation, from the job record: `tokens_in` (input not from the cache), `cache_read`, `cache_write`, `tokens_out`, `wall_ms`.

UNVERIFIED: that `delegate`'s job record carries cache read and write counts. If it does not, ticket R6 needs a `delegate` change first; until then those columns are NULL.

`GET /api/roles/{name}/activations?days=<n>` (default 7):

| Field | Meaning |
|---|---|
| `days[].day` | `YYYY-MM-DD` |
| `days[].activations` | Count, `session` rows excluded |
| `days[].tokens_in`, `cache_read`, `cache_write`, `tokens_out` | Sums |
| `days[].wall_ms` | Sum |
| `days[].session` | The recorded long-session row for that day, same fields, or `null` |
| `rows[]` | Each activation: `id`, `subject`, `ticket`, `end_reason`, `resumed` (bool), `started_at`, the five usage fields, `stable_hash` (first 8 hex) |

## 7. How an activation runs

- A new job kind `activation`, through the job runner and worker of `worker.md`. `prepare` builds the `Order`: `prompt` is the brief, `model` and `effort` from `[roles.<name>]`. `launch`, `find`, `result` and `cancel` are unchanged.
- It runs on the control host: the order goes to the worker of `[service] host`. It never runs on a lane host.
- It runs under the role's identity. At start, `yardd` issues a token with identity `<role>` and `activation_id` set; it is valid only while that activation is `running`, as a lane token is valid only while its claim lives. The job gets it as `YARD_TOKEN`, with `YARD_ACTIVATION=<id>`. `tokens` gains the column `activation_id`.
- It runs as the role's Unix user, in a runner unit for roles (`deploy/systemd/yard-role-runner.service`), beside the lane and review runners of the identities design. Until that unit exists, it runs where jobs run today.
- Jobs outlive a `yardd` restart (worker.md section 5), so an activation that rebuilds and restarts `yardd` is found again by key and its end is recorded.
- Which harness runs it is set by `model`, through `delegate`. Harness internals are out of scope.
- An activation holds no build slot. It counts against `max_parallel` and `max_tokens_per_day` only.

## 8. What stays a long session

| Case | Why |
|---|---|
| The owner opens a live chat with a role | It is outside yard. If it runs as the role's user, its writes carry the role's name and no activation |
| A role with no `[roles.<name>]` table or `activations = false` | Not moved yet |
| Lane agents | Already started per park by the conductor; unchanged |
| Work that needs a watcher across hours with no event to wake on | Not covered. Express it as a commitment with a trigger or a time |

## 9. Experiment

The first role moved is the build coordinator: the session that today files yard's tickets, answers parked questions, reads diffs and rebuilds `yardd`. Its role name is `coordinator` (Open question 1).

Steps:
1. R1 and R2 land. The long session uses commitments and lessons for 7 days. Each day's usage is recorded with `yard activation record`. Misses are marked with `yard miss`.
2. R3 to R6 land. The coordinator moves to activations for 7 days. The long session is stopped.
3. R7 and R8 land during or after the week, as needed.
4. Compare the two weeks.

`yard miss <post-id> --kind context|commitment --why <s>` (owner, admin or another role) adds a row to table `misses` (`id`, `post_id`, `kind`, `by`, `why`, `at`). It works on any post, so both weeks are marked the same way.

Measures:

| Measure | Source | Keeps the model when |
|---|---|---|
| Tokens per day by class, and quota share per day | `yard activation cost`; quota reading | Price-weighted total at most the long session's |
| Questions answered wrongly for lack of context | `misses` with kind `context` | At most the long session's count |
| Commitments missed | `misses` with kind `commitment`, plus commitments `fired` more than 24 hours without `done` or `drop` | At most the long session's count |
| Lessons count and churn | Live lessons each day; added plus retired per week | Count below the cap on most days; churn falls in the second half of the week |
| Unsettled activations | `end_reason` | Under 10% of activations |
| Time from a post to the role's reply | Posts | Not more than double the long session's median |
| Stable-prefix changes | Distinct `stable_hash` per day | Few per day |

## Open questions

1. The build coordinator's role name and identity.
   - A: `coordinator`, a fourth role in yard config with its own token. B: reuse `switchyard`.
   - Recommendation: A. Reusing a name mixes two roles' records in the comparison.
2. Resume policy.
   - A: resume only within `resume_within_secs` (default 3300, under a 1-hour cache). B: always resume. C: never resume.
   - Recommendation: A. B pays a full cache write on late replies; C re-reads a brief on quick back-and-forth.
3. A subject left unsettled.
   - A: one fresh restart, then an alert to the owner. B: alert at once. C: leave it for the review.
   - Recommendation: A. B alerts on a harness hiccup; C leaves a parked ticket a day.
4. Standing wakes, such as "every new ticket".
   - A: owner-set `wake_on` in config. B: commitments a role may mark repeating.
   - Recommendation: A. A role setting its own wakes sets its own spend.
5. Who marks misses.
   - A: `yard miss` by the owner, admin or another role; a console write later. B: the role reports its own in the review.
   - Recommendation: A. A role does not see what it lacked.
6. Lesson cap.
   - A: 25. B: 50. C: 10.
   - Recommendation: A: 2,500 tokens of stable brief, and the cap bites early enough to show churn in a week.
7. Review cadence.
   - A: every 24 hours. B: every 12 hours. C: weekly.
   - Recommendation: A, then tune on churn and missed commitments.
8. Who may change lessons.
   - A: the role only; the owner asks by note. B: a console button to retire a lesson.
   - Recommendation: A. Spec 4.8 keeps the buttons a fixed set.
9. Experiment length.
   - A: 7 days each side. B: 14 days each side.
   - Recommendation: A, extended to B if the counts of misses are under 3 on both sides.

## Tickets

Build order.

### R1. Commitments with ticket triggers post to the board

Done when:
- [ ] A migration adds `commitments` (columns as in section 2a) and the post kind `due` (rebuilding the `posts` kind check after the topics migration of issue #66; contracts.md lists `due`).
- [ ] `yard commitment add|list|done|drop` exist with the flags in section 2a; `add` takes `--role` as trusted text; `done` and `drop` need state `open` or `fired`.
- [ ] Triggers `ticket:<id>:closed`, `ticket:<id>:merged`, `ticket:<id>:parked` and `ticket:<id>:parked:<reason>` are parsed; any other form is refused with the list of forms.
- [ ] A matching event fires the commitment in the store call that appends the event: state `fired`, `fired_at`, and a `due` post from `yardd` to the role with the ticket, `C-<id>`, the text, the trigger and the event name.
- [ ] `add` on a closed ticket is refused; `add` beyond `commitments_cap` (config, default 30) is refused; text over 400 bytes is refused.
- [ ] Closing a ticket fires every open commitment on it with the line "ticket closed before <trigger>".
- [ ] Tests: each trigger fires once on the matching event and not on others; two commitments on one event both fire; the close rule; `yard wait --for <role>` returns the `due` post; a refused add writes nothing.

Depends on: nothing, and issue #66 for the migration order.

### R2. Lessons, misses and the role sheet

Done when:
- [ ] A migration adds `lessons` and `misses` (columns as in sections 2c and 9).
- [ ] `yard lesson add|retire|list` and `yard miss` exist with the flags above; the cap rule and the conditional `--replaces` hold, with a test of two concurrent replaces of one lesson.
- [ ] `[roles.<name>]` config exists with `lessons_cap` and `commitments_cap`; unknown keys are a config error.
- [ ] `GET /api/roles/{name}` returns `lessons`, `lessons_changed_7d` and `commitments`; the fixtures and `console/check.sh` are updated.

Depends on: R1 (commitments in the sheet).

### R3. Post, topic and time triggers

Done when:
- [ ] Triggers `post:<kind>`, `post:<kind>:<ticket>`, `topic:<id>:closed`, `at:` and `in:` are parsed; `in:` is stored as `at:`.
- [ ] Post and topic triggers fire in the store call that writes the post; time triggers fire on the dispatcher's tick, each once, with a test using the fake clock.
- [ ] `add` with a past time or on a closed topic is refused.

Depends on: R1, issue #66.

### R4. Brief assembly

Done when:
- [ ] `[roles.<name>]` gains `charter`, `charter_max_bytes`, `model`, `effort`, `brief_max_bytes`; a charter over its cap fails config load.
- [ ] `briefs/activation.md` exists.
- [ ] `yard activation brief --role <r> --subject <kind>:<id>` prints the brief in the order and caps of section 6, for subject kinds `topic`, `post`, `park` and `due`, with the middle-elision rule.
- [ ] Test: briefs for two different subjects of one role share their first `stable_bytes` bytes exactly, and differ after; adding a commitment does not change the stable part; adding a lesson does.
- [ ] Test: no brief exceeds `brief_max_bytes` with every part at its cap.

Depends on: R1, R2.

### R5. Activations start and end

Done when:
- [ ] A migration adds `activations` (columns as in section 3) and `tokens.activation_id` when the identities tokens table exists.
- [ ] `yardd` queues an activation for each subject event in section 3's table for a role with `activations = true`, and starts it as job kind `activation` on `[service] host` through the job runner, with `YARD_ACTIVATION` set.
- [ ] The rules of section 5 hold: one per subject, one per ticket, `max_parallel`; a test shows two parks on one ticket run in turn and two tickets run together.
- [ ] End reasons are recorded from the store at job end; one restart after `unsettled`, `timeout` or `failed`, then an alert to `owner`.
- [ ] `activation_max_minutes` and `max_tokens_per_day` hold, with tests on the fake runner and clock.
- [ ] `yard activation list|show|start|stop` exist.
- [ ] A fired commitment now also starts a `due` activation.
- [ ] An end-to-end test on fakes: a topic opened to the role starts an activation whose fake job replies and closes it; the row ends `settled`.

Depends on: R4, R3, worker W1.

### R6. Usage per activation and the cost table

Done when:
- [ ] `tokens_in`, `cache_read`, `cache_write`, `tokens_out` and `wall_ms` are filled from the job record at end; NULL when the record lacks a field. If `delegate` does not record cache counts, the `delegate` change lands first.
- [ ] `yard activation cost` and `yard activation record` exist.
- [ ] `GET /api/roles/{name}/activations` returns section 6's table, with a fixture and the role sheet showing it.

Depends on: R5.

### R7. Resume and the decision guard

Done when:
- [ ] A reply in a topic whose last activation ended `waiting` within `resume_within_secs` resumes through `delegate resume` with the posts since; otherwise a fresh activation; `resumes` is set either way.
- [ ] `seen_at` is set at brief time and moved by `yard read --decisions`; `yard post --kind decision`, `yard answer` and `yard settle` from an activation are refused when the role recorded a decision on the same ticket after `seen_at`, listing them.
- [ ] Tests: resume inside and outside the window; the refused decision succeeds after the read.

Depends on: R5.

### R8. The scheduled review

Done when:
- [ ] Every `review_every_hours`, `yardd` starts one `review` activation per moved role, with the inputs and caps of section 4 under `review_brief_max_bytes`.
- [ ] The review brief lists overlapping no-ticket decisions of the role.
- [ ] Under identities enforcement, the review's token has scope `review-memory` and any other command is refused; a test shows `unpark` refused.
- [ ] Its report post is the next review's input.

Depends on: R5, R2.
