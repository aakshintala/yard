## 4. The self-improvement run

Every `improve_every_hours`, `yardd` starts one `improve` activation per moved role, all at the same tick, and then a stand-up of the roles (below).

Timing is by the clock, with nothing stored.
A role's run is due at each hour since the epoch that its `improve_every_hours` divides; `0` turns it off.
At start `yardd` runs a missed one: a role whose last `improve` activation started before its latest due time gets one, once: a run queued before a due time that started after it is not missed.
The run ends `failed` on any exit but a clean one, even after it posted its report.
A role with no activation yet gets none.
The run ends `settled` only when it posted its report; a clean exit with none is `unsettled`, and is resumed once in its own session with the line of section 3 (D-1074-1).
Its job is to make the role's next day cost less and go wrong less.
It also keeps the cross-subject awareness a long session had: it is the one activation that sees all of the role's subjects at once.

A role handles 40 to 80 subjects a day (Evidence).
The run cannot re-read them, and it does not try.
`yardd` aggregates first, and the run reads what went wrong, what the owner said, and what it cost.

### Inputs

For the period since the last run: from the start of the role's last `improve` activation that ended with a report, to now, at most 7 days.
A failed or timed-out run does not count.
With no such run the period starts at the role's first activation, at most 7 days back, and the last-report input is "No earlier report."

Each input has a byte budget.
Items are rendered whole in the stated order until the budget is reached; the rest are replaced by the line "<n> left out; `yard improve inputs --role <r> --input <name>`".
That read command prints the named input whole for the current period, with no budget.
`<n>` counts items as rendered: groups for refusals, pairs for the pair inputs, rows for the rest.

| Input | Order | Budget (bytes) |
|---|---|---|
| `briefs/improve.md`: what the run does and may write | Fixed | 6,000 |
| The charter, so a proposed edit can quote it exactly | Fixed | `charter_max_bytes` |
| The owner's words: every `post` and `answer` from `owner` to the role in the last 7 days, each cut at 1,000 bytes, those in the period marked new. A post names a role when the role is its addressee, is in its tags, or wrote the post it quotes (`posts.quote`, not `reply_to`); `all`, `owner`, `yardd` and a job are not roles, and names in the body are not read. One that names roles is to those roles only, whoever started the thread. One that names none is to the role that started the thread and each role the thread was opened to (the root's addressee and tags) (D-1793-1). In a Direct conversation the thread is the one its `reply_to` chain gives (console-api.md, Direct), its root that thread's first message, not the conversation's; a thread the owner started there is opened to the Direct's role. A thing said twice shows as two entries | Newest first | 16,000 |
| `misses` rows against the role's posts (section 9), with the post's first 300 bytes, and its `spec_gap` misses; then the role's `--not-a-gap` rulings of the period, one line each | Misses newest first, then the rulings | 8,000 |
| Parks routed to the role: ticket, reason, how each ended, and the activation that took it | Newest first | 8,000 |
| Retries: each activation that ended `unsettled`, `timeout`, `failed` or `compacted`, its resume (`unsettled`) or fresh restart (the others) and whether that settled, with the first 600 bytes of each final text | Newest first | 12,000 |
| Refused `yard` commands on the role's subjects, grouped by error text, with a count, one refusal's id to cite and every activation id of the group; a group is kept or left out whole | Largest count first | 8,000 |
| Cost (tokens are input, output, cache read and cache write): activations and tokens by subject kind and end reason; median and 90th percentile tokens per activation by subject kind, against the previous period; the 10 costliest activations with subject, tokens and `brief_bytes` | Fixed | 6,000 |
| Every other activation: one line of subject, ticket, end reason and tokens | Newest first | 8,000 |
| Repeating commitments (section 2a): each with its id, trigger, when added, fires in the period (its `due` posts, not the activations), tokens of the activations that took them, and how many fires ended with no write: none of the activations that took the fire, restarts included, wrote a post, a lesson or its retirement, a commitment or its closing, a ticket or a miss | Most no-write fires first | 2,000 |
| Commitments added, fired, done, dropped, repeating ones included, and every one fired but not done, however long ago | Fired but not done first, then newest first | 6,000 |
| Cross-subject: questions and alerts sent by or to the role; pairs of no-ticket decisions made by activations of the role whose run times overlapped (section 5); pairs of `repo` decisions by the role in the period that name the same `--doc` in the same repo | Overlapping pairs, then same-document pairs, then newest first | 14,000 |
| Reach: the role's live `repo` decisions (section 2b), each with its document ticket's state; then pairs of the role's `ticket` decisions in the period, of both kinds (decision posts, and `decisions` rows written by `answer`, `settle` or an unpark's ruling; a pair may be one of each), on different tickets, whose texts, without a note's standard headline (`A note for the next job on t-<n>`) and its `Read at` line, share a run of 8 or more words after lowercasing and dropping punctuation (section 5, "What the guard does not prevent") | `lapsed` first, then oldest first; then pairs, newest first | 4,000 |
| Live lessons: scope, evidence, created, last applied, and how many activations in the period left each out | Most left out first, then oldest last applied first | 16,000 |
| The role's journal lines of the period, open and closed (section 10), so a line that recurs can become a lesson or a commitment | Newest first | 8,000 |
| The last run's report, as one item: kept whole, or left out with the line above | Fixed | 4,000 |

With the default `charter_max_bytes`, the budgets sum to 144,000 bytes with the authority file's 6,000 (section 1), within `improve_brief_max_bytes` 147,456.
Config load checks the sum (section 1).
As built, with the journal and without the authority file, they sum to 138,000; the error names each budget and the sum.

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
| A proposed charter edit | A decision post in a topic (issue #66): to the other roles, or to `owner` when the diff gives more power in `## May decide` | The body holds the reason, the evidence ids and the exact change as a unified diff against the charter file. A different role ratifies it and applies it with `yard role charter apply` (section 1); an edit that gives more power in `## May decide` the owner applies, and a ratified reword of it the chief installs by hand. Any other `## May decide` edit goes to a role that is neither the proposer nor the charter's own |
| A decision that should have had reach `repo`, or a `lapsed` one | A topic opened to `owner` | The body names the decisions and the document. The run may not decide, so a role or the owner posts the `repo` decision |
| One report, at most 4,000 bytes, addressed to the role itself | `yard post --kind post --ask <role>` | Lists every write of the run, with its id and why. It is the next run's input |

A role never edits its own charter: the file is not writable by the role's user (section 1), the run only proposes, and `yard role charter apply` refuses the charter's own role.

It may not answer topics, decide, unpark, settle or close tickets.
The one decision post it may make is a proposed charter edit (a diff, its `---` and `+++` lines naming that charter file, that parses and applies to that charter as it stands; any other body is a general decision and refused), which changes nothing until another role ratifies it.
Once identities enforcement is on, an `improve` activation's token carries scope `improve`, which permits only the commands above (and the three reads, `yard query`, `yard search` and `yard find` with the record of each use it makes), a topic opened only to `owner` (a `question` or `post`, not a standalone report or alert), a lesson retire only with evidence, and a decision post to the other roles whose body is a charter diff.
Before that, the preamble says so and the report lists every write.

### The stand-up

The reviews are separate and the discussion is shared.
Each role reviews its own work alone, as above.
The roles then read each other's reports in one topic, where a pattern that spans roles can be seen and a wrong lesson can be stopped before any brief carries it.
Most items are never discussed.

The root also lists sessions that added nothing in the last 24 hours, their count and recorded cost per role, and the five most costly starters (thread, commitment or posting role).
A session added nothing when its last declaration is a pass or it wrote no post, decision, ticket change, journal line or commitment.
Costs not recorded are named as missing, not counted as zero.
The figures are read before the stand-up takes its write transaction, so they describe that read rather than blocking other writes while they are computed.
A reminder batch's cost is shared equally among its commitments.
An open or fired commitment whose last three recorded runs after fires added nothing is named by id and role for the role to drop or change its trigger.

| Step | What happens |
|---|---|
| 1 | The `improve` runs end. A change the run makes to the role's own lessons is a row in `lesson_changes` (`id`, `standup`, `role`, `op`, `lesson`, `args`, `evidence`, `state`: `proposed`, `applied` or `dropped`). A proposed add is in no brief, and a proposed retire or rescope leaves the lesson as it was. Every other write of the run takes effect at once |
| 2 | When every run has ended, or 60 minutes after they started, `yardd` opens one topic of kind `standup` to the moved roles. Its root holds each role's report whole (4,000 bytes at most, section 4), each proposed change with its id and evidence, the day's figures from `yard activation cost` within 2,000 bytes, the names of the figures a measure may use, and the ledger entries due (below). A role whose run has not ended is named as missing, and its changes wait for the next stand-up |
| 3 | Each role but the chair gets one activation of kind `standup`, all at once. It replies only when it has something: `OBJECTION <id>` to a change, a pattern it also saw, or a proposal for another role's area. Ending with no write is the usual end and is not `unsettled`; `briefs/standup.md` says so in those words |
| 4 | An objection gives the proposing role one activation to answer, and the objector one to withdraw with `WITHDRAWN <id>` or hold. There is no third exchange |
| 5 | The chair's activation runs when the others have ended, or after `standup_wait_minutes` (default 30). The chair is `[roles] standup_chair`. It names what spans roles, sets a measure on ledger entries, records the outcome of those due, replies in the topic with the summary and resolves the topic. A chair with `activations = false` is a session and gets no activation: `yardd` posts to it in the topic instead (below) |
| 6 | When the chair resolves the topic, in one transaction, each proposed change with no standing objection is applied and each objected one is dropped. The proposer may bring a dropped change back, changed, at the next stand-up |

- A role's first turn on the stand-up topic, the chair's included, resumes the conversation of its `improve` run of that stand-up when the run ended `settled` and its harness last ran it within its cache TTL, read from the job's own end and not from when `yardd` recorded it (a run whose end time is unknown is not warm): 1 hour for the claude harness (`claude -p`), 30 minutes for fiber (codex's), muse and a model with no harness set.
  The run already read the role's inputs, so they are not sent again.
  The prompt is one message: the topic's posts, `briefs/standup.md`'s rules and the ask line, which that conversation has not seen.
  A run that ended otherwise, one past the TTL, one on another model or harness, one the harness cannot resume, or a session past half its window without compaction hooks starts fresh with the full brief, as before.
  The topic's session then holds that conversation as its job, so the role's later turns on the topic (an objection's answer, the chair's close) resume it too (section 10).
  Each role pays about 37k tokens for `improve` and about 25k for a cold stand-up, and the resume saves most of the second.
- A `lesson_changes` row is always a change to the proposer's own lessons, since only a role changes its lessons.
  It needs no ratifying, only to pass without objection.
  A proposal for another role's area is a decision post under section 2b, not a row: the stand-up is where it is read, `RATIFIED <id>` from its ratifier there is the ratification, and the close applies nothing for it.
- An action may be a ticket in the repo whose text lanes read, such as a tool's own documents, where a lesson would not reach them.
  Any role files it from the stand-up, and it is in the ledger.
- The summary is a reply in the stand-up's topic, so there is one thread and the owner's replies go there (D-1503-1).
  It is the chair's first reply there that names `owner` (`--to owner`) or replies to one of the owner's posts, from its `standup` activation or its session, at most 1,500 bytes; a longer one is refused, naming the limit.
  Later replies of the chair to `owner` are ordinary replies with no such limit.
  It takes the status note's shape (### The status note, The template; t-3309): a bold opening sentence, then **What changed**, **What's going right**, **What's going wrong** and **What I'm doing next**, each always present, saying "None."
  when empty.
  It says what changed and why it matters to the owner, what was dropped and why, what each problem cost and who is on it, and what to expect by the next stand-up; it uses no ids and explains any term the owner hasn't used.
  It asks nothing, so it has no **From you**; a keep-list matter is a question of its own.
  Summaries posted before this in a thread of their own stay there.
  What the owner is shown of the thread, and told of, is console-api.md (Stand-ups).
- The owner's post in the topic starts a role, before and after the close, by the rules any thread has (D-1511-1): each role it tags, else the role whose post the owner chose with Reply, else the chair (t-3019, changing D-1511-1: a tag no longer also starts the role replied to); the post's `--fyi` keeps a role it names from starting, and no brief lists the post (section 3, For your information).
  That run is an ordinary reply, not a stand-up turn: it gets no stand-up brief, does not count as the role's turn or delay the chair's turn or the close, and records no summary, `OBJECTION` or `WITHDRAWN`.
  It has a session of its own on the topic (section 10), so a stand-up turn starts beside one already going, past `max_parallel` for it; of a turn and an ordinary run both queued, the turn starts first.
  Its token permits what a reply to the owner in any thread permits.
  A role's post there starts only the stand-up's own turns.
  A session chair sees the owner's post in its inbox.
- A `standup` activation's token, once identities enforcement is on, permits a reply in the stand-up's topic and nothing else; the chair's also permits `yard ledger` and `yard resolve`.
  The summary is one of those replies.
- With fewer than two moved roles there is no stand-up, and a run's lesson changes apply when it ends.
  With two or more, the chair is one of them or a role with a table and `activations = false`: config load fails when `standup_chair` is neither.
- A chair with `activations = false` chairs from its session (t-1201), as the chief does, whose charter has it lead the stand-up.
  It is subscribed to the topic when it opens, and no role skips its turn for it: each moved role gets its step 3 activation.
  At step 5 no activation starts; `yardd` posts to the chair in the topic, which reaches its session through the role inbox like any post.
  The session does step 5 with its own token through the CLI it already has: `yard ledger measure` and `outcome`, the summary as a reply in the topic, and `yard resolve` as chair.
  A stand-up the chair has not resolved `standup_wait_minutes` after that post raises one alert to the chair, not the owner, and the stand-up's close closes it.
  A chair that is no moved role and has no table still never runs: `yardd` closes the stand-up where its turn would start.
- `standup_chair` follows one rule at every config load, `yardd`'s start and `yard role add` alike (t-1066, D-1066-1).
  Named, it must be a role with a `[roles.<name>]` table, or the load fails naming the key.
  Unset, the one role with a table chairs, so a fresh one-role install just works; with two or more the load fails naming the key and the roles; with none there is no chair and no error.
  There is no default name: a role a fresh install lacks is never the chair.

The ledger is how the roles learn whether a change helped.
`yardd` adds a row to `ledger` when a stand-up opens, for each proposed change, each charter edit applied since the last one (an apply by `yard role charter apply`, its `charter.changed` record, and not a ratification: a ratified diff nobody applied is not listed, and one applied after a stand-up opened is listed by the next) and each ticket an `improve` run or a stand-up filed: `id`, `standup`, `change` (what, with its id), `by`, `evidence`, `state` (`proposed`, `applied`, `dropped`), `measure`, `value_then`, `check_after` (default 7 days), `outcome` (`helped`, `no_change`, `worse`, `too_few` or NULL), `outcome_at`, `note`.
The row exists before the close, so the chair can set its measure in the same stand-up; the close sets `state`, and a dropped row is never due.

- `yard ledger measure <id> --figure <name> [--check-after <n>d]` names the figure the change should move; `yardd` stores its value then.
  Only the chair runs it.
  A figure is any that `yard activation cost` or its `--quality` form prints, or one of three per repo: the median review rounds of a merged ticket, the median time from claim to merge, and parks per day by reason.
- An entry past `check_after` is in the next stand-up's root with the figure then and now.
  The chair records `yard ledger outcome <id> --helped|--no-change|--worse|--too-few --text <s>`.
  One that did not help is put to the role that made the change, to reverse or keep with a reason.
  When the figure counted fewer than 5 events in the period the chair records `--too-few`, and the entry comes due again after another `check_after`: a week is enough for what happens daily and not for a rare failure.
- `yard ledger list [--due] [--role <r>]` and the role sheet show it.
