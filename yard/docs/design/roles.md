# Design: roles as charter, memory and activations

Status: proposal, 2026-12-02; amended 2026-12-03 with decision reach (issue #150). Changes spec 4.7 ("three persistent role agents") for any role moved to this model. Items marked UNVERIFIED are claims nobody has checked. Choices for the owner are in "Open questions".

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

## Evidence

Measured from the transcripts of four long role sessions, one week or less each. The classifier that sorted tool calls errs on about 10 to 16% of them.

| | Scheduling role | Triage and design role | Tooling role | Build coordinator |
|---|---|---|---|---|
| Window | 7 days | 2 days | 5.5 days | 23 hours |
| Turns or wakes | 14,215 turns | 572 wakes | 773 wakes | 829 turns |
| Tool calls | 11,924 | 2,996 | 3,977 | 715 |
| Compactions | 145 (every ~70 min) | 32 (every 18 wakes) | 39 (every 20 wakes) | 5 |
| Context re-read per turn | ~116k tokens | ~167k before compaction | ~167k before compaction | ~150k |
| Cache-read tokens | 1,649M | 351M | 478M | 124M |
| Calls a service could make with no model | ~55% (polling 34%, journal 11%, dispatch, git) | ~14%, plus 15% state logging | ~27% | ~57% (polling 24%, launch 19%, mechanical 14%) |
| Subjects per day | not measured | 58 to 83 | 18 to 66 | 39 to 59 |
| Median run on one subject | n/a | 1 wake | 1 wake | 3 turns |
| Subjects resumed after other work | n/a | 46% | 50% | 45% |

| Finding | What it means for this design |
|---|---|
| Cost follows the number of turns: every turn re-reads the whole context | Fewer turns and a smaller context per turn both cut cost. A brief of at most about 20k tokens is a sixth to an eighth of the measured context (section 6) |
| 14% to 57% of tool calls need no model | `yardd` takes them over (section "What yardd absorbs from a role") |
| The scheduling role causes 48% and 38% of the other two roles' wakes, mostly forwards and status relays | Forwards become topics a lane and a role share; status relays stop (section 3, "What an activation posts") |
| A subject runs for a median of 1 wake or 3 turns | Most activations are short; the brief, not the work, is most of an activation's tokens |
| About half of all subjects come back after other work, hours later | A returning subject is the main case, and it arrives past the cache lifetime (section 3, "A returning subject") |
| Rules in a state file were broken after compactions: one guard refusal recurred in 26 of 39 compaction periods; the state was re-read after 12 of 39 | Standing rules go in the charter, which opens every brief (section 1) |
| Lessons re-learned after compaction were shell quirks, a tool's guard, a model name and command forms; one 300-character polling command was retyped 9 times | Lessons have a kind for command forms and tool quirks (section 2c) |
| An append-only state log grows about 115 lines a day | No state file. Lessons are scoped: a brief carries the `always` set and the lessons that match its subject, each under a byte budget (section 2c) |
| The build coordinator sent 171 unprompted status messages in 23 hours; about 40% only restated state a dashboard shows, about 75% were mostly state | A role does not post status (section 3, "What an activation posts") |
| The owner asked 5 times in the window, across two roles, for a recap of a question they missed | Questions live on the board and the console's needs-you list, not in a session's scrollback |

## What yardd absorbs from a role

| Work a role does today | Share of calls (from Evidence) | What replaces it | State of that feature |
|---|---|---|---|
| Polling and status reads: PR checks, job state, waiting for a reply | 24% to 34% | The conductor drives each ticket and reads GitHub at step boundaries; `yard wait` sleeps until a post or event | Conductor exists; board and `yard wait` exist |
| Journalling: appending to a state log, logging state | 11% to 15% | The event log and posts are the record; commitments and lessons are the memory (section 2) | Event log and posts exist; commitments and lessons new in this document |
| Forwarding a lane's question to another role | Most of the scheduling role's wakes of others | A topic opened to the role that owes the answer starts its activation (section 3) | Topics designed (issue #66); activations new in this document |
| Dispatch and launch of lanes and jobs | 19% of the build coordinator's calls | The dispatcher starts conductors; the conductor starts jobs through the job runner | Exists |
| Mechanical git steps: merge main, rebuild, recheck, push | 14% of the build coordinator's calls | The conductor's steps, with one mechanical try at a merge conflict | Exists |
| Remembering to come back to something | Part of polling | Commitments fire on a ticket, post, topic or time trigger (section 2a) | New in this document |
| Status messages that restate state | 171 in 23 hours from the build coordinator | The console's needs-you list, ticket and role sheets, and activity tab | Console slice 1 exists; the API is designed (`console-api.md`) |

## 1. What a role is

| Part | What it is | Who writes it | Where it lives |
|---|---|---|---|
| Charter | Stable text: what the role is responsible for and what it may decide | The owner | A file named by `[roles.<name>] charter` |
| Identity | The role's name in records and its token | Admin issues the token | `docs/design/identities.md`, unchanged |
| Memory | Commitments, decisions and lessons (section 2) | The role, through `yard` commands | The store |
| Activations | Short sessions `yardd` starts, one per subject (section 3) | `yardd` | The `activations` table; jobs through the worker |

Nothing else outlives an activation but the role's journal and the harness's own log of each session (section 10). A role keeps no state file.

### Standing rules live in the charter

A rule the role must follow every time, such as a guard it must not trip or a kind of decision it may not make, goes in the charter's section `## Standing rules`. The charter is part 2 of every brief, so every activation reads it at its start. Nothing is read once and then paraphrased.

A lesson is a fact, not a rule. When the self-improvement run (section 4) sees one refusal or mistake recur across activations, it proposes the charter edit as a topic with the exact text change. A role never edits its own charter.

Who may change a charter is split. The section `## May decide`, which says what the role decides alone, with another role, or never, is changed only by the owner. Every other part changes by a team decision: one role proposes the exact diff, which may be the role whose charter it is, and a different role ratifies it and applies it. The ratifier is never the proposer and never the role whose charter it is. What is kept for the owner and how the roles decide as a team are the same for every role, so they are not in a charter at all. They are in one authority file, named by `[roles] authority`, which sits with `yard.toml` like a charter, is read-only to every role, and is changed only by the owner. It also holds the form a question to the owner takes. Every brief carries it whole, before the charter; config load fails when it is missing or over `authority_max_bytes` (default 6000), and that budget counts in the brief's sum. A charter does not restate it: the ratifier of a charter edit rejects a diff that does, and where the two disagree the authority file wins, which the preamble says.

`yard role charter apply <role> --decision <id>` applies a ratified diff. `yardd` writes the file; it refuses when the decision is not ratified, when the ratifier is the proposer or the charter's own role, when the caller is not the ratifier, when the diff does not apply cleanly, when the result is over `charter_max_bytes`, and when the diff touches `## May decide` (that part the owner changes, by editing the file or from the console). Each apply appends `charter.changed` {`role`, `by`, `decision`, `bytes`} and the old text is kept in the event.

A rule about a repo's code, not about the role's own conduct, is a `repo` decision (section 2b). It belongs in the repo's documents, which lanes and reviewers read too, not in one role's charter.

### Areas

Each role has an area, and the authority file names them. Who ratifies a major decision (section 2b) follows from the area it touches.

| Role | Area |
|---|---|
| flywheel | Process and the health of the factory it operates: the order tickets run in (a ticket's priority, holds and host marks, and the hosts' caps) and what is stuck; a ticket that is not converging (past its round cap, parked too long, failing again, too big); the ruling at a merge park; the pipeline's rules, short of loosening a guard; the briefs lanes and reviewers get; which model does which job, and quota; the base branch and CI, including marking the fix for a red base branch and holding a ticket that should not start on one (order.md section 4); the factory's figures; the stand-up (section 4) |
| surveyor | What is built and how it is designed: design documents and the repo's docs; what a ticket asks for, its labels and its triage; rulings on what a document requires and on its gaps |
| switchyard | The tools and the machines. It also runs the lanes of its own repos by its own rules |

An area is stated in yard's terms. `yardd` fills a free lane, merges a ticket whose merge rule holds, holds merges onto a red base branch, and ends a ticket's claim at its merge or close, so none of these is a role's duty. Rejected: carrying over the earlier tools' duties of filling each slot by hand, retiring a lane, and stopping launches while the base branch is red; the first two are `yardd`'s work, and order.md section 4 rejects the third.

The line between flywheel and surveyor: a fix that changes how work moves is flywheel's, and a fix that changes what the work is, is surveyor's. When one stalled ticket needs both, flywheel decides and tags surveyor for the design part. Four cases the line alone leaves open:

- What runs next. `yardd` starts tickets from the ready list in order.md's order. Flywheel changes that order, by a priority, a hold or a host mark, without asking surveyor. It tags surveyor only when the change turns on what a ticket asks for, such as whether a ticket is done or whether two tickets overlap in design.
- A split. Flywheel may split a ticket by file. A split that moves part of a document's requirement to a later ticket is surveyor's.
- A finding out of scope. Flywheel may close a finding as out of scope when the ticket's body or an earlier ruling already puts it elsewhere, naming that ruling. A scope call no ruling has made is surveyor's.
- A brief and a document. A brief points at a document's section, or quotes it word for word with its path. It never paraphrases. Flywheel adds, drops or re-points such a line alone. A change to what the line requires is a change to the document, made there as a `repo` decision or a document change, never in the brief. Rejected: letting a brief restate a document with surveyor's ratification; the restated line goes stale when the document changes, and a brief could loosen a document unseen.

Who may push a change to a CI workflow is not an area: it is the grant of identities.md section 5.

Two roles operate lanes: flywheel for the product's repos and switchyard for the factory's own. They are not merged under one operator. Each has its own queue and its own pipeline rules, and neither schedules the other's work. Rejected: one operator for every repo. The role that builds the factory must be able to repair it when the operator's process is what broke, and no lane or quota contention between the two has cost work. What they share is model quota, which `yard activation cost` reports per role, and the GitHub API budget, which it reports as the budget left for each App at `yardd`'s last call. Where they meet is a deploy: a change to the tools reaching work in flight has cost a duplicate lane run. Two things answer that. A job keeps the tools it started with (worker.md), and a change to the factory that alters another role's running work is a major decision (section 2b).

Rejected: rules as lessons. A role can retire its own lessons, and a lesson row has no weight over the others.

### Config

One table per moved role. A role with no `[roles.<name>]` table, or with `activations = false`, is a long session as today.

| Key | Default | Meaning |
|---|---|---|
| `activations` | `true` | `yardd` starts activations for this role |
| `charter` | required | Path of the charter file, relative to `yard.toml` |
| `charter_max_bytes` | `12000` | Config load fails when the charter, with the 14 bytes of its heading and blank lines, is larger |
| `model` | required | A step in the `[models]` form (models.md section 1): one table, a list, or a table of tiers. The entry picked from it gives the model and its effort, which go to the harness; the model picks the harness through `[harness.<name>]` |
| `lessons_always_max_bytes` | `8000` | Budget for the rendered `always` lessons, the brief's part 3. Adding an `always` lesson past it is refused |
| `lessons_matched_max_bytes` | `8000` | Budget for the rendered matched lessons, part 5 |
| `commitments_cap` | `30` | Open commitments at most |
| `commitments_max_bytes` | `8000` | Budget for the rendered commitments, part 4 |
| `subject_max_bytes` | `28000` | Budget for the subject, part 6; at least 8192 for the triage role, whose triage brief keeps `briefs/triage.md` whole and a line for every role, each charter cut to fit (console-api.md ticket 16) |
| `decisions_max_bytes` | `6000` | Budget for decisions, part 7: same-ticket decisions, those on joined tickets, then live `repo` decisions (section 2b) |
| `factory_max_bytes` | `4000` | Budget for the factory's state, part 8 |
| `parks` | `[]` | Park reasons this role takes and that start an activation for it, such as `["round_limit", "spend.stopped", "no_progress", "pass_failed"]`. A reason on no role's list takes the default taker of parks.md section 2; two roles listing one reason fail config load |
| `wake_on` | `[]` | Standing triggers (section 2) set in config, such as `["ticket:*:new"]`. A role adds its own with a repeating commitment |
| `max_parallel` | `2` | Activations of this role running at once |
| `activation_max_minutes` | `30` | An activation running longer is stopped, end reason `timeout` |
| `max_tokens_per_day` | none | Past it, `yardd` starts no activation for the role and posts an alert to the role `[alerts] token_cap` names (console-api.md Amendment 15 says when the owner gets it). Required before the role may hold a repeating commitment |
| `compact_window_tokens` | `150000` | The context size at which the harness compacts a session of this role (section 10) |
| `compaction_hooks` | `true` | Whether the role's harness runs the two compaction hooks of section 10. `false` applies the rule there for a harness that cannot |
| `restore_posts_max_bytes` | `12000` | Budget for the newest posts of the session's subject put back after a compaction (section 10) |
| `headlines_max_bytes` | `3000` | Budget for headlines of what the role's other sessions wrote (section 10) |
| `journal_max_bytes` | `4000` | Budget for the role's newest journal lines in a brief (section 10) |
| `journal_session_max_bytes` | `2000` | Budget for the journal lines written on the brief's own session (section 10) |
| `improve_every_hours` | `24` | The self-improvement run (section 4); `0` turns it off |
| `brief_max_bytes` | `98304` | Hard cap on a brief (section 6) |
| `improve_brief_max_bytes` | `147456` | Hard cap on a self-improvement run's brief (section 4) |

Config load also fails when a role name is over 64 bytes or a repo's `owner/name` over 140, because a left-out line names its role or repo and must fit the 512 bytes. Config load fails when a variable part's budget (parts 3 to 8, except the fixed ones) is under 512 bytes, which a heading and its left-out lines need, or when the part budgets of section 6 sum to more than `brief_max_bytes`, or the input budgets of section 4 sum to more than `improve_brief_max_bytes`. Each error names the budgets and their sum. Rendering also cuts each part to its budget (section 6), so no stored content can push a brief past its cap.

The charter file sits with `yard.toml`, owned by `yard`, mode 0644. The role user can read it and cannot write it.

Rejected: the charter in the store, editable by the role. A role would rewrite its own rules. Rejected: the team's rules in a brief in the repo, which the team could change by merging a pull request. Rejected: every charter edit waiting for the owner. Most edits are a standing rule learned from a repeated mistake, and a second role's reading is the check that matters; what a role may decide is the part that stays with the owner.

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
| `ticket:*:new` | A new ticket (repeating commitments and `wake_on` only) |
| `post:<kind>` | The next post of that kind addressed to the role or `all` |
| `post:<kind>:<ticket id>` | The same, about that ticket |
| `topic:<id>:closed` | The `closed` post of that topic (issue #66) |
| `at:<YYYY-MM-DDTHH:MMZ>` | That time, on the dispatcher's tick |
| `in:<n>m`, `in:<n>h`, `in:<n>d` | Stored as `at:` at add time |
| `every:<n>h`, `every:<n>d` | Each `n` hours or days from add time (repeating commitments only); at least 1 hour |

Rules:
- A commitment fires once, unless it was added with `--repeat`. A repeating commitment is a standing wake the role sets for itself: it takes a trigger with `*` for the ticket (`ticket:*:new`, `ticket:*:parked:<reason>`), `post:<kind>` or `every:`, fires each time the trigger matches, and stays open until the role runs `drop`. `yard commitment add --repeat` refuses any other trigger, and its error lists the allowed forms: a trigger that can match once would leave a commitment open for ever. `yard commitment done` on a repeating commitment is refused, and its error says to end it with `yard commitment drop` and a reason (D-171-1). `post:due` is refused as a repeating trigger, and no post `yardd` writes when a commitment fires is matched against commitments, so a fire cannot fire another. A fire leaves the commitment `open`, not `fired`, so the 24-hour missed rule below does not apply to it. Four limits hold a role's wake rate:
  - `yard commitment add --repeat` is refused for a role with no `max_tokens_per_day`. The owner sets that number; it caps what the role's wakes can spend.
  - `every:` is at least one hour, so a role cannot rebuild a polling loop (Evidence: 34% of the scheduling role's calls were polls).
  - A role holds at most 10 repeating commitments. The eleventh `add` is refused, naming them.
  - Each one shows on the role sheet with its fire count and tokens, and the self-improvement run sees the same with the count of fires that ended with no write (section 4), and drops the ones that do nothing.
- Rejected: standing wakes in config only. It kept the wake rate with the owner, but the daily budget already caps the spend, and a role that cannot schedule itself waits on the owner for each change.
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
| `repeat` | 1 when added with `--repeat`, else 0. A repeating commitment stays `open` through its fires |
| `fires` | How many times it has fired |
| `created_at`, `created_by` | Ms; the actor |
| `activation` | Activation that added it, or NULL |
| `fired_at`, `fired_post` | Ms; the `due` post |
| `closed_at`, `closed_by`, `closed_text` | Set by `done` or `drop` |

Commands:

| Command | Effect |
|---|---|
| `yard commitment add --role <r> --when <trigger> --then <text> [--repeat]` | Adds an open commitment. Refused at `commitments_cap`. With `--repeat` it fires on every match and is stored with `repeat` 1, under the limits above |
| `yard commitment list [--role <r>] [--state open\|fired\|all]` | Lists them, oldest first |
| `yard commitment done <id> [--text <s>]` | Marks it done. Refused on a repeating commitment, whose end is `drop` |
| `yard commitment drop <id> --why <s>` | Marks it dropped |

`--role` is trusted text until identities enforcement is on, as `--by` is today. From then the role is the actor. Inside an activation the CLI sends `YARD_ACTIVATION`, and `yardd` takes the role from the activation.

### 2b. Decisions

Decisions stay where they are: decision posts on the board and the `decisions` table on tickets. Two things change: a decision post has a reach, below, and the guard of section 5.

A ruling on one ticket, such as "this crate may not depend on that one", is often a rule every later ticket in the repo must follow. A long session kept it in context until a compaction dropped it. An activation on another ticket, at the same time or a day later, never has it. In the sources, the longest reviews were ones where a ruling stayed in a conversation and never reached a ticket or a document.

| Reach | Means | Who sees it later |
|---|---|---|
| `ticket` (default) | It settles only this ticket | Activations on the same ticket, brief part 7 |
| `repo` | A rule other tickets in the repo must follow | Everyone who reads the repo's document, once the change to it merges. Until then, every activation whose subject is in the repo, brief part 7 (section 3) |

A `repo` decision is not finished until its document says it. The document is the lasting record: lanes, reviewers and later activations read documents, not old decisions.

`yard post --kind decision --to <r> [--ticket <id>] [--reach ticket|repo] [--repo <owner/name>] [--doc <path>] [--doc-ticket <id>] [--replaces <post>]`:
- `--reach repo` requires `--doc`: the document the rule belongs in, as a path from the repo root, such as `docs/contracts.md`. An absolute path or one containing `..` is refused. `--doc` and `--doc-ticket` are refused on a `ticket` decision.
- The repo is `--repo`, or else the ticket's repo. The post is refused when there is neither, when the two differ, or when the repo is not configured.
- The document change. `--doc-ticket <id>` names the open ticket in that repo whose PR makes the change; the subject's own ticket qualifies when its PR edits the document. Without it, `yardd` files a ticket in the repo in the same transaction as the post: title "Record decision P-<id> in <doc>", body the decision's text and the document, done-when "`<doc>` states the rule of P-<id>". A ticket that is closed, or in another repo, is refused.
- `--replaces <post>` names an earlier live `repo` decision in the same repo that this one supersedes, such as one whose document ticket closed unmerged. It is refused unless that decision is live. On a `ticket` decision it names an earlier `ticket` decision on the same ticket: a reading that was corrected, or a note that was wrong. Once the new one stands (at once for a minor decision, at ratification for a major one), the replaced one is left out of every later brief, the lanes' Amendments included, so nobody reads both and has to work out which stands.
- Only a role, the owner or admin may post a decision. A lane's own decision would reach its ticket's later lanes as an amendment, and `--replaces` could remove a role's, as a lane's unpark note is refused for the same reason. A lane asks through its job's result.
- `yard answer` and `yard settle` record `ticket` decisions only. A ruling given there that binds other tickets is followed by a `repo` decision post.

Columns added to `posts`. All are NULL on posts of other kinds, and `reach` NULL on a decision from before the migration reads as `ticket`:

| Column | Meaning |
|---|---|
| `reach` | `ticket` or `repo`; set on every new decision post |
| `repo` | `owner/name`; `repo` decisions only |
| `doc` | The document's path; `repo` decisions only |
| `doc_ticket` | The ticket whose PR changes the document, filed or named; `repo` decisions only |
| `replaces` | The decision this one supersedes, or NULL |

A `repo` decision's state is derived from the store, not stored:

| State | When | Live |
|---|---|---|
| `pending` | Its `doc_ticket` has no `merge.done` and is not closed | Yes |
| `lapsed` | Its `doc_ticket` closed with no `merge.done` | Yes |
| `recorded` | Its `doc_ticket` has `merge.done` | No: the document carries it |
| `replaced` | A later decision that stands names it in `replaces`: a minor one, or a major one once ratified | No |

A live decision is in brief part 7 of every activation on the repo (section 3), on the role sheet (below, "What the owner sees") and in the self-improvement run's inputs (section 4). A `lapsed` decision stays live: its rule is in no document yet, so dropping it would lose it. It leaves only when a new decision replaces it with a new document ticket.

Rejected: keeping `repo` decisions in every brief for good. Part 7 would grow with the repo's history, and lanes and reviewers, who get no role brief, would still not see them. Merging the document change ends a decision's time in the brief.

### Minor and major decisions

Not every decision needs a second role.

| | Minor | Major |
|---|---|---|
| What | Inside the deciding role's own area, on one ticket, and another decision can undo it | Any of: reach `repo`; a change to a pipeline rule; a charter edit; a change to the factory that alters another role's running work; anything that cannot be cheaply undone. A repair that restores what a document already says is minor, even to the factory: it ships, and is then posted with the line it restores |
| Who | One role. It stands from the moment it is recorded | One role decides and another ratifies. It takes effect when ratified |
| Example | One more review round for a ticket | A higher round cap for every ticket of a repo |

`yard post --kind decision` gains `--major`. `yardd` sets it itself on a decision with `--reach repo` and on one whose body is a charter diff, and a role sets it for the other kinds, which `yardd` cannot recognise. A major decision is addressed with `--to` to the ratifier: the role whose area it touches. When it touches only the decider's own, that is flywheel for surveyor's, and surveyor for flywheel's and switchyard's. A charter edit goes to the role that is neither its proposer nor the charter's own (section 1), or by the same default when the proposer is the charter's role. This is the one case where the affected role is not the ratifier: section 1 keeps a role from ratifying a change to its own charter, and it may object like any other role. Only the addressed role's `RATIFIED` counts; any role may object.

- Ratifying is a reply to the decision whose first line is exactly `RATIFIED <id>`, and objecting is one whose first line is exactly `OBJECTION <id>`, with the reason below. There is no command for either. A bare `RATIFIED <id>` is accepted; a condition goes on the lines below it and is counted (section 9). A role never ratifies its own decision, and a lane never ratifies.
- A decision's first line is `Read at <12-hex sha>.`, naming the commit the role read: the branch's head for a ticket's code, the base branch's for a document. `Read at: none.` when it read no code.
- Until it is ratified, a major decision is shown in brief part 7 under "awaiting <role>" and is not in a lane's Amendments. An objection leaves it out of both until the decider replaces it. A decision it names in `--replaces` stays live until the new one is ratified. A minor decision is in part 7 and the Amendments from the moment it is recorded.
- It is a post addressed to the ratifier, so it starts an activation for that role and the role owes a reply, as with a question.
- What the ratifier of a factory change checks: what a job started before the change and a job started after it will each see, and which briefs or lessons must change first.
- Any role may object to a minor decision at any time. The decision stays in force. The decider owes a reply: it replaces the decision, or keeps it and says why. If the objector objects again, the third role decides.
- Nothing here reaches the owner's list. A decision of the roles, ratified or not, is never an owner's answer and is never recorded or shown as one.

Rejected: ratifying every decision, which puts a second session on calls such as one more review round. Rejected: a written list as the only test, which treats every kind it missed as minor. Rejected: every decision by one role with objection afterwards, which lets a bad rule for a repo take effect before anyone has read it.

### 2c. Lessons

A lesson is one short operational fact the role learned. Most lessons re-learned after compaction were command forms and tool quirks, so a lesson has a kind:

| Kind | Holds | Example |
|---|---|---|
| `command` | An exact command form to copy, in one code span | `` `yard wait --for <role>` sleeps until a post to the role arrives; do not loop on `yard read` `` |
| `quirk` | How a tool, shell, guard or model name behaves | "`zsh` expands `?` in an unquoted URL; quote every URL" |
| `fact` | Anything else | "a `pass_failed` park after a `yardd` restart clears with `yard unpark`; do not file a ticket" |

Any activation of the role may add one, not only the self-improvement run, and it is in the next brief whose scope it matches. A quirk that stops three lanes in an afternoon is learned on the first and applied to the second. The daily run merges and prunes what the day added.

There is no count cap. A lesson costs bytes in a brief, and only the lessons whose scope matches an activation reach its brief.

#### Scope

Each lesson has a scope: `always`, or one or more of the forms below. A lesson with several scopes matches when any one matches.

| Scope | Matches an activation when |
|---|---|
| `always` | Always. It cannot be combined with another scope |
| `repo:<owner/name>` | The subject's ticket is in that repo |
| `tool:<name>` | `<name>`, a command name such as `gh` or `delegate`, appears as a whole word in the rendered subject (part 6 of the brief) |
| `kind:<subject kind>` | The activation's subject kind is that kind: `topic`, `post`, `park`, `due` or `improve` (section 3) |
| `park:<reason>` | The activation's subject is a park with that reason, such as `questions` or `spec_gap`, or `denied` for a command a guard refused. Any reason parks.md defines is accepted. It is the scope for a lesson about how to rule on that kind of park; a lesson about a question passed to another role is scoped `kind:topic` |
| `ticket:<id>` | The subject's ticket is that ticket |

#### What is not a lesson

| It is | It goes |
|---|---|
| A rule the role must follow every time | The charter's `## Standing rules`, by a proposed charter edit (section 4) |
| A defect in yard, a tool or a script | A ticket (`yard ticket new`). Remembering a workaround leaves the defect in place |
| Something to do later | A commitment (section 2a) |
| A decision | A decision post (section 2b) |
| A rule for a repo's code | A `repo` decision, which files the change to its document (section 2b) |

#### Storage

Table `lessons`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `L-<id>` |
| `role` | Owning role |
| `kind` | `command`, `quirk` or `fact` |
| `text` | At most 400 bytes, one paragraph |
| `evidence` | What it was learned from: a post (`P-<id>`), an event (`E-<seq>`), a miss (`M-<id>`), an activation (`A-<id>`), a journal line (`J-<id>`) or a refusal (`R-<id>`). Required; `add` checks that it exists. A finding from a group of refusals cites one refusal of the group; a finding about cost cites an activation (D-173-1, 2) |
| `created_at`, `created_by`, `activation` | When it was added (ms), actor, activation or NULL |
| `last_applied_at`, `last_applied_activation` | The last time it was loaded into a brief, and that activation; NULL until then |
| `replaces` | The lesson this one replaced, or NULL |
| `retired_at`, `retired_by`, `retired_why` | Set when replaced or retired |

Table `lesson_scopes` (`lesson`, `scope`) holds one row per scope, written with the lesson and never changed.

How "applied" is recorded: when an activation moves to `running`, in the same transaction, `yardd` sets `last_applied_at` and `last_applied_activation` on every lesson rendered into its brief, in part 3 or part 5. Its limits:
- It records that the lesson was in front of the model, not that the model read it, acted on it, or that it helped.
- An `always` lesson is applied on every activation, so the field tells nothing about it.
- A matched lesson cut by the budget is not applied. The activation's `lessons_left_out` lists it (section 3).
- `yard activation brief` prints a brief and records nothing.

#### Rules

- `add` with scope `always`, and `rescope` to `always`, are refused when part 3 as the brief renders it, its heading and closing newline included, would exceed `lessons_always_max_bytes`. The error names `lessons_always_max_bytes`, its value and the set's current size.
- Lessons are never edited. `--replaces <id>` and `rescope` write a new row and retire the old one in the same transaction. Each is refused unless the old lesson is live and the role's own, so two activations changing one lesson cannot both succeed.
- A `command` lesson whose text holds no code span is refused.

#### In the brief

| Part | Holds | Order | Over budget |
|---|---|---|---|
| 3, stable | Live `always` lessons | By kind (`command`, `quirk`, `fact`), by id within each | Cannot happen through `add`. If `lessons_always_max_bytes` is lowered below the live set, whole lessons are kept in that order to the budget, then the line "<n> always lessons left out; `yard lesson list --role <r>`" |
| 5, variable | Live lessons, other than `always`, whose scope matches the subject | `last_applied_at` newest first; never-applied ones after, newest added first; then by id | Whole lessons are kept in that order to `lessons_matched_max_bytes`, then the line "<n> matched lessons left out; `yard lesson list --role <r> --subject <kind>:<id>`" |

A lesson cut every time is never applied, so it stays at the bottom of the order. The self-improvement run sees each lesson left out and how often (section 4), and narrows its scope or retires it.

#### Commands

| Command | Effect |
|---|---|
| `yard lesson add --role <r> --kind command\|quirk\|fact --scope <s> [--scope <s>...] --evidence <id> --text <s> [--replaces <id>]` | Adds a lesson |
| `yard lesson rescope <id> --scope <s> [--scope <s>...] --evidence <id>` | Replaces it with the same text under the new scope |
| `yard lesson retire <id> --why <s> [--evidence <id>]` | Retires one with no replacement |
| `yard lesson list [--role <r>] [--subject <kind>:<id>] [--history]` | Live lessons by id, with scope, evidence and last applied. `--subject` shows the lessons the role's brief for that subject carries in part 5, matched against the subject as the brief renders it, and where the same cut falls; `--history` adds retired ones |

Rejected: a count cap on lessons. A full cap forces retiring a true lesson to add another, and the cost of a lesson is its bytes in the briefs it reaches, which the byte budgets bound.
Rejected: every lesson in the stable part. The cached prefix would grow with each lesson, and every activation would pay for lessons about other repos and tools.
Rejected: retrieving lessons by similarity to the subject. It needs an embedding dependency, and no row shows why a lesson was or was not loaded. A scope match is exact, and `yard lesson list --subject` shows it.

### What the owner sees

`GET /api/roles/{name}` gains four lists. The console's role sheet shows them; the owner changes them only by a note to the role.

| Field | Source |
|---|---|
| `lessons[]`: `id`, `kind`, `scope[]`, `text`, `evidence`, `created_at`, `last_applied_at`, `replaces` | Live lessons |
| `lessons_changed_7d` | Lessons added, rescoped or retired in 7 days |
| `commitments[]`: `id`, `trigger`, `text`, `state`, `fired_at`, `repeat`, `fires`, `tokens` | Open and fired commitments. `tokens` is the sum, over the activations its fires started, of `tokens_in`, `cache_read`, `cache_write` and `tokens_out`. The sheet shows a repeating one with its fire count and tokens |
| `repo_decisions[]`: `id`, `repo`, `doc`, `doc_ticket`, `state` (`pending` or `lapsed`), `text`, `at` | The role's live `repo` decisions (section 2b), whose document change has not merged, oldest first. The sheet marks a `lapsed` one |
| `activations[]` | Section 6 |

`due` posts show in the activity tab as kind `due`.

## 3. Activations

An activation is one session `yardd` starts for one subject.

| Subject kind | Starts when | Subject id | Ticket |
|---|---|---|---|
| `topic` | A topic is opened to the role, or a reply makes the role owe the next post (issue #66) | Root post id | The topic's ticket |
| `post` | A `note` from `owner`, or an `alert` or `decision` post (a decision to ratify), is addressed to the role | Post id | The post's ticket |
| `park` | A ticket parks with a reason in the role's `parks` | The `parked` event's seq | The ticket |
| `due` | A commitment fires, or a `wake_on` trigger matches | Commitment id, or the matched record; for a match of a repeating commitment's trigger, its `due` post, written `due:F-<post id>`, so two matches before the role starts are two activations, each with its own ticket (an `every:` fire has no match and keeps the commitment id) | The trigger's ticket |
| `improve` | The self-improvement run is due (section 4) | None | None |

A `note` from `owner` wakes the role (spec 4.8), and it is how the owner asks for a change to the role's lessons or commitments (section 2, "What the owner sees").

An `alert` from `yardd` to a role is both a post and a topic root, with `yardd` and the role its members (console-api.md Amendment 15). It starts one `post` activation; the `topic` trigger does not fire for a root `yardd` wrote as an alert.

### The brief

`yardd` assembles the brief from the store. It is the session's first prompt. Budgets, order within each part and cuts are in section 6.

1. `briefs/activation.md`: how an activation works, which commands it uses, what it posts and does not post, and when to stop. Same for every role.
2. The charter, standing rules included.
3. The live `always` lessons (section 2c).
4. The open and fired commitments.
5. The live lessons whose scope matches the subject (section 2c).
6. The subject: a topic's posts in order; a post; a ticket's title, done-when list, last 40 events and park report; a fired commitment and what matched it. For a returning subject, also the block in "A returning subject".
7. Decisions (newest first by time; two entries of one time order a `decisions` row ahead of a post, then the later record first): first the 10 newest `ticket` decision posts and `decisions` rows that name the same ticket, a replaced one left out; then the 5 newest on tickets joined to it by a blocker edge in either direction, since a ruling on a shared cause binds the tickets around it; then the live `repo` decisions (section 2b) of the subject's repo, by any role, newest first. A `repo` decision appears only in the second group, whatever ticket it names, so one that is `recorded` or `replaced` is in neither. The subject's repo is its ticket's repo, or, for a `post` subject with no ticket, the post's `repo`. A subject with neither gets no decisions.
8. The factory now, one line each: tickets running, with step and host; parked tickets, with reason, taker and age; open wait conditions (parks.md); each repo's main, with any failed check named; each host's caps and what is in use; blocker edges on the subject's ticket; and the role's last 10 activations, with subject and how each ended. A long session carried this in its head, and wrongly at times: it launched a ticket that was already running. A fresh activation has none of it unless the brief says it.
9. The ask: what settles this subject.

### A returning subject

About half of all subjects come back after other work, hours later (Evidence). A return resumes the subject's session (section 10) with what is new. When that session cannot be resumed, the return gets a fresh session with a full brief, which carries what the earlier activations on the subject left:

| Item | Cap |
|---|---|
| Each earlier activation on the same subject or ticket: id, end reason, ended at | 5 newest |
| The newest one's final text | First 1,500 bytes |
| Posts on the subject since the newest one ended, marked as new | Within `subject_max_bytes` |
| Open and fired commitments on the same ticket or topic | In part 4, ahead of the others |

A subject is the same when its kind and id match, or, for a `park` or `due` subject, when the ticket matches. The block is part of the subject, so it does not touch the stable part.

Resuming is the rule since section 10. What the evidence measured, 116k to 167k tokens re-read per late return, came from sessions that held every subject of days of work. A session holds one subject, and the harness compacts it at `compact_window_tokens` with its state put back.

### What an activation posts

| Posts | When |
|---|---|
| `decision` | It decides something within its charter. A rule other tickets in the repo must follow has reach `repo` and names its document (section 2b) |
| `alert` | Something needs the owner or another role and no question form fits: a spend limit, a broken host, a guard it cannot pass |
| `question` | It needs an answer it cannot get from the store |
| `answer` | It answers a question addressed to it |
| `report` | A commitment's text asks for one, or it is a self-improvement run |

It does not post status that restates what the console shows: ticket states, parks, merges, CI results, which lanes run. It does not acknowledge: when a reply needs nothing said back, it writes nothing, and when it must say something that needs no answer ("done", "read, no objection") it posts with `--quiet`, which starts no one (console-api.md ticket 21). A reply to another role that is not quiet starts that role, so it asks one question whose answer changes what the writer does next, or makes one request the reader can act on. "Agreed?", "anything else?", "let me know" and "OK to proceed?" on something the role may already do are not questions: it acts, or posts `--quiet`. A reply that gives what the other asked for is never quiet, since the asker is waiting to be started by it: a ruling, a ratification, a fix someone waits on, or "done" or "blocked" on work it was handed. The preamble says so, and `note` posts from activations with no `reply_to` are counted per day (section 9).

### How an activation ends

The session ends when its process exits. The preamble tells it to stop once the subject is settled, or once it has posted and now waits on someone. On exit, `yardd` records the end reason from the store:

| End reason | When |
|---|---|
| `settled` | The topic is closed, the post answered or ratified, the note answered by a post that replies to it, the ticket unparked or closed, the commitment done or dropped, the self-improvement run's report written; for a fire of a repeating commitment, the session exited without `timeout` or `failed`, since the commitment itself stays open |
| `waiting` | The subject is a topic and the other party owes the next post, or the activation opened a topic to another role about its subject's ticket and that role owes the next post |
| `unsettled` | Neither |
| `timeout` | Stopped at `activation_max_minutes` |
| `failed` | The job failed (`delegate` status other than `DONE` or `DONE_WITH_CONCERNS`) |

An `unsettled`, `timeout` or `failed` activation is started once more, fresh, with the earlier activation's final text added to the subject. A `stopped` one is not started again, and the next event on its subject starts fresh too, with the earlier final text when there is one (D-172-1). A second one in a row on the same subject posts an `alert` to the role `[alerts] activation_failed` names (console-api.md Amendment 15 says when the owner gets it) and starts nothing more.

### Rules for starts and stops

- The daily cap. `max_tokens_per_day` counts a UTC day. It sums the tokens each ended activation's job reported, the last figure each running one reported, and the tokens of the jobs they delegated (below). A job that reports no usage counts 0 in the cap, and the activation's end record, the `activations` row that `yard activation show` prints, carries `usage: "unknown"` with `tokens` null, never 0; the end writes no ticket event, since an activation may have no ticket.
- A start the cap blocks stays `queued` and starts when the day turns, in the order queued. One alert per role per day is posted at the first blocked start, with the tokens used and the cap, to the role `[alerts] token_cap` names; console-api.md Amendment 15 says when the owner gets it. A start from a `note` the owner wrote is never blocked by the cap.
- `yard activation stop` ends an activation with reason `stopped`. It starts no restart and posts no alert; the next event on the subject starts an activation as usual. `timeout` means only that `activation_max_minutes` passed.
- A park starts one activation, kind `park`. The park topic that parks.md opens in the same transaction starts nothing: it belongs to that activation's session, and a later post in it while the ticket is parked is an event on the park subject, never a `topic` activation.
- A `wake_on` match with no commitment behind it ends `settled` on a clean exit, as a repeating commitment's fire does.

### An activation delegates

An activation starts with no file read, and a ruling can need the PR's diff, two copies of a document and a test run at the base. It hands that work to jobs of its own: readers and workers started with `delegate run` until harness.md H9 lands and with `yard job run` (harness.md section 1) after it, or subagents of its own harness.

- A job an activation starts does not delegate further. Its brief says so, as a sub-orchestrator's lane brief does today. How deep delegation may go is the roles' to decide as a team: it is a line of `briefs/activation.md`, changed by a pull request, and `yardd` enforces no depth. Whatever the depth, every job in the tree carries the activation's id, counts against the role's day and is stopped when the activation ends.
- It reads and computes, and the activation makes every write to the store itself. The job runs with the activation's `YARD_ACTIVATION` and with `YARD_DELEGATED=1`, and without `YARD_TOKEN`. With `YARD_DELEGATED` set, the `yard` CLI refuses every write before it looks for a token, so it does not fall back to the role user's token file (identities.md section 2); reads still work.
- This stops a mistaken write, not a hostile job. A delegated job runs as the role's user and could unset the variable; it is trusted as far as the activation that wrote its brief, and a write it made would be recorded under the role's name.
- A delegated job runs plain commands (a build, a test run, `gh`, a read). It never runs a command that starts jobs of its own or drives a ticket's fix round: that is the lane's work.
- A delegated job runs on the control host. A test that needs another host, such as a suite that only builds on a Mac, is not delegated: the activation asks for it in its `unpark` note or `answer`, and the ticket's own job runs it on a host that can.
- When the activation ends, `yardd` stops any of its jobs still running. Their time is inside `activation_max_minutes`.
- Their tokens count against the role's `max_tokens_per_day`. `activations` gains `delegated_jobs` (a count) and `delegated_tokens`, filled at the end from the `delegate` job records that carry the activation's id. While the activation runs, `yardd` reads at each tick the tokens of its helpers that have ended, without stopping any, so the day's cap counts them before the end; a helper still running counts when it ends. A harness subagent's tokens are already in the activation's own usage.
- A job whose record gives no usage makes `delegated_tokens` NULL, shown `unknown`; a job whose record cannot be read is tried again at the next tick and the activation stays running until it is read. A `delegate` job that a later activation resumes belongs to that activation, whichever activation started it (D-196-5): `delegate resume` keeps the old record's tag, so the shim saves the id each successful `delegate resume` prints, and the id of the job it was asked to resume before it runs, whose `delegate` record names the job that took over from it when the activation was stopped between the resume and the printed id. At the end `yardd` stops and sums those ids with the jobs tagged for the activation, and leaves out of the tag's own list the ids another activation's shim saved: a helper another activation resumed while the first still runs is the resumer's. Its usage after the resume counts in the resumer's `delegated_*` and day cap, and the first activation's stored totals stay as they were at its end. On a worker host the worker does the listing, stopping and reading, since the records are on its host. A day's `delegated_tokens` in `yard activation cost` is `unknown` while any activation of the day has no recorded delegated jobs (a row from before the migration), as well as while any job has no usage.

Until harness.md H9 lands, R11 is built on `delegate` and these two changes in its own repo hold (D-196-4). H9 then makes a helper job a yard job with the activation as its parent and withdraws them:

- A job record keeps no environment and no parent today. `delegate` gains a tag: `DELEGATE_TAG` in the caller's environment is stored on the job record, copied to a resumed job, and `delegate list --tag <tag>` prints the ids that carry it. The activation's job runs with `DELEGATE_TAG=activation:<id>`; `yardd` lists by that tag to sum tokens and to cancel, one id at a time. `yardd` puts a `delegate` shim first on the activation's `PATH`, which runs the real binary (the `delegate` the activation's own `PATH` finds, its pinned tools before the host's) with `YARD_TOKEN` removed and `YARD_DELEGATED=1` set, so a job started through it holds no token and its writes are refused. The shim passes the activation's token on as `YARD_READ_TOKEN`, which `yard` takes as its token only when `YARD_DELEGATED` is set and only after it has refused every command that is not a read, so the job reads as the role and writes nothing; the delegated job may not run `yard read --decisions`, which moves the activation's own `seen_at`. The shim stops a forgotten prefix, not a hostile activation: one that calls the real binary by its full path gives its job the token and no `YARD_DELEGATED`, and that job could write as the role. This is accepted, as the third point above accepts a job unsetting the variable: the job is trusted as far as the activation that started it, and its writes are recorded under the role's name. A delegated job whose record has no `result.usage` adds 0 to the day cap and makes `delegated_tokens` NULL, shown as "unknown", as an activation's own unreported usage is; with no delegated jobs both counts are 0 (D-196-4).
- The environment reaches a job on every route but `fiber/*`, whose jobs run in a hub that does not get it. There `YARD_DELEGATED` would not arrive and the write refusal would not hold. `delegate` knows nothing of yard, so the switch is its own: with `DELEGATE_NO_FIBER=1` in the environment, `delegate run` and `delegate resume` refuse a `fiber/*` route with exit 2, naming the reason. `yardd` sets it beside `DELEGATE_TAG` on every activation, until Fiber carries an environment per turn.

Rejected: no delegation, as the first brief text said. One context then reads everything, which is the cost this design removes, and thirty minutes is not enough for a wide read. Rejected: a delegated job writing to the store under the role's token. A ruling would then be made by a job nobody asked.

### Resume

Every activation after a session's first resumes it when the session's last activation ended `waiting` or `settled`, however long ago that was, and starts fresh after any other end (D-172-1); a resume that fails starts fresh too, as the one restart a failed end queues, and that fresh start keeps its own restart before the owner is alerted, since the resume was not a try of the work; section 10 gives the sessions, the prompt a resumed session gets and the cases that start fresh. A new activation row is written each time, with `resumes` set. Until the full boundary prompt of section 10 (ticket R15), the prompt a resumed session gets carries the posts to the role since the last activation ended, and those that arrived while it ran and it never picked up; the lessons matching the subject; and the fixed part whole, marked as replacing the earlier one, when it changed since that activation's brief.

A new park on a ticket therefore resumes the session that handled the last one, when that one ended `waiting` or `settled`, whenever it comes. A ticket that parks three times in a quarter of an hour on three refusals is one session's work, not three cold starts. While an activation on the ticket is still running, the new park waits its turn (section 5) and is resumed into the session when that one ends.

Passing a question on. A role that cannot settle a park's question, because it is about cause, scope, design or acceptance, opens a topic to the role that can, with the ticket set and the question quoted, and ends. The ticket stays parked. Its activation ends `waiting`; the other role's reply is on the same ticket, so it resumes the same session, which then answers the park with the ruling, naming the decision it relays. It does not hold its thirty minutes open for the reply.

Reason: the role keeps its train of thought across a wait, whether the reply takes ten minutes or five hours.

Rejected: resuming only within 55 minutes of the earlier activation's end, to stay inside the cache lifetime. It saved the cache write on a late reply and lost the earlier session's working state on every one. Rejected: never resuming, which re-reads a brief on each reply of a quick exchange. Rejected: resuming only under a cap on context (`resume_max_tokens`); section 10 gives the reason.

### Only writes outlive an activation

What an activation learns survives only as: posts, decisions, commitments, lessons, and ticket actions (`unpark`, `answer`, `settle`, `ticket new`, `ticket close`). It has no file of its own. It also leaves journal lines, which wake nobody (section 10). Its final text is kept as the job's `log`. The self-improvement run reads the first 600 bytes of a retried one, an immediate restart includes it, and a returning subject's brief includes the newest one's first 1,500 bytes.

Table `activations`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `A-<id>` |
| `role` | The role |
| `subject_kind`, `subject_id`, `ticket` | Section 3 |
| `resumes` | The session's earlier activation that this one follows, or NULL. Set whether the harness session was resumed or, with a job that cannot be resumed, a fresh one was started; `resumed` (0 or 1) says which |
| `state` | `queued`, `running`, `ended` |
| `end_reason` | As above |
| `key`, `handle` | The job runner's key (`t-0-activation-<queued_at ms>-<id>`: a worker takes a launch only under a `t-<ticket>-<kind>-<ms>-<id>` key, and an activation belongs to no ticket) and handle |
| `model`, `family` | As recorded on jobs |
| `brief_bytes`, `stable_bytes`, `stable_hash` | Brief size, size of the stable part, SHA-256 of the stable part |
| `lessons_applied`, `lessons_left_out` | Ids of the lessons rendered into its brief, and of the matched lessons cut by the budget (section 2c) |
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
| `yard activation brief --role <r> --subject <kind>:<id>` | Prints the brief it would send, starting nothing and recording nothing |
| `yard activation start --role <r> --subject <kind>:<id>` | Starts one by hand (the owner, admin or any role) |
| `yard activation stop <id>` | Cancels its job; end reason `stopped`, which starts no restart and no alert (section 3) |
| `yard activation cost [--role <r>] [--days <n>]` | The per-day table of section 6 |
| `yard read --decisions --ticket <id>` | Every live decision on the ticket, with every owner answer on it (a console answer, or one recorded in session, shown as "owner, in session, recorded by <role>" at the time the owner said it) marked `holds` or `replaced`, newest first, then every live decision on the tickets joined to it by a blocker edge, newest first, one line each: the list a brief's "decisions left out" line names, so the count that line gives can be read back whole |
| `yard read --decisions --repo <owner/name>` | Every live `repo` decision of the repo, newest first, one line each: the list a brief's "repo decisions left out" line names |

## 4. The self-improvement run

Every `improve_every_hours`, `yardd` starts one `improve` activation per moved role, all at the same tick, and then a stand-up of the roles (below).

Timing is by the clock, with nothing stored (D-173-1, 5). A role's run is due at each hour since the epoch that its `improve_every_hours` divides; `0` turns it off. At start `yardd` runs a missed one: a role whose last `improve` activation started before its latest due time gets one, once: a run queued before a due time that started after it is not missed. The run ends `failed` on any exit but a clean one, even after it posted its report. A role with no activation yet gets none. The run ends `settled` only when it posted its report; a clean exit with none is `unsettled`. Its job is to make the role's next day cost less and go wrong less. It also keeps the cross-subject awareness a long session had: it is the one activation that sees all of the role's subjects at once.

A role handles 40 to 80 subjects a day (Evidence). The run cannot re-read them, and it does not try. `yardd` aggregates first, and the run reads what went wrong, what the owner said, and what it cost.

### Inputs

For the period since the last run: from the start of the role's last `improve` activation that ended with a report, to now, at most 7 days. A failed or timed-out run does not count. With no such run the period starts at the role's first activation, at most 7 days back, and the last-report input is "No earlier report." (D-173-1, 5)

Each input has a byte budget. Items are rendered whole in the stated order until the budget is reached; the rest are replaced by the line "<n> left out; `yard improve inputs --role <r> --input <name>`". That read command prints the named input whole for the current period, with no budget. `<n>` counts items as rendered: groups for refusals, pairs for the pair inputs, rows for the rest (D-173-1, 1).

| Input | Order | Budget (bytes) |
|---|---|---|
| `briefs/improve.md`: what the run does and may write | Fixed | 6,000 |
| The charter, so a proposed edit can quote it exactly | Fixed | `charter_max_bytes` |
| The owner's words: every `note` and `answer` from `owner` to the role in the last 7 days, each cut at 1,000 bytes, those in the period marked new. A thing said twice shows as two entries | Newest first | 16,000 |
| `misses` rows against the role's posts (section 9), with the post's first 300 bytes, and its `spec_gap` misses; then the role's `--not-a-gap` rulings of the period, one line each (D-173-1, 4) | Misses newest first, then the rulings | 8,000 |
| Parks routed to the role: ticket, reason, how each ended, and the activation that took it | Newest first | 8,000 |
| Retries: each activation that ended `unsettled`, `timeout` or `failed`, its restart and whether that settled, with the first 600 bytes of each final text | Newest first | 12,000 |
| Refused `yard` commands on the role's subjects, grouped by error text, with a count, one refusal's id to cite and every activation id of the group; a group is kept or left out whole | Largest count first | 8,000 |
| Cost (tokens are input, output, cache read and cache write): activations and tokens by subject kind and end reason; median and 90th percentile tokens per activation by subject kind, against the previous period; the 10 costliest activations with subject, tokens and `brief_bytes` | Fixed | 6,000 |
| Every other activation: one line of subject, ticket, end reason and tokens | Newest first | 8,000 |
| Repeating commitments (section 2a): each with its id, trigger, when added, fires in the period (its `due` posts, not the activations), tokens of the activations that took them, and how many fires ended with no write: none of the activations that took the fire, restarts included, wrote a post, a lesson or its retirement, a commitment or its closing, a ticket or a miss | Most no-write fires first | 2,000 |
| Commitments added, fired, done, dropped, repeating ones included, and every one fired but not done, however long ago | Fired but not done first, then newest first | 6,000 |
| Cross-subject: questions and alerts sent by or to the role; pairs of no-ticket decisions made by activations of the role whose run times overlapped (section 5); pairs of `repo` decisions by the role in the period that name the same `--doc` in the same repo | Overlapping pairs, then same-document pairs, then newest first | 14,000 |
| Reach: the role's live `repo` decisions (section 2b), each with its document ticket's state; then pairs of the role's `ticket` decisions in the period, of both kinds (decision posts, and `decisions` rows written by `answer`, `settle` or an unpark's ruling; a pair may be one of each, D-173-1, 3), on different tickets, whose texts share a run of 8 or more words after lowercasing and dropping punctuation (section 5, "What the guard does not prevent") | `lapsed` first, then oldest first; then pairs, newest first | 4,000 |
| Live lessons: scope, evidence, created, last applied, and how many activations in the period left each out | Most left out first, then oldest last applied first | 16,000 |
| The role's journal lines of the period, open and closed (section 10), so a line that recurs can become a lesson or a commitment. Added by R14, which landed second | Newest first | 8,000 |
| The last run's report, as one item: kept whole, or left out with the line above | Fixed | 4,000 |

With the default `charter_max_bytes`, the budgets sum to 144,000 bytes with the authority file's 6,000 (section 1), within `improve_brief_max_bytes` 147,456. Config load checks the sum (section 1). As built, with the journal and without the authority file, they sum to 138,000; the error names each budget and the sum.

`yardd` records each `yard` command it refuses from an activation in table `refusals` (`id`, `activation`, `command`, `error`, `at`), so the counts need no log reading.

### Outputs

It may write:

| Write | Command | Rule |
|---|---|---|
| Lesson changes: add, rescope, retire | `yard lesson add`, `yard lesson rescope`, `yard lesson retire` | Each with `--evidence`: the post, event, miss, activation, journal line or refusal that shows the need (section 2c). From this run they are proposed, and take effect at the stand-up's close (below) |
| A ticket against yard or a tool, when the root cause is a defect | `yard ticket new` | `yardd` records the activation on the ticket and labels it `improve`, so the console and `yard ticket list` show it came from this run. A defect is not a lesson (section 2c) |
| Commitments: add, drop, and close out ones fired and not done | `yard commitment add`, `yard commitment drop`, `yard commitment done` | |
| A miss on one of the role's own posts | `yard miss` | Recorded with the role as `by` (section 9) |
| A journal line, and reads of its own journal | `yard journal add`, `yard journal list`, `yard journal show` | The run's own notes for its next brief and the stand-up; the journal's rules (section 10) hold |
| A proposed charter edit | A decision post in a topic (issue #66): to the other roles, or to `owner` when the diff touches `## May decide` | The body holds the reason, the evidence ids and the exact change as a unified diff against the charter file. A different role ratifies it and applies it with `yard role charter apply` (section 1); a change to `## May decide` the owner applies |
| A decision that should have had reach `repo`, or a `lapsed` one | A topic opened to `owner` | The body names the decisions and the document. The run may not decide, so a role or the owner posts the `repo` decision |
| One report, at most 4,000 bytes, addressed to the role itself | `yard post --kind report --to <role>` | Lists every write of the run, with its id and why. It is the next run's input |

A role never edits its own charter: the file is not writable by the role's user (section 1), the run only proposes, and `yard role charter apply` refuses the charter's own role.

It may not answer topics, decide, unpark, settle or close tickets. The one decision post it may make is a proposed charter edit, which changes nothing until another role ratifies it. Once identities enforcement is on, an `improve` activation's token carries scope `improve`, which permits only the commands above, a topic opened only to `owner` (a `question` or `note`, not a standalone report or alert), a lesson retire only with evidence, and a decision post to the other roles whose body is a charter diff. Before that, the preamble says so and the report lists every write.

### The stand-up

The reviews are separate and the discussion is shared. Each role reviews its own work alone, as above. The roles then read each other's reports in one topic, where a pattern that spans roles can be seen and a wrong lesson can be stopped before any brief carries it. Most items are never discussed.

| Step | What happens |
|---|---|
| 1 | The `improve` runs end. A change the run makes to the role's own lessons is a row in `lesson_changes` (`id`, `standup`, `role`, `op`, `lesson`, `args`, `evidence`, `state`: `proposed`, `applied` or `dropped`). A proposed add is in no brief, and a proposed retire or rescope leaves the lesson as it was. Every other write of the run takes effect at once |
| 2 | When every run has ended, or 60 minutes after they started, `yardd` opens one topic of kind `standup` to the moved roles. Its root holds each role's report whole (4,000 bytes at most, section 4), each proposed change with its id and evidence, the day's figures from `yard activation cost` within 2,000 bytes, the names of the figures a measure may use, and the ledger entries due (below). A role whose run has not ended is named as missing, and its changes wait for the next stand-up |
| 3 | Each role but the chair gets one activation of kind `standup`, all at once. It replies only when it has something: `OBJECTION <id>` to a change, a pattern it also saw, or a proposal for another role's area. Ending with no write is the usual end and is not `unsettled`; `briefs/standup.md` says so in those words |
| 4 | An objection gives the proposing role one activation to answer, and the objector one to withdraw with `WITHDRAWN <id>` or hold. There is no third exchange |
| 5 | The chair's activation runs when the others have ended, or after `standup_wait_minutes` (default 30). The chair is `[roles] standup_chair`. It names what spans roles, sets a measure on ledger entries, records the outcome of those due, posts the summary and closes the topic |
| 6 | At the close, in one transaction, each proposed change with no standing objection is applied and each objected one is dropped. The proposer may bring a dropped change back, changed, at the next stand-up |

- A `lesson_changes` row is always a change to the proposer's own lessons, since only a role changes its lessons (Decided, 7). It needs no ratifying, only to pass without objection. A proposal for another role's area is a decision post under section 2b, not a row: the stand-up is where it is read, `RATIFIED <id>` from its ratifier there is the ratification, and the close applies nothing for it.
- An action may be a ticket in the repo whose text lanes read, such as a tool's own documents, where a lesson would not reach them. Any role files it from the stand-up, and it is in the ledger.
- The summary is one `report` post to `owner`, at most 600 bytes: what changed, what was objected to, what the ledger showed. It asks nothing, so it is unread on the console and never waiting. A keep-list matter is a question of its own.
- A `standup` activation's token, once identities enforcement is on, permits a reply in the stand-up's topic and nothing else; the chair's also permits `yard ledger`, the summary and the close.
- With fewer than two moved roles there is no stand-up, and a run's lesson changes apply when it ends. With two or more, the chair is one of them: config load fails when `standup_chair`, named or the default, is not a moved role.

The ledger is how the roles learn whether a change helped. `yardd` adds a row to `ledger` when a stand-up opens, for each proposed change, each charter edit applied since the last one (an apply by `yard role charter apply`, its `charter.changed` event, and not a ratification: a ratified diff nobody applied is not listed, and one applied after a stand-up opened is listed by the next) and each ticket an `improve` run or a stand-up filed: `id`, `standup`, `change` (what, with its id), `by`, `evidence`, `state` (`proposed`, `applied`, `dropped`), `measure`, `value_then`, `check_after` (default 7 days), `outcome` (`helped`, `no_change`, `worse`, `too_few` or NULL), `outcome_at`, `note`. The row exists before the close, so the chair can set its measure in the same stand-up; the close sets `state`, and a dropped row is never due.

- `yard ledger measure <id> --figure <name> [--check-after <n>d]` names the figure the change should move; `yardd` stores its value then. Only the chair runs it. A figure is any that `yard activation cost` or its `--quality` form prints, or one of three per repo: the median review rounds of a merged ticket, the median time from claim to merge, and parks per day by reason.
- An entry past `check_after` is in the next stand-up's root with the figure then and now. The chair records `yard ledger outcome <id> --helped|--no-change|--worse|--too-few --text <s>`. One that did not help is put to the role that made the change, to reverse or keep with a reason. When the figure counted fewer than 5 events in the period the chair records `--too-few`, and the entry comes due again after another `check_after`: a week is enough for what happens daily and not for a rare failure.
- `yard ledger list [--due] [--role <r>]` and the role sheet show it.

Rejected: one run by one role over every role's record. It judges its peers alone and loses what only a role sees in its own work. Rejected: separate runs with no shared reading, where each sees a third of a problem that spans roles and nobody records whether a change helped. Rejected: a run's lesson changes taking effect at once, with the stand-up able to reverse them; a wrong lesson would shape a day's rulings first.

## 5. Two activations of one role at once

| Rule | How |
|---|---|
| One activation per session | Activations of one session (section 10) run one at a time, since they share a conversation in the harness |
| One activation per subject | A subject with a `queued` or `running` activation gets no second one; a new post in it waits for the running one to end, then starts a resume |
| One activation per ticket | Activations of one role with the same `ticket` run one at a time, in `queued_at` order |
| At most `max_parallel` per role | Others wait as `queued` |
| Decisions read before deciding | Below: per ticket, and per repo for `repo` decisions |
| Lessons and commitments | Conditional writes: `--replaces` and `rescope` need a live lesson; `done` and `drop` need state `open` or `fired` |

The decision guard. An activation's `seen_at` is set when its brief is built, and moved to now each time it runs `yard read --decisions [--ticket <id>] [--repo <owner/name>]`. Every form of that read also prints each `repo` decision recorded after `seen_at` in any repo, marked new and naming its repo, so no read moves `seen_at` past a `repo` decision it did not show. The guard counts only decisions the read shows: a team decision no second role has ratified is not shown, so it does not refuse.

| What the activation records | Refused when, after `seen_at` |
|---|---|
| A `ticket` decision: `yard post --kind decision`, `yard answer`, `yard settle` | The same role recorded a decision on the same ticket by another activation |
| A `repo` decision: `yard post --kind decision --reach repo` | Any role recorded a `repo` decision in that repo by another activation. When it names a ticket, the row above also applies |

The error lists those decisions. The activation reads them, which moves `seen_at`, and decides again. Reading is the acknowledgment; there is no flag to skip it.

`ticket` decisions with no ticket are not serialised. The self-improvement run lists every pair made by activations of the role whose run times overlapped, so a conflict is found within one period. Two `repo` decisions on the same document by the role in one period are listed too, since the later one may contradict the earlier after a read.

What the guard does not prevent: a decision posted with reach `ticket` that should have been `repo`. Nothing in the store can tell a rule from a ruling, so an activation on another ticket never sees it. It is found two ways:
- `yard miss <post> --kind context --why <s>` (section 9) on the later post that contradicts it or asks it again, with the earlier decision's id in `why`.
- The self-improvement run's list of the role's `ticket` decisions whose text recurs on other tickets (section 4, input "Reach"). The run opens a topic to `owner` naming them; a `repo` decision then replaces the habit.

Rejected: a repo-wide guard on `ticket` decisions. Every decision in a busy repo would refuse every other activation's next decision until it read them all, to catch the minority that set a rule.

Rejected: one activation per role at a time. One slow subject would block every other.
Rejected: leases on decisions. The `seen_at` check catches the same race with no lock to expire.

## 6. Cost

A long session that idles past the cache lifetime writes its whole context to the cache on the next wake. A fresh activation re-reads a brief. The brief is built so its first part is the same bytes every time, and so is read from the cache when another activation of the role ran within the cache lifetime.

UNVERIFIED: each harness's cache lifetime, and that it caches a prompt prefix across separate sessions of one account.

Brief layout and budgets. Each part is cut to its budget when rendered, whatever the store holds. Config load fails when the budgets sum to more than `brief_max_bytes` (section 1).

| Order | Part | Budget (bytes) | About (tokens) | Stable | Order within the part, and the cut |
|---|---|---|---|---|---|
| 1 | `briefs/activation.md` | 6,000, fixed | 1,500 | Yes | Fixed text; a test fails when the file is larger |
| 2 | Charter | 12,000 (`charter_max_bytes`) | 3,000 | Yes | Config load fails when the charter and its 14 bytes of heading are larger |
| 3 | `always` lessons | 8,000 (`lessons_always_max_bytes`) | 2,000 | Yes | Section 2c |
| 4 | Open and fired commitments | 8,000 (`commitments_max_bytes`) | 2,000 | No | Fired first, then those on the subject's ticket or topic, then by id. Whole commitments to the budget, then "<n> commitments left out; `yard commitment list --role <r>`" |
| 5 | Matched lessons | 8,000 (`lessons_matched_max_bytes`) | 2,000 | No | Section 2c |
| 6 | Subject, returning-subject block included | 28,000 (`subject_max_bytes`) | 7,000 | No | The returning-subject block first; then, when the posts or events do not all fit, the first (at most half of what is left) and the newest ones, with the middle replaced by "<n> posts left out; `yard read --topic <id>`" |
| 7 | Decisions | 6,000 (`decisions_max_bytes`) | 1,500 | No | The 10 newest same-ticket `ticket` decisions, then the 5 newest on tickets joined to it by a blocker edge, then live `repo` decisions of the subject's repo newest first (section 3, part 7), each `repo` entry with its document and document ticket. A replaced decision is left out, and so is a major decision its ratifier has not ratified (section 2b): it is a proposal, not yet a ruling, and cannot displace one that is. Each entry cut at 400 bytes. Whole entries to the budget, then "<n> decisions left out; `yard read --decisions --ticket <id>`" once for each ticket with any left out, the subject first, with that ticket's count, and, when those lines do not all fit, as many as fit then "<n> decisions left out on <k> more tickets; `yard read --decisions --ticket <subject>`", never cut; then "<n> repo decisions left out; `yard read --decisions --repo <r>`" when its count is not zero. The ticket counts sum to every live decision that qualified for the same-ticket and joined groups and is not shown, and the repo count to every live `repo` decision not shown, whether a cap or the budget cut it |
| 8 | The factory now | 4,000 (`factory_max_bytes`) | 1,000 | No | In the order of section 3, part 8. Whole lines to the budget, then "<n> lines left out; `yard status`" |
| 9 | The ask | 1,000, fixed | 250 | No | Fixed template per subject kind |
| 7a | Headlines: what the role's other sessions wrote | 3,000 (`headlines_max_bytes`) | 750 | No | Section 10, Headlines. The `improve` brief has none: its inputs (section 4) already list the period's writes |
| 7b | The role's journal | 4,000 (`journal_max_bytes`) and 2,000 (`journal_session_max_bytes`) | 1,500 | No | Section 10, The journal. The `improve` brief has none: the period's lines are one of its inputs |
| | The authority file (section 1), between parts 1 and 2 | 6,000 (`authority_max_bytes`) | 1,500 | Yes | Config load fails when it is larger |
| | Total | 96,000, within `brief_max_bytes` 98,304 | 24,000 | | |

Against the evidence. The measured long sessions re-read 116k to 167k tokens on every turn, of every subject at once. A full brief is at most about 24k tokens. A subject takes a median of 1 wake or 3 turns, so most sessions stay near their brief; one that runs long grows to `compact_window_tokens` and is compacted with its state put back (section 10). The budgets are defaults sized to what a first prompt needs, not limits on what a session may read: every part ends with the command that prints the rest.

Rules for the stable part:
- Parts 1 to 3 hold no time, id of the activation, subject or count that changes between activations. `always` lessons render as `- L-<id>: <text>` under a heading per kind, in the order `command`, `quirk`, `fact`, sorted by id within each.
- It changes only when the preamble, the charter or an `always` lesson changes. A change to a matched lesson does not touch it. `stable_hash` records each activation's, so the console shows how often it changed.

Recorded per activation, from the job record: `tokens_in` (input not from the cache), `cache_read`, `cache_write`, `tokens_out`, `wall_ms`.

UNVERIFIED: that `delegate`'s job record carries cache read and write counts. If it does not, ticket R6 needs a `delegate` change first; until then those columns are NULL.

A long session's usage, for the comparison of section 9, is kept in table `session_days` (`role`, `day`, `tokens_in`, `cache_read`, `cache_write`, `tokens_out`, `wall_ms`, `turns`, `cost_usd`, `recorded_by`, `recorded_at`), one row per role and day. `cost_usd` is NULL unless `yard session record` is given `--cost <usd>`, the figure the harness reported for that day's session; a row without one shows no cost and is left out of the cost comparison. It is measured from the session's transcript as in Evidence and recorded by admin or any role with `yard session record --role <r> --day <YYYY-MM-DD> --in <n> --cache-read <n> --cache-write <n> --out <n> --wall-ms <n> --turns <n>`. Recording a day again replaces its row. It needs no activation, so it lands with R2 and the baseline week can be recorded before activations exist.

`GET /api/roles/{name}/activations?days=<n>` (default 7):

| Field | Meaning |
|---|---|
| `days[].day` | `YYYY-MM-DD` |
| `days[].activations` | Count |
| `days[].tokens_in`, `cache_read`, `cache_write`, `tokens_out` | Sums |
| `days[].wall_ms` | Sum |
| `days[].misses_by_role`, `days[].misses_by_others` | Misses (section 9) marked that day against the role's posts, by the role itself and by anyone else. Only misses that carry a `post_id` count; the question-pass misses are shown on the System tab already and are not counted here (D-171-1) |
| `days[].session` | The `session_days` row for that day, same fields plus `turns`, or `null` |
| `rows[]` | Each activation: `id`, `subject`, `ticket`, `end_reason`, `resumed` (bool), `started_at`, the five usage fields, `stable_hash` (first 8 hex) |

Price-weighted usage is a cost column in `yard activation cost`, not a sum of weighted tokens: the `cost_usd` the jobs table records for the activation's own run and the jobs it started, and the same sum on the `session_days` row. No price table is added. The column sums one figure per session, not per run, since a resumed session's earlier runs would otherwise count again (section 10): the `cost_usd` of the session's latest run when a resumed run's figure is cumulative, and the sum of its runs' figures when it is per run. Beside the sum it shows how many of those runs recorded no cost, so a missing figure is not read as zero (D-170-1).

A post is tied to its activation by the column `posts.activation`, stamped from the token's `activation_id`; contracts.md owns it. The count of unprompted notes (section 9) counts stamped notes only. A note from a live session has no activation and is not in the count. Rejected: matching a post to an activation by its start and end times, which guesses (D-170-1).

## 7. How an activation runs

- A new job kind `activation`, through the job runner and worker of `worker.md`. `prepare` builds the `Order`: `prompt` is the brief, and it takes the model and effort of the entry picked from the role's `[models]` step. `launch`, `find`, `result` and `cancel` are unchanged.
- It runs on the control host: the order goes to the worker of `[service] host`. It never runs on a lane host.
- It runs under the role's identity. At start, `yardd` issues a token with identity `<role>` and `activation_id` set; it is valid only while that activation is `running`, as a lane token is valid only while its claim lives. The job gets it as `YARD_TOKEN`, with `YARD_ACTIVATION=<id>`. `tokens` gains the column `activation_id`.
- It runs as the role's Unix user, in a runner unit for roles (`deploy/systemd/yard-role-runner.service`), beside the lane and review runners of the identities design. Until that unit exists, it runs where jobs run today.
- Jobs outlive a `yardd` restart (worker.md section 5), so an activation that rebuilds and restarts `yardd` is found again by key and its end is recorded.
- Which harness runs it is set by `model`, through `[harness.<name>]` (harness.md section 1).
- An activation holds no build slot. It counts against `max_parallel` and `max_tokens_per_day` only. A job it delegates (section 3) holds no lane slot; one that builds or runs tests takes a build slot on the control host like any other job.

## 8. What stays a long session

| Case | Why |
|---|---|
| The owner opens a live chat with a role | The session attaches to a topic (below). The talk stays in the chat; its decisions reach the store as they are made |
| A role with no `[roles.<name>]` table or `activations = false` | Not moved yet |
| Lane agents | Already started per park by the conductor; unchanged |
| Work that needs a watcher across hours with no event to wake on | Not covered. Express it as a commitment with a trigger or a time |

### A live session attached to a topic

A topic is one thing whether it takes two replies or a design session of hours. The difference is whether a live session is attached.

| Rule | Detail |
|---|---|
| Attach | `yard topic attach <id> --by <role>` from the live session; `yard topic attach --new --to owner --kind note --text ...` opens one first. Stores `topics_attached` (`topic_id`, `role`, `since`, `heartbeat_at`) |
| While attached | `yardd` starts no activation for that topic, and `yard activation start` on it is refused. The console shows it as in progress, with the role |
| Posts | The session posts each decision into the topic as it is made (`yard post --kind reply --reply-to <id>`), and open items as new topics |
| Detach | `yard topic detach <id> --by <role>`, or no heartbeat for `attach_stale_secs` (default 900; `yard topic attach` repeats as the heartbeat). The topic is then an ordinary open topic and a later reply starts an activation |
| Close | Closing the topic detaches it |
| Limit | One attached session per topic; a second attach is refused and names the holder |

## 9. Experiment

The first role moved is the build coordinator: the session that today files yard's tickets, answers parked questions, reads diffs and rebuilds `yardd`. Its role name is `coordinator` (Decided, 1).

Steps:
1. R1 and R2 land. The long session uses commitments and lessons for 1 day. Each day's usage is measured from its transcript and recorded with `yard session record` (section 6), which R2 delivers. Misses are marked with `yard miss`.
2. R3 to R6, R8, R9 and R13 land. The coordinator moves to activations for 3 days. The long session is stopped. When a cost measure misses its pass mark after day 1, the experiment stops there and the long session returns.
3. R7 and R14 to R18 land before the 3 days start. The trial is of sessions that keep their context as section 10 gives it.
4. Compare the 3 days with the baseline, per day.

Why 1 and 3: the roles run all day, every day, and one day of 39 to 59 subjects settles cost. A missed commitment takes 24 hours to count, and the self-improvement run's first changes act on day 2, so the activation side needs days 2 and 3 to show either. The baseline needs only one day because Evidence already holds four measured windows of long sessions.

The baseline. For usage and status, the baseline is the build coordinator's column in Evidence: 23 hours, scaled to a day where a measure is per day. For misses, reply time and price-weighted usage, which the evidence did not measure, the baseline is step 1's day.

`yard miss <post-id> --kind context|commitment --why <s>` adds a row to table `misses` (`id`, `post_id`, `kind`, `by`, `why`, `at`). Anyone who notices a miss marks it: the owner, admin, another role, or the role itself, which looks for its own in the self-improvement run (section 4). `by` records who, and every count of misses is reported in two parts, marked by the role itself and marked by others, so a role's own marking can be checked against what others saw. It works on any post, so both sides of the experiment are marked the same way.

Measures:

| Measure | Baseline | Source in the activation days | Keeps the model when |
|---|---|---|---|
| Cache-read tokens per day | 124M in 23 hours, about 129M a day | `yard activation cost` | Reported; not a pass mark, since a resumed session reads its context from the cache by design (section 10) |
| Price-weighted tokens per day, and quota share | Step 1's day, from `session_days` | The cost column of `yard activation cost` (section 6); quota reading | At most the baseline |
| Model turns per day | 829 in 23 hours | Turns summed over the activation logs | At most half the baseline |
| Context read per turn | ~150k tokens | Input plus cache-read tokens over turns, per activation | Reported; not a pass mark |
| Compactions | 5 in 23 hours | Activation logs | Reported per session; not a pass mark. Each is checked by hand for a ruling made soon after it that the restored state should have prevented |
| Tool calls a service could make with no model | 57% of 715 | The same classifier over the activation logs | Under 15% |
| Unprompted status messages | 171 in 23 hours; ~40% only restated console state | `note` posts stamped with an activation (`posts.activation`, section 6) and with no `reply_to`, per day | Under 10 a day |
| Questions answered wrongly for lack of context | Step 1's day | `misses` with kind `context` | At most the baseline |
| Commitments missed | Step 1's day | `misses` with kind `commitment`, plus commitments `fired` more than 24 hours without `done` or `drop` | At most the baseline |
| Review rounds after a ruling | Step 1's day | For each `answer` or `unpark` by the role on a parked ticket, the review rounds the ticket ran afterwards, up to its next park, its merge or its close, whichever is first, leaving out the first round, which the answer itself starts; the median. A span still running when the count is taken is left out of the median and listed as open, and the count is taken again 7 days later (D-198-4) | At most the baseline |
| Rulings replaced | Step 1's day | The role's decision posts of each day that another role or the owner replaced, by a later decision post's `replaces` link, within 7 days. No record ties a finding to a ruling, and a `decisions` row (`D-<ticket>-<n>`) has no replace path, so neither is counted, and the report says so (D-198-4). A decision the role itself replaced is a correction: it is reported beside this count and is not a pass mark; counted at the end of day 3 and again 7 days later | At most the baseline at each count |
| Rulings the owner overrode | Step 1's day | Owner answers that replace a decision the role recorded | At most the baseline |
| Time from a post to the role's reply | Step 1's day | Posts | Median not more than double the baseline |
| Lesson churn | None | Lessons added, rescoped plus retired per day | Day 3 at most day 2 |
| Matched lessons left out | None | Activations with a non-empty `lessons_left_out` | Under 5% of activations |
| Unsettled activations | None | `end_reason` | Under 10% of activations |
| Stable-prefix changes | None | Distinct `stable_hash` per day | Few per day |
| Wakes after the cache lifetime | None | Activations resumed more than the cache lifetime after the session's last one, with their cache-write tokens | Reported |
| Journal use | None | Lines per activation; activations that wrote none | Reported |
| Lookups that found nothing | None | `yard search` and `yard query` runs by the role that returned no rows; beside it, runs of `yard session show`, which is how a session finds a log to read | Reported; read beside `misses` of kind `context` |
| Time from a park to the role's answer | Step 1's day | From the `parked` event to the role's `answer` or `unpark`, the wait behind a running activation of the same session included; the median | At most the baseline |
| Quota share by session kind | None | Price-weighted tokens, cache writes at their own price, summed per kind of session (`ticket`, `topic`, `dm`, `due`) | Reported |
| Journal lines left open | None | Lines never closed whose session's ticket has closed | Reported |
| Objections | None | Per role: objections to its decisions, ratifications that carried conditions, and major decisions replaced after an objection | Reported |
| The stand-up | None | Its tokens per day apart from the `improve` runs'; changes proposed, objected to and applied; ledger outcomes recorded | Reported |

The three ruling measures are the trial's check on the quality of decisions; the rest measure cost and missed context. Their counts are small, so a difference of one or two is read by hand, ruling by ruling, before it fails the model.

Subjects per day (39 to 59) and the share resumed after other work (45%) are not pass marks. They are checked in the activation days to confirm the load was comparable.

## 10. How a session keeps its context

What this section protects is context, not a small prompt. A session may grow until the harness compacts it, and a compaction does no harm when what it drops is put back or can be looked up. Cost is judged as price-weighted tokens per role per day, with the measures of ruling quality beside it (section 9), and not by the size of one turn.

Why size is not the measure. A cached token is read at about a tenth of the price of an uncached one, so a turn on a warm session of 150,000 tokens costs about what 15,000 uncached tokens do. A session that wakes after the cache has expired writes its whole context again at about twice the input price: at most about 300,000 tokens' worth at the window below, against a role's day of about 12 million (section 9).

UNVERIFIED: how a subscription's quota weighs cache reads and writes. Section 9 reads the quota beside the token counts.

### Sessions

A session is a role's memory of one subject: one conversation in the harness that every activation on that subject resumes. Every activation belongs to one session. "Thread" in yard's documents means only what the console shows, a root post and its replies, which the store calls a topic; a session is private to one role, and two roles in one topic each have their own.

| Subject | Its session |
|---|---|
| Any subject with a ticket | The ticket |
| A topic with no ticket | The topic |
| A post with neither | The post |
| The role's standing topic with the owner (below) | One session |
| A fired commitment or `wake_on` match with no ticket | Each firing is its own session. One session per repeating commitment would carry every pass's subjects; its continuity is the journal and the headlines |
| `improve` | Each run is its own session |

Table `sessions`: `id`, `role`, `kind` (`ticket`, `topic`, `post`, `dm`, `improve`), `key`, `job` (the harness conversation, or NULL before the first activation), `fixed_hash`, `shown_seq` (the store sequence number the session's last prompt was built at), `last_ended_at`, `compactions`, `reset_at`, `reset_why`. `activations` gains `session_id`. Activations of one session run one at a time (section 5).

- A session's first activation starts a conversation in the harness with the full brief (section 6).
- Every later activation resumes that conversation, however long ago the last one ended. Its prompt is the boundary prompt below.
- A session starts a new conversation from a full brief only when the harness cannot resume the old one, when the role's `model` changed, or after `yard session reset <id> --by <role|owner> --why <s>`. Work built in parts, each with its own pull request, is not one session: the ticket is split into one ticket per part, and the original stays open as their tracker, blocked by each of them. Each part then has a session of its own, and the blocker edges put the other parts' decisions first in its headlines. Rejected: resetting a ticket's session when its pull request changes. It guesses at a split from a side effect, and resets a session whose context was still good when a pull request is only reopened. That brief carries the returning-subject block (section 3) and, as every brief does, the session's posts in part 6; for a `dm` session part 6 is the newest posts to its budget, since the oldest are the least likely to matter. A failed resume should not show in the reply.

Rejected: a cap on the context a session may be resumed with (`resume_max_tokens`, 40,000). It traded what the session had worked out for a smaller prompt, and the cache already makes the larger prompt cheap. Rejected: a fresh session whenever the cache has expired. It loses the session's working state on every late reply to save one cache write. Rejected: one session per role. A session that carries every subject is the long session of Evidence.

### Two kinds of state

| Kind | What | Rule |
|---|---|---|
| Fixed | The stable part of the brief: `briefs/activation.md`, the authority file, the charter and the `always` lessons (section 6, parts 1 to 3) | The same bytes at every session start and again after every compaction, between the lines `<yard-fixed>` and `</yard-fixed>`. The summary is told to leave out what is between them |
| Changing | Everything else: commitments, matched lessons, decisions, the factory's state, what the role's other sessions wrote | A short index is pushed at a boundary. The session pulls the detail with the command each line names |

When the fixed part changed since the session last saw it (`sessions.fixed_hash`), the next boundary prompt carries the new fixed part whole, marked as replacing the earlier one.

### Boundaries

State reaches a live session at a boundary, with one exception: the posts of an activation's own subject are sent to it while it runs (harness.md section 2).

| Boundary | What the session gets |
|---|---|
| The session's first activation | The full brief (section 6) |
| A later activation | The boundary prompt: the fixed part when it changed; what is new on its subject (the posts since, the park, the fired commitment); what changed since `shown_seq` (below); the factory now (section 3, part 8); the ask |
| After a compaction | The brief again with a short subject header in place of part 6 (After a compaction, below) |

What changed since `shown_seq`, in a boundary prompt:
- Corrections first: each decision recorded after `shown_seq` that replaces a decision this session recorded, or replies to one of its posts, as "corrects your <id>" with its first 400 bytes. These are never cut for the budget. A resumed session holds its own earlier conclusion word for word, so this is where it most needs the correction.
- Headlines (below) of what the role's other sessions wrote.
- Each decision, by any role, that part 7 of a brief built now would carry and that was recorded after `shown_seq`, whole, within `decisions_max_bytes`, with the part's left-out line.
- Each lesson matching the subject that was added, rescoped or retired after `shown_seq`, within `lessons_matched_max_bytes`.

What is new on its subject, in a boundary prompt: a post addressed to the role, tagging it, or replying to one of its posts is given whole. Every other post since `shown_seq` is one line, as a headline is, with `yard read --topic <id>` for the text. A role brought into a topic for one question is a member of it from then on, and the topic's later traffic is mostly not its business; it is not woken by that traffic (console-api.md, a reply's addressee), and it should not pay to read it all on its next wake either.

A boundary prompt opens with how long ago the session last ran and the line "read a file or document again before you rely on what you read earlier". The store's changes are in the prompt; a checkout's are not.

`shown_seq` is the cursor. Every prompt `yardd` builds for a session, whether a brief, a boundary prompt or a restore, reads the store at one sequence number and stores it. The next prompt starts from it, so a write made while an activation was running is in the next prompt and none is skipped.

The decision guard (section 5) covers the race a boundary cannot: `seen_at` is set when a boundary prompt is built, as it is when a brief is, and that prompt has shown every decision the guard would have named.

Rejected: pushing every sibling write into every live session as it happens. It interrupts work with news that is mostly unrelated and pays for it on every turn. Rejected: pull only, with no index. A session does not look for a decision it does not know was made.

### Headlines

A headline is one line for one write by another session of the same role: its kind, id, ticket or topic, age, and the first 150 bytes of its text. Writes that get a headline: a decision, a journal line, a commitment added, done or dropped, a lesson added, rescoped or retired, and a topic opened. A reply does not.

- Order: writes on the session's ticket first, then on tickets joined to it by a blocker edge, then in the same repo, then the rest; newest first within each.
- In a boundary prompt: every such write after the session's `shown_seq`.
- Budget: `headlines_max_bytes` (default 3,000). Whole lines to the budget, then "<n> writes left out; `yard read --by <role> --since <time>`".
- In a full brief, the headlines are the newest writes to the budget, journal lines left out because the journal part carries them.
- The detail is pulled: `yard read --post <id>`, `yard journal show <id>`, `yard commitment show <id>`, `yard lesson show <id>`.

This replaces the role's own recent decisions (part 7a as first designed): a decision is one kind of headline.

### The journal

The journal is what a session writes down, as it goes, for the role's other sessions and its own later self: what it did, why, and what it is holding open. It wakes nobody, is not a post and does not appear on the board.

| Rule | Detail |
|---|---|
| Write | `yard journal add --text <s> [--closes J-<id>]`, at most 400 bytes. It needs nothing but the activation's own token. `yardd` stamps the role, the activation, the session, its ticket or topic and the time |
| What a line holds | The why, or the thing held open. `briefs/activation.md` says: never restate what the store already shows; a line with no reason and nothing held is not worth writing |
| When | During the work, at the moments `briefs/activation.md` names: the session rejects an option it was handed; it goes against another role's recommendation; it leaves something open and waits on someone; it finds a trap in a procedure. There is no automatic entry at the end of an activation or at a compaction |
| Closing | A line that held something open is closed by a later line with `--closes`. The close is the column `closed_by`, the closing line's id, set in the transaction that inserts the closing line; it is NULL while the line is open. `--closes` is refused, and no line is written, when it names a line that does not exist, a line of another role, or a line already closed. A closing line is an ordinary line and stays open until another line closes it (D-205-1). A closed line leaves every brief and stays searchable. Something held that has a trigger or a time is a commitment (section 2a), not a journal line |
| Read | `yard journal list [--role <r>] [--ticket <id>] [--session <id>] [--since <n>h|d] [--all]` prints open lines; `--all` adds closed lines, each marked `closed by J-<id>`. `yard journal show <id>` prints any line, open or closed, and names the line that closed it. `yard search` (below) finds both (D-205-1). A role reads only its own journal; the owner reads any |
| In a full brief | The newest lines of the role, whole, to `journal_max_bytes` (default 4,000), each with its age; then the newest lines written on this session that are not already shown, to `journal_session_max_bytes` (default 2,000). Then "<n> lines left out; `yard journal list --role <r>`" |
| Lifetime | Nothing is deleted and no session tidies it. A line leaves the brief when newer lines fill the budget. It stays searchable |
| Promotion | The self-improvement run reads the period's lines (section 4) and turns what recurs into a lesson or a commitment |

Table `journal`: `id` (shown as `J-<id>`), `role`, `activation`, `session_id`, `ticket`, `topic`, `text`, `at`, `closed_by`.

Until sessions exist (R15), `session_id` is a key for the session the subject would have: `ticket:<id>`, `topic:<id>`, `post:<id>`, or `activation:<id>` for a subject that is its own session.

The journal is a layer of pointers, not a summary. A line's stamps lead to the verbatim source: the session in the store, or that session's log.

Rejected: an entry written for the session at its end or at a compaction, by the session or by a cheaper model. Such summaries keep facts that expire within the hour and miss the ones that matter, because the writer has to guess the later question. Rejected: a window of hours on what a brief shows. The size budget alone bounds it, and a quiet role keeps an old line that still matters. Rejected: asking a session to prune the journal at a size. Pruning deletes on a guess; the budget hides without deleting.

### After a compaction

The harness compacts a session when its context nears `compact_window_tokens` (default 150,000; Claude Code accepts no less than 100,000, so config load refuses a smaller value, and it compacts some way short of the window: at about 70,000 with a window of 100,000). What a compaction keeps word for word cannot be relied on.

Evidence: twelve compactions of one long session on Claude Code. Each of the eleven automatic ones kept the newest 23 to 106 messages, 63 to 83 KB of text, and left 24,000 to 35,000 tokens of context. In a test of four automatic compactions in one headless session (Claude Code 2.1.336), two kept the newest 4 or 5 messages and two kept none. So `restore` supplies the newest part of the session itself.

- Before a compaction, `yard activation compact-note` gives the harness its instruction for the summary: leave out what is between the fixed-state lines, keep the id of every record named, and keep every item the session said it is holding.
- After it, `yard activation restore` prints the brief as it would be built now, with a subject header in place of part 6, and the harness adds that to the session. The header is what the summary loses first, being the oldest: the ticket's id, title, state and done-when list, or a topic's root post, within 4,000 bytes, with the command for the rest. After it come the subject's newest posts, whole, within `restore_posts_max_bytes` (default 12,000), so that the words a session was answering are never only a summary's paraphrase. What the session read or ran in the activation itself is not put back: the journal is where a session keeps what it must not lose, and the rest is in its log.
- `restore` adds a row to `compactions` (`session_id`, `activation`, `at`) and adds one to `sessions.compactions`.

Rejected: relying on the harness to keep the newest part of the session. Rejected: the fixed part only, leaving the rest to be looked up. It is pure pull at the moment the session has lost the most.

### The standing topic with the owner

Each role has one standing topic with the owner, of kind `dm`, opened by `yardd` when the role is configured and never closed. It has one session, which compacts as any other does.

- A post from `owner` to the role with no ticket and no `reply_to` lands in it as a reply. One with a ticket goes to the ticket's session.
- The console's Direct view of a role (console-api.md, `GET /api/direct/{role}`) already shows every topic between the owner and the role that has no piece of work as one stream. It stays that: the standing topic and any topic split from it appear there together. Its composer changes in one way: it always replies in the standing topic, where it replied in the newest open session or started a note before. The console calls a topic a thread; the store and these documents keep `topic` until the commands are renamed.
- A matter that needs more than a few exchanges gets its own topic: the role opens it (issue #66), with the ticket when there is one, and names it in the standing topic. The console's triage places it like any other topic.
- After each compaction of this session, `restore` ends with a line asking the session to open a topic for each matter still open in it and to name those topics in the session.

Rejected: a new session for each message from the owner. A talk of a day would restart cold at every message. Rejected: no split. One session would carry every matter the owner ever raised, and the summary would decide which survive.

### Looking things up

Whatever is not in a session's context can be looked up, and the brief says where.

| Layer | What it holds | How a session reads it |
|---|---|---|
| The store | Posts, decisions, events, tickets, commitments, lessons | The `yard read` commands, `yard search` and `yard query` |
| The journal | Why, and what is held | `yard journal list`, `yard search --kind journal` |
| Session logs | What a session was told, what it wrote, and each command with the first lines of its result | The session log of harness.md section 3: `yard session list`, `show` and `search`, read by the readers that section sets. A journal line's `session_id` leads to the session, whose activations `yard query` lists |

- `yard search <words> [--kind post|decision|journal|lesson|commitment] [--role <r>] [--ticket <id>] [--since <n>h|d]`: full-text search (SQLite FTS5) over the text of those records, newest first, 50 rows unless `--limit`.
- `yard query "<select>"`: one read-only `SELECT` over the tables `yard query --schema` lists: `posts`, `topics`, `decisions`, `events`, `tickets`, `commitments`, `lessons`, `journal`, `activations`, `sessions`, `misses`. It runs on a read-only connection whose authorizer refuses every other statement and table; `tokens` and the identity tables are never listed. At most 500 rows and 5 seconds. Only a role's or the owner's token may run it; a lane's is refused. An authorizer allows or refuses a table and cannot filter rows, so a role's query reads the journal only through the view `journal_own`, which `yardd` defines on that connection as the caller's rows; a read of `journal` that does not come through the view is refused. `yard search` filters journal lines the same way.
- Session logs stay where the harness writes them, readable by the role's Unix user and no other role's or lane's. How long the harness keeps them is a setting of the role's account, raised at install; `yard` copies nothing.

Reason: text stored word for word and searched by the session at the time of the question keeps what a summary written beforehand loses. The store already is such a log. What a role lacked was a free way to query it.

Superseded by harness.md section 3, which keeps a session log in the store and gives its commands; `yard session show` there replaces the row above. As first written: Rejected, for now: an archive that copies session logs into a database of its own, with secrets removed on the way in. The role that wrote a log has already seen what is in it, so removal protects nothing from that role, and a copy widens who can read a transcript. The tokens a role's session sees expire with the activation or within the hour. It comes back if the trial shows roles searching logs often and slowly.

### What the harness must do

| Need | On Claude Code |
|---|---|
| Compact at the role's window | `yardd` sets `CLAUDE_CODE_AUTO_COMPACT_WINDOW` to `compact_window_tokens` on the job |
| Take an instruction for the summary | A `PreCompact` hook runs `yard activation compact-note` |
| Add text after a compaction | A `SessionStart` hook with matcher `compact` runs `yard activation restore` |
| Resume a session by id | The harness layer's resume (harness.md section 1) |

`yardd` writes the hook settings into the directory an activation runs in, a directory it owns for the role. It changes no setting of the role's account.

No session of a role runs on after a compaction without its state put back. On a harness that cannot do the middle two, a session is therefore never compacted on purpose: a session whose last turn read more than half of `compact_window_tokens` is not resumed, and its next activation starts fresh from a full brief. The harness layer's parser reports a compaction, as the session log's `compacted` event (harness.md section 3). An activation whose run shows a compaction that `restore` did not record is stopped with end reason `compacted`, its session is reset, and the subject is started again fresh. If the test below fails on Claude Code, this is the rule there until it passes. What it leaves open: a session that grows from under half the window to past it within one activation can act between the compaction and the stop. The stop is the remedy, and such an activation's writes are listed in the alert that the stop posts to the role.

Tested on Claude Code 2.1.336, in sessions `delegate` started and resumed: an automatic compaction fires mid-session and, before the first reply, on the resume of a session already past the window; the window is read from the environment of each run; both hooks run from the working directory's settings alone, with no prompt; the `SessionStart` output reaches the session; and the `PreCompact` output is added to the summary's instruction.

What the test also showed:
- A resume after the cache lifetime of one hour writes the session's whole context to the cache again: about 25,000 tokens for a session just compacted, and up to the window for one that is not.
- The job record's usage leaves out the compaction's own call. `restore` records the context size before and after from the hook's input, and the cost table reports compactions beside usage.
- A resumed job's reported cost looks cumulative over the session. Every sum in this design is of token usage, except the cost column of `yard activation cost`, which takes one reported cost per session, never one per run (section 6, D-170-1).
- The harness deletes a session's log after a number of days set in the role's account, 30 unless raised at install. A session idle for longer cannot be resumed and starts fresh, as any failed resume does.

## Decided

Each choice this design left open, what was chosen and what was rejected.

1. The build coordinator's role name. Chosen: `coordinator`, a role of its own in config with its own token. Rejected: reusing `switchyard`, which mixes two roles' records in the comparison.
2. Resume. Chosen: every later activation of a session resumes its conversation, whatever its size or age, when the activation before it ended `waiting` or `settled` (section 10; D-172-1). Rejected: resume only within 55 minutes; never resume; resume only under a cap on context.
3. A subject left unsettled. Chosen: one fresh restart, then an alert to the owner. Rejected: an alert at once, which fires on a harness hiccup. Rejected: leaving it for the self-improvement run, which leaves a parked ticket a day.
4. Standing wakes. Chosen: a role sets its own with repeating commitments, under a daily token budget and three other limits (section 2a). Rejected: config only.
5. Who marks misses. Chosen: anyone, the role itself included, with `by` recorded and the two sources reported apart (section 9). Rejected: others only, which loses the misses only the role can see in its own record. Rejected: the role only, which loses what it could not see it lacked.
6. Self-improvement run. Chosen: every 24 hours. Rejected: every 12 hours, at twice the cost on thinner evidence; weekly, which lets a wrong lesson live a week.
7. Who may change lessons. Chosen: the role only; the owner asks by note, and the note is the evidence the role records. Rejected: a console button to retire a lesson. It is one more signed write, and the role does not learn why.
8. Experiment length. Chosen: 1 day of baseline and 3 days of activations (section 9). Rejected: 7 or 14 days each side, which is a month before the other roles can move. Rejected: 1 day each side, which measures cost and nothing the daily run or a 24-hour miss can show.
9. Who may change a charter. Chosen: the owner for `## May decide` and for the authority file every brief carries; for every other part a team decision, proposed by one role and ratified and applied by another, never the charter's own role (section 1). Rejected: the owner for every edit; the role itself.
10. Delegation. Chosen: an activation delegates reading and computing to jobs that cannot write to the store and, until the roles decide otherwise, cannot delegate further; their tokens count against the role's day (section 3). Rejected: no delegation; delegated jobs that write.
11. What a session learns of the role's other sessions. Chosen: a headline for each of their writes at every boundary, and a journal the sessions write as they go (section 10). Rejected: a line for each of the role's decisions of the last 48 hours, which showed decisions only and by age alone; leaving it all to `yard read`.
12. A scope for lessons about ruling. Chosen: `park:<reason>` (section 2c). Rejected: matching a lesson on the commands the role ran in its last activations, which needs a command log and shows the lesson after the mistake, not before.
13. What bounds a session. Chosen: nothing but the harness's compaction, at a window set per role, with the brief put back afterwards (section 10). Rejected: a fresh session once context passes a cap; a fresh session whenever the cache has expired.
14. Where a session's notes go. Chosen: journal lines the session writes itself, shown in a brief as a tail by size. Rejected: an automatic summary at the end of a session or at a compaction; a window of hours; pruning by the session.
15. The owner's talk with a role. Chosen: one standing topic per role, with larger matters split into topics of their own. Rejected: a session per message; one session with no split.
16. Looking up what is not in context. Chosen: search and read-only queries over the store, the journal, and the role's own session logs where the harness keeps them. Rejected, for now: an archive of session logs in a database of its own.
17. What shares a session. Chosen: everything of a role on one ticket when the subject has one, else one topic. Rejected: one session per topic even on one ticket, which splits the role's work on a ticket across sessions that then need each other's state.
18. Which decisions need a second role. Chosen: a major decision is ratified by the role whose area it touches, and a minor one stands with the role that made it (section 2b). Rejected: ratifying all of them; a list as the only test; one role always, with objection afterwards.
19. Who operates lanes. Chosen: flywheel for the product's repos and switchyard for the factory's own, each by its own rules (section 1). Rejected: one operator for every repo.
20. How the roles improve. Chosen: each role's own review, then a stand-up where the reports are read together and a ledger records whether each change helped (section 4). Rejected: one run by one role; separate runs with nothing shared; changes that take effect before the stand-up.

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

### R2. Lessons, misses, session usage and the role sheet

Done when:
- [ ] A migration adds `lessons`, `lesson_scopes`, `misses` and `session_days` (columns as in sections 2c, 9 and 6).
- [ ] `yard lesson add|rescope|retire|list` and `yard miss` exist with the flags of sections 2c and 9; `--kind`, `--scope` and `--evidence` are required on `add`; an unknown scope form, `always` combined with another scope, evidence that does not exist, and a `command` lesson with no code span are each refused.
- [ ] `add` or `rescope` to `always` past `lessons_always_max_bytes` is refused with an error naming the budget, its value and the current size; a test shows the refused write leaves the store unchanged.
- [ ] `--replaces` and `rescope` retire the old lesson in the same transaction, with a test of two concurrent replaces of one lesson.
- [ ] `yard lesson list --subject <kind>:<id>` shows the matched lessons in the order and cut of section 2c.
- [ ] `yard session record` exists (section 6); recording a day twice replaces the row.
- [ ] `[roles.<name>]` config exists with `commitments_cap`, `lessons_always_max_bytes` and `lessons_matched_max_bytes`; unknown keys are a config error.
- [ ] `GET /api/roles/{name}` returns `lessons` (fields as in section 2c), `lessons_changed_7d` and `commitments`; the fixtures and `console/check.sh` are updated.

Depends on: R1 (commitments in the sheet).

### R3. Post, topic and time triggers

Done when:
- [ ] Triggers `post:<kind>`, `post:<kind>:<ticket>`, `topic:<id>:closed`, `at:` and `in:` are parsed; `in:` is stored as `at:`.
- [ ] Post and topic triggers fire in the store call that writes the post; time triggers fire on the dispatcher's tick, each once, with a test using the fake clock.
- [ ] `add` with a past time or on a closed topic is refused.

Depends on: R1, issue #66.

### R4. Brief assembly

Done when:
- [ ] `[roles.<name>]` gains `charter`, `charter_max_bytes`, `model`, `effort`, `commitments_max_bytes`, `subject_max_bytes`, `decisions_max_bytes` (default 6000), `brief_max_bytes`; a charter over its cap fails config load; part budgets summing past `brief_max_bytes` fail config load, naming the budgets and the sum.
- [ ] A migration adds `reach`, `repo`, `doc`, `doc_ticket` and `replaces` to `posts` (section 2b); contracts.md lists them.
- [ ] `yard post --kind decision` takes `--reach`, `--repo`, `--doc`, `--doc-ticket` and `--replaces` with the rules of section 2b. A `repo` decision with no `--doc-ticket` files the document ticket in the post's transaction; a test shows a refused post files no ticket.
- [ ] `GET /api/roles/{name}` returns `repo_decisions` (section 2, "What the owner sees"), with the fixture and the role sheet showing a `lapsed` one.
- [ ] Part 8 renders the factory's state within `factory_max_bytes`; a `ticket` decision takes `--replaces` and the replaced one leaves every brief.
- [ ] Part 8 in R4 carries what the store holds: tickets running with step (as the position fold places it) and host, parked tickets with reason and age, each repo's main as `red` or `green`, each host's lanes and builds in use of its caps, and blocker edges. Open wait conditions and the names of a red main's failed checks are stored by P2 (parks.md), not by R4; P2's factory lines gain them.
- [ ] Part 8 shows what the store holds at R4; park takers arrive with parks P1 and wait conditions with parks P2.
- [ ] Test: part 7 carries the same-ticket decisions, then those on tickets joined by a blocker edge, then the live `repo` decisions of the subject's repo newest first; a decision whose document ticket gets `merge.done`, or that is replaced, leaves it; a `lapsed` one stays; a `repo` decision of another repo is absent. A `repo` decision that names the subject's ticket is not in the same-ticket group, and is absent once its document ticket has `merge.done`. A `post` subject with no ticket whose post is a `repo` decision gets that repo's live `repo` decisions.
- [ ] `briefs/activation.md` exists, under 6,000 bytes by test, and states what an activation posts and that it posts no status (section 3).
- [ ] `yard activation brief --role <r> --subject <kind>:<id>` prints the brief in the parts, order and cuts of section 6, for subject kinds `topic`, `post`, `park` and `due`, with the matched lessons of section 2c and, for a returning subject, the block of section 3 "A returning subject". It records nothing.
- [ ] Test: briefs for two different subjects of one role share their first `stable_bytes` bytes exactly, and differ after; adding a commitment or a matched lesson does not change the stable part; adding an `always` lesson does.
- [ ] Test: with 200 open commitments, 200 matching lessons, a topic of 500 posts, 50 decisions on the ticket and 50 live `repo` decisions in its repo, every part stays within its budget, each cut part ends with its "left out" line and the right count, and the brief stays within `brief_max_bytes`. The same store gives the same bytes twice.
- [ ] Test: matched lessons order by `last_applied_at` newest first, never-applied after by newest added, then id.
- [ ] Part 7's "<n> decisions left out" counts every live decision that qualified for the same-ticket and joined groups and is not shown, whether a cap (10, 5) or the budget cut it. `yard read --decisions --ticket <id>` returns both groups, so the count can be read back; a major decision its ratifier has not ratified is in neither, and a minor decision is in them from the moment it is recorded. The footer names one command per ticket whose decisions were left out, `yard read --decisions --ticket <id>`, with that ticket's count: the subject first, then each joined ticket in the joined group's order. A ticket with nothing left out has no line. When the lines would not fit the part's budget, the footer keeps as many as fit, the subject's first, and ends with one line, never cut, that names how many more tickets and decisions were left out and `yard read --decisions --ticket <subject>`. That line is "<n> decisions left out on <k> more tickets; `yard read --decisions --ticket <subject>`": its space is reserved before any per-ticket line is placed, and when not even the subject's line fits beside it, it is the footer alone and counts every ticket. The listed counts and its count sum to every decision left out. `yard ticket show` is not named: it prints only a ticket's open blockers, while the joined group takes blocker edges in both directions; `yard read --decisions --ticket <subject>` prints every decision left out, each with its ticket.
- [ ] R4 adds no `activations` table. The returning-subject block and part 8's last 10 activations read through one store function that returns nothing until R5; a test covers the empty case.

Depends on: R1, R2.

### R5. Activations start and end

Done when:
- [ ] A migration adds `activations` (columns as in section 3) and `tokens.activation_id` when the identities tokens table exists.
- [ ] `yardd` queues an activation for each subject event in section 3's table for a role with `activations = true`, including a `note` from `owner` to the role, and starts it as job kind `activation` on `[service] host` through the job runner, with `YARD_ACTIVATION` set.
- [ ] Moving an activation to `running` sets `last_applied_at` and `last_applied_activation` on every lesson in its brief and fills `lessons_applied` and `lessons_left_out`, in one transaction.
- [ ] The rules of section 5 hold: one per subject, one per ticket, `max_parallel`; a test shows two parks on one ticket run in turn and two tickets run together.
- [ ] End reasons are recorded from the store at job end; one restart after `unsettled`, `timeout` or `failed`, then an alert. (It went to `owner` as built; console-api.md Amendment 15 and its ticket 50 send it to a role.)
- [ ] The rules for starts and stops of section 3 hold, with a test each: `yard activation stop` ends `stopped` with no restart and no alert, and a later event on the subject starts an activation; the cap counts a UTC day, a blocked start runs when the day turns, three blocked starts give one alert, and an owner's note starts past the cap; a park starts one activation and a post in its topic starts no second; a `wake_on` match settles on a clean exit.
- [ ] `activation_max_minutes` and `max_tokens_per_day` hold, with tests on the fake runner and clock.
- [ ] `yard activation list|show|start|stop` exist.
- [ ] `yard topic attach|detach` exist with the rules of section 8; a test shows a reply in an attached topic starts no activation, and one after the heartbeat goes stale does.
- [ ] A fired commitment now also starts a `due` activation.
- [ ] The store function behind the returning-subject block and part 8's last 10 activations (R4) reads `activations`. Test: a park on a ticket with two earlier ended activations carries both rows and the newest final text, cut at 1,500 bytes; the stable part is unchanged.
- [ ] Each activation records its brief's `stable_bytes` and `stable_hash`; a test shows two activations of one role on different subjects record the same ones.
- [ ] End-to-end tests on fakes: a topic opened to the role starts an activation whose fake job replies and closes it, and the row ends `settled`; a `note` from `owner` starts a `post` activation whose reply settles it.

Depends on: R4, R3, worker W1.

### R6. Usage per activation and the cost table

Done when:
- [ ] `tokens_in`, `cache_read`, `cache_write`, `tokens_out` and `wall_ms` are filled from the job record at end; NULL when the record lacks a field. If `delegate` does not record cache counts, the `delegate` change lands first.
- [ ] `yard activation cost` exists and shows each day's `session_days` row beside the activations.
- [ ] `GET /api/roles/{name}/activations` returns section 6's table, with a fixture and the role sheet showing it.
- [ ] `yard activation cost` shows the cost column of section 6, one figure per session, with the count of runs that recorded no cost. The ticket runs one real job, resumed once, on each harness a role's `model` names, and writes into section 10 whether that harness's resumed `cost_usd` is cumulative or per run. Tests with the fake runner cover the handling of each shape observed.
- [ ] `posts.activation` is stamped from the token's `activation_id`, and contracts.md lists it. `yard activation cost` counts, per day, the role's stamped `note` posts with no `reply_to`. Only `yard activation cost` shows this count here; the API field, the fixture and the role sheet for it wait for a console ticket (D-170-1).

Depends on: R5, R2.

### R7. Resume and the decision guard

Done when:
- [ ] A reply in a topic whose last activation ended `waiting` resumes that activation's session through `delegate resume` with the posts since, however long ago it ended; when the job cannot be resumed, a fresh activation; `resumes` is set either way. There is no cap on the context a session is resumed with.
- [ ] `seen_at` is set at brief time and moved by `yard read --decisions`; `yard post --kind decision`, `yard answer` and `yard settle` from an activation are refused when the role recorded a decision on the same ticket after `seen_at`, listing them.
- [ ] `yard read --decisions --repo <r>` exists; every form of `yard read --decisions` prints the `repo` decisions recorded after `seen_at` in any repo, marked new. A `repo` decision from an activation is refused when any role recorded a `repo` decision in that repo after `seen_at` (section 5).
- [ ] A new park on a ticket resumes the session of the role's last activation on it that ended `waiting` or `settled`, with the park as the prompt; a park activation that opened a topic to another role ends `waiting`, and that role's reply resumes it. Tests show both.
- [ ] Tests: a reply 5 hours later resumes; one whose job cannot be resumed starts fresh with the earlier final text in its brief; the refused decision succeeds after the read; a `repo` decision is refused after another role's `repo` decision in the same repo and allowed after one in another repo; a `yard read --decisions --ticket <id>` shows the other role's `repo` decision and the retry then succeeds.

Depends on: R5.

### R8. The self-improvement run

Done when:
- [ ] A migration adds `refusals`; every `yard` command `yardd` refuses from an activation writes a row.
- [ ] `[roles.<name>]` gains `improve_every_hours` and `improve_brief_max_bytes`; input budgets of section 4 summing past `improve_brief_max_bytes` fail config load.
- [ ] `briefs/improve.md` exists and states the inputs, the writes allowed, the evidence rule, that a defect becomes a ticket and not a lesson, and that a charter change is only proposed.
- [ ] Every `improve_every_hours`, `yardd` starts one `improve` activation per moved role, with the inputs, order, budgets and "left out" lines of section 4.
- [ ] Test: a period with 300 activations, 100 refusals, 60 owner notes and 200 lessons gives an `improve` brief within `improve_brief_max_bytes`, each input within its budget, with the right "left out" counts.
- [ ] The inputs include the role's repeating commitments, each with its fire count, tokens and fires that ended with no write; and the role may run `yard miss` on its own posts, recorded with itself as `by`.
- [ ] The inputs include the role's live `repo` decisions, same-document pairs of `repo` decisions and the recurring `ticket` decisions of section 4, input "Reach".
- [ ] Test: two owner notes with the same text in the 7-day window both appear; overlapping no-ticket decisions of the role are listed; two `repo` decisions naming the same document are listed as a pair; two `ticket` decisions on different tickets sharing 8 words are listed and two sharing 7 are not.
- [ ] A ticket filed by an `improve` activation records the activation and shows the label `improve` in `yard ticket list` and on the console.
- [ ] Under identities enforcement, the `improve` token permits only the writes of section 4; a test shows `unpark` refused, a topic to `owner` allowed and a topic to another role refused (R10 adds the one exception, a proposed charter edit).
- [ ] Its report post is the next run's input.
- [ ] Once R14 has landed, the inputs include the role's journal lines of the period within 8,000 bytes; whichever of R8 and R14 lands second adds it. An `improve` token may run `yard journal add`, `list` and `show`.

Depends on: R5, R2, R9, issue #66 (topics).

### R9. Repeating commitments

Done when:
- [ ] `yard commitment add --repeat` takes only the repeating triggers of section 2a (`*` for the ticket, `post:<kind>` other than `post:due`, `every:<n>h|d`), refuses any other with an error listing the allowed forms, and is refused for a role with no `max_tokens_per_day`, for `every:` under one hour, and past 10 repeating commitments per role, each error naming the limit.
- [ ] A repeating commitment fires on every match, writes a `due` post each time and stays `open` until `drop`; `yard commitment done` on it is refused, naming `drop`; `post:due` is refused as its trigger and a `due` post matches no commitment; an activation started by a fire ends `settled` unless it timed out or failed; `every:` fires on the dispatcher's tick and survives a restart of `yardd` without a double fire.
- [ ] The role sheet and `GET /api/roles/{name}` list repeating commitments with fire count and tokens of the activations they started.
- [ ] `yard miss` accepts the role's own token on its own posts; `GET /api/roles/{name}/activations` returns `misses_by_role` and `misses_by_others` per day, counting only misses with a `post_id`, and the System tab and `yard activation cost` show both columns.
- [ ] `commitments` has `repeat` and `fires`; `GET /api/roles/{name}` returns `repeat`, `fires` and `tokens` for each commitment and the role sheet shows them.
- [ ] Tests on the fake clock: an `every:1h` commitment fires three times in three hours and once after a restart that spans a tick; the eleventh `add --repeat` is refused; a role with no budget is refused.

Depends on: R3, R5.

### R10. A charter changes by a ratified team decision

Depends on: R5, R8.

Done when:
- [ ] `yard role charter apply <role> --decision <id>` applies the decision's unified diff to the role's charter file and appends `charter.changed` {`role`, `by`, `decision`, `bytes`} with the old text.
- [ ] It is refused, writing nothing and naming the reason, when: the decision is not ratified; the ratifier is the proposer; the ratifier is the charter's own role; the caller is not the ratifier (the proposer, the charter's own role and a lane are each tested); the diff does not apply cleanly; the result is over `charter_max_bytes`; the diff adds, removes or changes a line in the section `## May decide` or its heading.
- [ ] A charter with no `## May decide` section fails config load, naming the role.
- [ ] `briefs/improve.md` says a proposed charter edit is a decision post to the other roles, and to `owner` only when it touches `## May decide`. The `improve` scope allows that post and still refuses any other post to another role; a test shows both.
- [ ] The defaults of `brief_max_bytes` and `improve_brief_max_bytes` rise to 90112 and 139264.
- [ ] `[roles] authority` names the authority file and `authority_max_bytes` caps it; config load fails when it is missing, over the cap, or pushes a role's budgets past `brief_max_bytes`. Every brief, the `improve` brief included, carries it whole before the charter. `yard role charter apply` cannot write it.
- [ ] `briefs/activation.md` says the authority file wins over a charter, and no longer tells a role to propose a standing rule to the owner.
- [ ] Tests: one per refusal; an applied edit is in the next `yard role brief`; an edit by the owner to the file is picked up without a restart, as config reload does today.

### R11. An activation delegates

Depends on: R5, R6.

Done when:
- [ ] `briefs/activation.md` drops "Do not delegate further" and says: delegate wide reads and test runs; a delegated job does not delegate (the one line that sets the depth) and does not write to the store; every write is the activation's own.
- [ ] A job an activation starts has `YARD_ACTIVATION` and `YARD_DELEGATED=1` and no `YARD_TOKEN`. With `YARD_DELEGATED` set the CLI refuses every write and allows reads; tests show a write refused with a valid token file present for the user, and a read allowed.
- [ ] `activations` gains `delegated_jobs` and `delegated_tokens`, filled at the end from the job records carrying the activation's id; `max_tokens_per_day` counts them. The `delegate` tag and `delegate list --tag` land first.
- [ ] `yardd` starts every activation with `DELEGATE_TAG=activation:<id>` and `DELEGATE_NO_FIBER=1`; `delegate` refusing a `fiber/*` route under that switch lands first, in its own repo.
- [ ] At an activation's end `yardd` stops its jobs still running; a test on the fake runner shows it.
- [ ] `yard activation cost` reports delegated tokens beside the activation's own.

### R12. The `park:<reason>` scope, and a role's decisions by command

Done when:
- [ ] `yard lesson add|rescope` take scope `park:<reason>`; an unknown reason is refused, naming the reasons; a lesson with it is rendered for a park of that reason and no other subject.
- [ ] `yard read --decisions --by <role> [--since <n>h|d]` lists the decisions the role recorded, newest first. `--for <role>` keeps its meaning, the owner's answers to that role's questions.
- [ ] R12 builds no brief part for the role's own recent decisions; R14 and R15 carry what replaced it.

### R13. Measures of ruling quality

Depends on: R6.

Done when:
- [ ] `yard activation cost --quality [--role <r>] [--day <d>]` prints, per day: the median review rounds after the role's `answer` or `unpark`, each counted to the ticket's next park, merge or close, with a span still running left out, listed as open and counted again 7 days later (section 9); the role's decisions replaced by another role or the owner, by a `replaces` link within 7 days, and beside it those the role replaced itself; owner answers that replace a role's decision. Each row lists the decision ids it counted.
- [ ] The same three figures are computed for a long session's day from the store, so the baseline day and the activation days are read by one command.
- [ ] The rounds figure leaves out the first round after each answer.
- [ ] Tests on a fixed store for each figure, including a decision replaced on day 8, which is not counted, and one the role replaced itself, which is counted only as a correction.

### R14. The journal

Done when:
- [ ] A migration adds `journal` (section 10); contracts.md lists it.
- [ ] `yard journal add --text <s>` from an activation writes a line stamped with role, activation, session, ticket or topic and time; over 400 bytes is refused; `--closes J-<id>` closes a line of the same role, and a closed line is in no brief; it wakes nobody and writes no post or event the board shows.
- [ ] `yard journal list` and `yard journal show` exist with the filters of section 10; a role's token reads only its own lines, the owner's any.
- [ ] A full brief carries the journal part in place of part 7a: the role's newest lines whole within `journal_max_bytes` (default 4000), each with its age, then this session's lines not already shown within `journal_session_max_bytes` (default 2000), then the left-out line with its count. `decisions_own_max_bytes` is removed.
- [ ] `briefs/activation.md` names the four moments to write a line and the two rules of section 10, and stays under 6,000 bytes.
- [ ] `yard activation cost` reports, per day, journal lines per activation and the count of activations that wrote none.
- [ ] Tests: a line written on one ticket is in the next full brief of another session of the role and not in another role's; 200 lines stay within both budgets; an old line on this session shows in the second list when the first has no room for it.

Depends on: R5.

### R15. Sessions, boundary prompts and headlines

Done when:
- [ ] A migration adds `sessions` and `activations.session_id`; each activation gets its session by the table of section 10; activations of one session run one at a time.
- [ ] A session's later activation resumes its conversation through `delegate resume` with the boundary prompt of section 10: the fixed part when `fixed_hash` changed, what is new on its subject, what changed since `shown_seq` (headlines, decisions of part 7 by any role, matched lessons), the factory now, the ask. `seen_at` is set when it is built. Every prompt stores the sequence number it read the store at as `shown_seq`.
- [ ] Headlines follow section 10: the kinds listed, the order, 150 bytes each, `headlines_max_bytes` (default 3000), and the left-out line. A full brief carries them without journal lines. `yard read --by <role> --since <time>` lists what the line names.
- [ ] A session starts a new conversation from a full brief only when resume fails, the role's `model` changed, or after `yard session reset`; `resumes` is set either way.
- [ ] A fired commitment with no ticket gets a session per firing. No session is reset because a ticket's pull request changed. A boundary prompt opens with the time since the session last ran and the re-read line, and lists corrections ahead of headlines, never cut.
- [ ] `yard session list [--role <r>]` and `yard session show <id>` exist; `show` prints the session's activations and the path of each session log. Replaced by the commands of harness.md section 3 (H8, D-222-1): `list` and `show` read the session log's runs, and a session's activations are read through `yard query`.
- [ ] Tests: a decision by another session of the role on a joined ticket is the first headline of the next boundary prompt; twenty replies to `all` in a topic of three since the role last ran are twenty lines in its boundary prompt, and the one that tags it is whole; a write made while the session's activation was running is in its next boundary prompt; a `repo` decision by another role recorded while the session was idle is in it whole; a reply is not a headline; a changed charter reaches a resumed session whole and once; a session reset starts fresh with the returning-subject block.

Depends on: R7, R14.

### R16. Compaction with state put back

Done when:
- [ ] `[roles.<name>]` gains `compact_window_tokens` (default 150000); `yardd` passes it to the harness on every activation job.
- [ ] `yard activation compact-note` prints the summary instruction of section 10; `yard activation restore` prints the brief as built now with the subject header of section 10 in place of part 6, then the subject's newest posts within `restore_posts_max_bytes` (default 12000), with the fixed part between its two lines, and records the compaction with the context size before and after from the hook's input. `compact_window_tokens` under 100000 fails config load.
- [ ] `yardd` writes the harness's hook settings into the role's activation directory so that both commands run at a compaction; it changes no account setting.
- [ ] An activation whose transcript shows a compaction that `restore` did not record is stopped with end reason `compacted`, its session is reset and the subject starts again fresh. With `compaction_hooks = false`, a session whose last turn read more than half the window is not resumed.
- [ ] `yard activation cost` reports, per day, compactions per session, wakes after the cache lifetime with the cache-write tokens of each, price-weighted tokens by kind of session, and the median time from a park to the role's answer.
- [ ] Tests, with a stub harness: `restore` output equals a fresh brief of the same store with the subject header in place of part 6; a commitment added after the session started is in it; the fixed part is byte-identical to the one in the first brief; a compaction is counted once.
- [ ] A recorded run on the real harness, attached to the ticket, shows both hooks firing in an activation and the restored text in the session after an automatic compaction.

Depends on: R15.

### R17. The standing topic with the owner

Done when:
- [ ] `yardd` opens one topic of kind `dm` per configured role; it cannot be closed, and a second is refused.
- [ ] A post from `owner` to a role with no ticket and no `reply_to` lands in that topic as a reply and starts or resumes its session; one with a ticket goes to the ticket's session.
- [ ] After a compaction of a `dm` session, `restore` ends with the line of section 10 asking for open matters to be split into topics.
- [ ] The console's Direct view of a role shows the standing topic's posts in its stream, and its composer always replies in the standing topic; console-api.md's text for the composer is changed to match. A topic the role opened from it is placed by triage like any other.
- [ ] Tests: two owner notes an hour apart are two activations of one session; a note with a ticket is not in the standing topic.

Depends on: R15, R16.

### R18. Search and query over the store

Done when:
- [ ] `yard search` exists with the filters of section 10, over an FTS5 index of posts, decisions, journal lines, lessons and commitments that is updated in the same transaction as each write; a migration builds it for existing rows.
- [ ] `yard query "<select>"` runs one `SELECT` on a read-only connection with an authorizer that allows only the listed tables; any other statement, a second statement, `tokens` or an identity table is refused with the reason. 500 rows and 5 seconds are enforced.
- [ ] `yard query --schema` prints the listed tables and their columns.
- [ ] A lane token is refused both commands. A role's query reads journal lines only through the view `journal_own`, defined on its connection as the caller's rows; `SELECT` on `journal` itself is refused, and a test shows a join or subquery cannot reach another role's lines.
- [ ] `briefs/activation.md` names the three layers of section 10 and one example of each command.
- [ ] `yard activation cost` reports, per day, the searches and queries a role ran and how many returned no rows, and its runs of `yard session show`.
- [ ] Tests: an `INSERT`, a `PRAGMA`, an `ATTACH` and a read of `tokens` are each refused; a search finds a journal line by a word in its text; a query past 5 seconds is stopped.

Depends on: R14.

### R19. Minor and major decisions

Done when:
- [ ] `yard post --kind decision` takes `--major`; `yardd` sets it on a `--reach repo` decision and on one whose body is a charter diff; a major decision with no `--to` role, or addressed to its own author, is refused.
- [ ] A reply to a major decision whose first line is exactly `RATIFIED <id>` is recorded as its ratification only from the role it is addressed to; from any other role, the author or a lane it is refused. `OBJECTION <id>` is recorded from any role but the author and never from a lane. A bare `RATIFIED <id>` is accepted, and lines below it are stored as its conditions.
- [ ] Until ratified, a major decision is in brief part 7 under "awaiting <role>" and in no lane's Amendments, and the decision it replaces stays live; an objected one is in neither until replaced. A minor decision is in both from the moment it is recorded. A major decision starts an activation of its ratifier and makes it owe a reply.
- [ ] The default ratifier of section 2b is applied when `--to` is left out of a major decision; a charter edit addressed to its proposer or to the charter's own role is refused.
- [ ] `yard activation cost` prints the GitHub API budget left for each App as of `yardd`'s last call.
- [ ] An objection to a minor decision leaves it in force and makes its author owe a reply; a second objection from the same role addresses the third role.
- [ ] A decision whose first line is not `Read at <12-hex sha>.` or `Read at: none.` is refused from an activation.
- [ ] `briefs/activation.md` states the two kinds, the reply forms and the `Read at` line, and stays under 6,000 bytes.
- [ ] `yard activation cost --quality` adds, per role and day: objections to its decisions, ratifications with conditions, and major decisions replaced after an objection.
- [ ] Tests: one per refusal; a `RATIFIED` from a role the decision is not addressed to is refused; a `repo` decision is not in a lane's Amendments until ratified, and the one it replaces is until then; a ratified decision is never listed by `yard read --decisions --for <role>` as an owner's answer.

Depends on: R5, R13.

### R20. The stand-up and the ledger

Done when:
- [ ] The `improve` runs of the moved roles start at one tick. A lesson command from an `improve` activation writes a `proposed` row in `lesson_changes` and changes no lesson.
- [ ] `yardd` opens the `standup` topic by the rules of section 4, with the root's parts and the missing-role line, and starts one `standup` activation per role but the chair, then the chair's after they end or `standup_wait_minutes`.
- [ ] `OBJECTION <id>` and `WITHDRAWN <id>` on a proposed change are recorded; an objection starts one activation of the proposer and then one of the objector, and no more.
- [ ] The close applies every proposed change with no standing objection and drops the rest, in one transaction; a dropped change is listed in the proposer's next `improve` brief.
- [ ] A migration adds `ledger`; `yardd` adds a row at a stand-up's open for each proposed change, each charter edit applied since the last and each ticket an `improve` run or a stand-up filed, and the close sets each row's `state`. `--figure` takes the names of section 4, the three per-repo figures included, and the root lists them; `--too-few` puts an entry due again. `yard ledger measure`, `yard ledger outcome` and `yard ledger list` exist; only the chair may run the first two.
- [ ] An entry past `check_after` is in the next stand-up's root with its figure then and now.
- [ ] The chair's summary is one `report` post to `owner` of at most 600 bytes, which makes the owner owe nothing.
- [ ] `briefs/standup.md` exists and says, in the words of section 4, that ending with no write is the usual end.
- [ ] `[roles] standup_chair` and `standup_wait_minutes` exist; a chair that is not a configured role fails config load. With fewer than two moved roles no stand-up opens and lesson changes apply at the run's end.
- [ ] Under identities enforcement a `standup` token permits only a reply in its topic, and the chair's also the ledger commands, the summary and the close; a test shows `unpark` refused.
- [ ] `yard activation cost` reports the stand-up's tokens per day apart from the `improve` runs'.
- [ ] Tests: an objected lesson is in no brief after the close and an unobjected one is; a withdrawn objection lets the change apply; a role that writes nothing ends `settled`; a missing role's changes are in the next stand-up.

Depends on: R8, R19, issue #66 (topics).

## Amendment 2026-12-09: adding and removing a role

Adding a role today is an edit to `yard.toml`, a charter file placed beside it and a restart of `yardd`. Removing one is the same in reverse, with the role's tokens revoked by hand. Two commands do each in one step. They need `yard config reload` (settings.md ticket 3).

### Where an added role lives

| Thing | Rule |
|---|---|
| The directory | `roles.d`, beside `yard.toml`, owned as `yard.toml` is |
| A role's table | `roles.d/<name>.toml` holds the keys of one `[roles.<name>]` table (section 1, Config), with no table header. The file's name is the role's name |
| A role's charter | `roles.d/<name>.md`. The file's `charter` key names it |
| Load | Config load reads `yard.toml`, then each `roles.d/*.toml` in name order. A role is the same to every reader whichever place holds it |
| A name in both places | Fails the load, naming the role and both paths |
| Kind of setting | Kept, in the sense of settings.md: the files only, written by admin, in force at a reload |

`roles.d` is the one place a role's table lives. `[roles]` itself, with `standup_chair`, `authority` and the other keys that are no role's, stays in `yard.toml`.

### The roles already in `yard.toml` move

The move is a hand edit, done once per role at the deploy of ticket R21. No command does it: it happens five times and never again.

| Step | Rule |
|---|---|
| Until the move | A `[roles.<name>]` table in `yard.toml` still loads, so a `yardd` that reads `roles.d` can be deployed first. Each such table prints one warning at load, naming the role and the path it moves to |
| The move | Admin cuts the table's lines from `yard.toml` into `roles.d/<name>.toml`, without the header, moves the charter to `roles.d/<name>.md` and sets `charter` to it. Then `yard config reload`, which checks the whole config first and changes nothing when it fails |
| The role | The same role: its name, tokens, memory and sessions are untouched. The reload's `config.reloaded` is the record |
| The end of the old form | A later release refuses a `[roles.<name>]` table in `yard.toml`. Not in R21 |

`yard.example.toml` and `deploy/INSTALL.md` show roles in `roles.d` only, and INSTALL.md gives the move's steps.

### `yard role add`

```
yard role add <name> --charter <file> --model <name> --max-tokens-per-day <n>
```

Admin only. A role, a lane and the owner's console are refused.

| Step | Rule |
|---|---|
| The name | 1 to 32 bytes of `a-z`, `0-9` and `-`, starting with a letter. Refused: a configured role's name, and `owner`, `admin`, `yardd`, `all`, `lane`, `worker` and `review` |
| The charter | Copied to `roles.d/<name>.md`. It is checked as any charter is: its size against `charter_max_bytes`, and its `## May decide` section |
| The model | A model name the file's `[models]` lists or pool hold. It becomes the role's `model` |
| The cap | `max_tokens_per_day`, required: a role that starts by itself has a limit from its first day |
| Every other key | Left out of the file, so it takes its default: `activations` on, `parks` and `wake_on` empty |
| The check | The whole config is loaded with the new files. A failure removes both files, changes nothing and prints the load error |
| The reload | As `yard config reload`. The role is in force when the command returns |
| The record | `role.added` {`name`, `by`} |

No token is issued. An activation gets its own, bound to it, as every role's does (identities.md). A long session for the role needs `yard token issue`, unchanged.

From the reload the role can be addressed and tagged, a post to it starts an activation, and the console lists it under Direct with a derived mark (console-api.md Amendment 23). It takes no park and gets no alert until a config edit says so.

### `yard role remove`

```
yard role remove <name>
```

Admin only.

| Step | Rule |
|---|---|
| Which roles | One whose table is in `roles.d`. A role still in `yard.toml` is refused, with a line saying to move its table to `roles.d` first |
| Refused while | The role has a running activation, is the taker of an open park, or holds an open commitment. The refusal lists them |
| The check | The config is loaded without the role's files. A failure (a stand-up chair, an alert or a report owner that names the role) changes nothing and prints the load error |
| The files | Both move to `roles.d/removed/`, named `<name>-<ms>.toml` and `<name>-<ms>.md`. Nothing is deleted |
| Tokens | Every live token of the role is revoked |
| Open topics | Each open topic addressed to the role is closed by `yardd`, with a `closed` post saying the role was removed |
| The reload | As `yard config reload` |
| The record | `role.removed` {`name`, `by`, `tokens_revoked`, `topics_closed`} |

The role's posts, decisions, lessons and journal stay in the store under its name. A post to the name is refused as one to any name that is not a role. The console drops its Direct row; its threads stay in search.

A role added again under a removed name is the same role to the store: its lessons and journal are in its briefs again.

### Rejected

- Leaving the first roles in `yard.toml`. Two homes for one kind of thing means two ways to remove a role and a rule for which applies.
- A command for the move. It would run five times, and it would either rewrite `yard.toml` or leave half the move to a hand edit anyway.
- Rewriting `yard.toml` by program. The file is edited by hand and carries comments that say why a value is what it is. A program that rewrites it loses them or needs an editing parser yard does not have.
- Roles in the store, added by a write. A role's rights are kept settings so that no role can grant itself one (settings.md); a store row any role's command can reach is the wrong place for them.
- A role adding a role. The charter's `## May decide` is the owner's text (section 1), and a new role is a new one.
- Issuing a standing token at `add`. An activation does not use one, and a token nobody holds is a credential with no owner.
- A default for `max_tokens_per_day`. Any figure is a guess at spend for a role nobody has run yet.

### Contract changes

| Where | Change |
|---|---|
| contracts.md Configuration | `roles.d/<name>.toml` and `roles.d/<name>.md`; the load order; the refusal of a name in both places |
| contracts.md commands | `yard role add`, `yard role remove`, their refusals |
| contracts.md events | `role.added`, `role.removed` |
| settings.md | `roles.d` is a kept setting |

### R21. `yard role add` and `yard role remove`

Depends on: settings.md ticket 3 (`yard config reload`).

Done when:
- [ ] Config load reads `roles.d/*.toml` after `yard.toml`; a role there behaves as one in the file (test: a brief, an activation start and the console's Direct list each see it). A name in both places fails the load, naming both paths.
- [ ] `yard role add` writes the two files, checks the whole config, reloads and appends `role.added`. A failed check leaves no file. Tests: each refused name; a charter with no `## May decide`; an unknown model; a missing cap; a caller that is not admin.
- [ ] After `add`, with no restart: a post to the role is accepted and starts an activation, a tag of it is accepted, and `GET /api/home` lists it under Direct (test).
- [ ] `yard role add` issues no token (test: the tokens table is unchanged).
- [ ] `yard role remove` moves the files, revokes the role's tokens, closes its open topics, reloads and appends `role.removed`. Tests: each refusal with its list; a role in `yard.toml`; a config that names the role elsewhere; a revoked token is refused on its next use; a post to the removed name is refused.
- [ ] A role added again under a removed name has its earlier lessons in its next brief (test).
- [ ] A `[roles.<name>]` table in `yard.toml` loads with one warning naming the role and `roles.d/<name>.toml` (test).
- [ ] A role's table moved by hand from `yard.toml` to `roles.d`, then reloaded, loads to the same role config, and the role's tokens, lessons and open sessions are as they were (test).
- [ ] `yard.example.toml` holds no `[roles.<name>]` table, and `deploy/INSTALL.md` shows a role in `roles.d` and the steps of the move.
- [ ] contracts.md and settings.md carry the table's rows.
