## 5. Two activations of one role at once

| Rule | How |
|---|---|
| One activation per session | Activations of one session (section 10) run one at a time, since they share a conversation in the harness |
| One activation per subject | A subject with a `queued` or `running` activation gets no second one; a new post in it waits for the running one to end, then starts a resume. On a stand-up's topic a role's stand-up turns and its ordinary runs, which the owner's posts start, count apart: one of each may run (section 4) |
| One activation per ticket | Activations of one role with the same `ticket` run one at a time, in `queued_at` order |
| At most `max_parallel` per role | Others wait as `queued`. An ordinary run on a stand-up's topic is not counted against a stand-up turn |
| Decisions read before deciding | Below: per ticket, and per repo for `repo` decisions |
| Lessons and commitments | Conditional writes: `--replaces` and `rescope` need a live lesson; `done` and `drop` need state `open` or `fired` |

The decision guard.
An activation's `seen_at` is set when its brief is built, and moved to now each time it runs `yard read --decisions [--ticket <id>] [--repo <owner/name>]`.
Every form of that read also prints each `repo` decision recorded after `seen_at` in any repo, marked new and naming its repo, so no read moves `seen_at` past a `repo` decision it did not show.
The guard counts only decisions the read shows: a team decision no second role has ratified is not shown, so it does not refuse.

| What the activation records | Refused when, after `seen_at` |
|---|---|
| A `ticket` decision: `yard post --kind decision`, `yard answer`, `yard settle` | The same role recorded a decision on the same ticket by another activation |
| A `repo` decision: `yard post --kind decision --reach repo` | Any role recorded a `repo` decision in that repo by another activation. When it names a ticket, the row above also applies |

The error lists those decisions.
The activation reads them, which moves `seen_at`, and decides again.
Reading is the acknowledgment; there is no flag to skip it.

`ticket` decisions with no ticket are not serialised.
The self-improvement run lists every pair made by activations of the role whose run times overlapped, so a conflict is found within one period.
Two `repo` decisions on the same document by the role in one period are listed too, since the later one may contradict the earlier after a read.

What the guard does not prevent: a decision posted with reach `ticket` that should have been `repo`.
Nothing in the store can tell a rule from a ruling, so an activation on another ticket never sees it.
It is found two ways:
- `yard miss <post> --kind context --why <s>` (section 9) on the later post that contradicts it or asks it again, with the earlier decision's id in `why`.
- The self-improvement run's list of the role's `ticket` decisions whose text recurs on other tickets (section 4, input "Reach").
  The run opens a topic to `owner` naming them; a `repo` decision then replaces the habit.

## 6. Cost

A covered owner thread with `owner_threads.prompt_cache` set resumes within the harness's own lifetime regardless of transcript size, even after a `5m` run; a reply after the cache expires rewrites its context.
After the harness lifetime the usual size limit applies.
Other sessions retain the recorded-cache rule (pipeline.md section 4).

A long session that idles past the cache lifetime writes its whole context to the cache on the next wake.
A fresh activation re-reads a brief.
The brief is built so its first part is the same bytes every time, and so is read from the cache when another activation of the role ran within the cache lifetime.

Each run chooses its cache key from its own wake, even on the normal model: a single post is `post`, a thread `topic` (an answer in it, or a decision replying to one of its posts, included), a park `park.<reason>`, a fired commitment or reminder batch `reminder`, a match without a commitment `wake_on`, and an alert or status its own key.
A second review, improve run, stand-up or a status note's preparation run (`status_prep`) uses `prompt_cache`; `status` is the note's own run only (D-1797-2).
Restarted and resumed runs follow the same rule; the earlier run's recorded lifetime still judges whether it can resume.
Non-Claude harnesses record NULL.

Measured on 25 December UTC, with Claude Code 2.1.354, Sonnet 5.6 and subscription login, one run in each direction and a roughly 13,000-token system prompt: a 5-minute run read 13,662 tokens and wrote 585 after an hour-long run saved the prefix; an hour-long run read 658 and wrote 13,589 after only a 5-minute run saved it.
Opus was not measured, nor whether a 5-minute read keeps the hour-long entry alive.

The cache lifetime for a Claude Code activation is 1 hour by default, and a role may choose 5 minutes with `prompt_cache = "5m"` (section 1).
Claude Code caches a prefix across separate sessions of one account only up to a cache breakpoint: the end of the system prompt or the last message (measured, t-1164).
Other tools' lifetimes are unmeasured; the defaults and override are in harness.md, "What a role needs from its tool".
A tool that does not report compaction starts each activation fresh except for held messages and retries, as described there.

Cheaper models by wake.
A role may name a cheaper model for wakes that need less, such as a reminder that only checks whether something merged (`wake_models`, section 1; which model a run takes, section 10, "The model of a session").
A session that moves up to the role's `model` starts fresh, so it pays one full brief's cache write.

The cost of the choice.
A 5-minute cache write costs 1.25 times the input price and a 1-hour write 2 times, so `"5m"` is cheaper for every write it covers.
It costs more only when a session is resumed 5 to 60 minutes after it last ran, or when no run of the role has touched the fixed part for 5 minutes: then the 5-minute write is paid again where the 1-hour entry would have been read.
Measured on the coordinator over 48 hours to 12-23: cache writes were about 60% of its cost on Opus 5.6, runs averaged 1.2 minutes, and replaying the period with those misses counted gave an estimated net saving of $7.
Checked by hand on Claude Code 2.1.356 with a subscription login: with `FORCE_PROMPT_CACHING_5M=1` set, all cache writes are reported as `ephemeral_5m_input_tokens`, and the harness's own cost figure uses the lower rate.

Keeping the fixed part cached (t-2267).
A role with `keep_cache_warm_minutes` has its 5-minute entry read again before it lapses, which costs a cache read in place of the next session's write.
At each tick, for each role and model with a session in the window, `yardd` sends one request when nothing has used the entry for four and a half minutes.
A use is a session's model request, read from its session log, or an earlier request of this kind; a running session that asks its model nothing, as during a long command, uses nothing.
A session whose log holds no request yet counts from its end, or from its start while it runs.
The request runs as a session of the role does (model, tools, settings, fixed part as the system prompt), with the one message `Reply with OK.`, one turn, no saved session, no token or activation id, and a `PreToolUse` hook that refuses every tool.
The tools stay defined, since removing them would change the cached prefix.

- For a shared-charter group, each enabled member's warming window covers sessions of every member.
  Uses and earlier warm-ups are counted across the group, and at most one request is sent per group and model in a quiet spell.
  The request uses the shared system frame; its cost is recorded under the member that sends it.
  A model must still be named by the sending member.
  Different warming windows apply independently, so an enabled member can keep the group warm even if another has warming off.
- Only a model the role's `model`, `wake_models` or `owner_threads` entries still name, whose sessions in the window include one that ran with `prompt_cache = "5m"`, is warmed: a 1-hour entry needs no help.
- Nothing is sent while activations are held, or while the model's quota is one an activation may not launch on (models.md, sections 2 and 3).
- It is no activation: it has no row among them, and counts in no activation limit, session count or board.
  `yard activation cost` prints a `<role> <day> cache warm-ups <n> failed <n> cost $<x>` line of its own.
- A request that fails, or runs past a minute, is recorded as failed and logged.
  It raises no alert and does not count towards the startup-failure hold.

The cached block.
A `[shared_charters.<group>]` table may name `members` (role names) and `charter` (a file relative to the config).
The file must exist and be nonempty; each member must exist, belong to at most one group, and have the same effective `prompt_cache` as every other member.
Its own charter file is then its role-specific part; the shared charter and role part together fit `charter_max_bytes`.
For an ordinary member activation the system prompt contains the activation preamble, authority and shared charter; the first prompt begins with the member's role and owned repo names, its own part and its own always lessons.
Status, improve and stand-up runs retain their existing layout.
With no group the layout and per-role warming are unchanged.
The shared charter must not name a member.

The cached block, without a group.
On Claude Code the fixed part (parts 1 to 3 and the authority file) is not in the first prompt: it is the session's appended system prompt, so a breakpoint falls at its end and the next activation of the role, on any subject, reads it from the cache.
The first prompt is the rest of the brief.
Measured on a lane: with the fixed part in the prompt, every activation wrote about 9,100 tokens of it to the cache again; in the system prompt, a second subject wrote 2,732 tokens in all.
A resume keeps the system prompt its session started with.
Another harness gets the fixed part first in its prompt, as before.
The launch, the material it leaves out, and why the default cache lifetime is 1 hour are in harness.md, "An activation's launch".

The store tables.
Part 1 lists the tables and columns roles query most, and that a topic is its first post's id, so an activation writes its `yard query` without first reading the schema: in one measured coordinator activation, 4 of 11 calls went to learning it (t-1164).
The list is in the cached block, so it costs a cache read, not a write.
A column it names that a migration renames or drops is changed there in the same PR.

Methods.
Four short files say how a role does work it does often: `brainstorming.md` (exploring ideas with the owner), `grilling.md` (questioning a plan with the owner), `codebase-design.md` (deciding the shape of code) and `splitting-work.md` (turning a plan into tickets).
Brainstorming widens options and sharpens questions without producing work items; the owner decides when it ends.
Part 1 names them and when each applies, and a role reads one by path only when it starts that work, so every other session pays for those lines alone.
The path, filled at `{{methods}}`, is the briefs directory, and like the path in `{{cards}}` it is not counted in part 1's budget.
Their sources are in `briefs/methods/`, each linked into `briefs/`: an install and its update helper take `briefs/*.md` only.
With `[skills]` set, part 1 has one more line, `briefs/skills.md`: when to search the owner's skills pack and how to load a skill (skills.md).
A pack that has a skill named `grilling` or `codebase-design` replaces that built-in file: its line then names `yard skill show <name>`.
`splitting-work.md` is always the built-in one.
The skills are never listed in the brief.
The pack is looked at when the brief is built, and every role gets the same bytes.
Where a method disagrees with the authority file or part 1, those win.

Brief layout and budgets.
Each part is cut to its budget when rendered, whatever the store holds.
Config load fails when the budgets sum to more than `brief_max_bytes` (section 1).

| Order | Part | Budget (bytes) | About (tokens) | Stable | Order within the part, and the cut |
|---|---|---|---|---|---|
| 1 | `briefs/activation.md` | 3,500, fixed | 875 | Yes | Fixed text with the role names part and the command forms filled in; a test fails when it is larger. With the authority file and a charter, which have 6,470 bytes between them, the fixed part stays within 10,000; config load warns about a pair that would pass it, and `charter apply` refuses a diff that would take it there. For a group member both the shared charter and role part count |
| 1a | The role names part, `briefs/role_names.md`: one sentence, then each configured role that has a display name as `- <id>: <name>`, in config order, the reader's own included | 1,000 (`briefs::ROLE_NAMES_MAX_BYTES`), within part 1's 3,500 | 250 | Yes, until a name changes | Read from the store when the brief is built, for session, improve and status briefs alike (improve and status add it after their own preamble, so their text is unchanged with no names). With no name set on any role, neither the sentence nor the list is left in. Removed roles are not listed; their names stay in the store. Whole lines to the allowance, then "<n> more names left out." Names that cannot be read fail the brief |
| 2 | Charter, or shared charter and role part | 12,000 (`charter_max_bytes`), shared by both pieces | 3,000 | Yes | Without a group, config load fails when the charter and its 14 bytes of heading are larger. For a member, the shared charter and its heading precede the role/repo line and that member's role part; config load and charter apply refuse when their combined rendered bytes exceed this budget. The common piece is cached with the authority; the member piece precedes its own `always` lessons in the first prompt. Status, improve and stand-up retain a single-frame layout containing both pieces |
| 3 | `always` lessons | 8,000 (`lessons_always_max_bytes`) | 2,000 | Yes | Section 2c |
| 4 | Open and fired commitments, met ones not yet listed | 8,000 (`commitments_max_bytes`) | 2,000 | No | Fired first, then met, then those on the subject's ticket or topic, then by id. Fired and on-subject ones whole, other open ones one line (section 3, part 4). Whole entries to the budget, then "<n> commitments left out; `yard commitment list --role <r>`". A reminder batch's brief has only the met ones (section 2a, Reminder sweeps) |
| 5 | Matched lessons | 8,000 (`lessons_matched_max_bytes`) | 2,000 | No | Section 2c |
| 6 | Subject, returning-subject block included | 26,000 (`subject_max_bytes`) | 6,500 | No | The returning-subject block first; then, when the posts or events do not all fit, the first (at most half of what is left) and the newest ones, with the middle replaced by "<n> posts left out; `yard read --topic <id>`". In a Direct thread, the block of recent Direct posts takes at most 8,000 bytes or a third of this budget, whichever is less, cut as section 10 ("Direct threads with the owner") says; the thread's own posts get the rest and what the block does not use |
| 7 | Decisions | 6,000 (`decisions_max_bytes`) | 1,500 | No | The 10 newest same-ticket `ticket` decisions, then the 5 newest on tickets joined to it by a blocker edge, then live `repo` decisions of the subject's repo newest first (section 3, part 7), each `repo` entry with its document and document ticket. A replaced decision is left out, and so is a major decision its ratifier has not ratified (section 2b): it is a proposal, not yet a ruling, and cannot displace one that is. Each entry cut at 400 bytes. Whole entries to the budget, then "<n> decisions left out; `yard read --decisions --ticket <id>`" once for each ticket with any left out, the subject first, with that ticket's count, and, when those lines do not all fit, as many as fit then "<n> decisions left out on <k> more tickets; `yard read --decisions --ticket <subject>`", never cut; then "<n> repo decisions left out; `yard read --decisions --repo <r>`" when its count is not zero. The ticket counts sum to every live decision that qualified for the same-ticket and joined groups and is not shown, and the repo count to every live `repo` decision not shown, whether a cap or the budget cut it |
| 8 | The factory now | 4,000 (`factory_max_bytes`) | 1,000 | No | In the order of section 3, part 8, narrowed to the subject's ticket when it has one. Whole lines to the budget, then "<n> lines left out; `yard status`" |
| 9 | The ask | 1,000, fixed | 250 | No | Fixed template per subject kind |
| 7a | Headlines: what the role's other sessions wrote | 3,000 (`headlines_max_bytes`) | 750 | No | Section 10, Headlines. Shared with section 3's "For your information" list, which comes first and takes up to 2,000 bytes, at most two thirds of a lower `headlines_max_bytes`; the headlines get what is left, all of it when there is no list. The budget and the total are unchanged. The `improve` brief has neither: its inputs (section 4) already list the period's writes |
| 7b | The role's journal | 4,000 (`journal_max_bytes`) and 2,000 (`journal_session_max_bytes`) | 1,500 | No | Section 10, The journal. The `improve` brief has none: the period's lines are one of its inputs |
| | The authority file (section 1), between parts 1 and 2 | 6,000 (`authority_max_bytes`) | 1,500 | Yes | Config load fails when it is larger |
| | Total | 91,500, within `brief_max_bytes` 98,304 | 22,875 | | |

Against the evidence.
The measured long sessions re-read 116k to 167k tokens on every turn, of every subject at once.
A full brief is at most about 24k tokens.
A subject takes a median of 1 wake or 3 turns, so most sessions stay near their brief; one that runs long grows to `compact_window_tokens` and is compacted with its state put back (section 10).
The budgets are defaults sized to what a first prompt needs, not limits on what a session may read: every part ends with the command that prints the rest.

Rules for the stable part:
- Parts 1 to 3 hold no time, id of the activation, subject or count that changes between activations.
  `always` lessons render as `- L-<id>: <text>` under a heading per kind, in the order `command`, `quirk`, `fact`, sorted by id within each.
- It changes only when the preamble, the charter, an `always` lesson or a role's display name changes (part 1a's names are read at build, so a rename changes it once).
  A change to a matched lesson does not touch it.
  `stable_hash` records each activation's, so the console shows how often it changed.

Recorded per activation, from the job record: `tokens_in` (input not from the cache), `cache_read`, `cache_write`, `tokens_out`, `wall_ms`, and `prompt_cache`, the lifetime the activation ran with (`5m` or `1h`) on a Claude Code activation and NULL on another harness, so `yard query` can compare two days' settings.
A resume, and a stand-up turn's choice to go on from its role's improve run, is judged by what the earlier activation recorded: `5m` is 5 minutes, and `1h` is the harness's own TTL (pipeline.md section 4).

For fresh activations, the first model response's stream usage is recorded once in nullable `call1_input`, `call1_cache_read`, and `call1_cache_write` (D-1297-1).
A missing field, a harness without per-response usage, an activation without a response, and rows from before the migration stay NULL.
Resumed activations (`resumed` is 1) stay NULL, since their first call is not startup; `resumes` alone can also link a fresh activation.
`yard activation cost` prints, by role, the average call-1 cache writes and number counted for fresh activations started in the last 24 hours; `--call1-hours` changes that window.
NULLs are excluded from both.
This leaves `usage_unknown` unchanged.
After the migration deploy, the coordinator measures a new 24-hour sample against the 15k call-1 target; 35.7k was the old per-activation total, not a call-1 figure (D-1297-2).

UNVERIFIED: that `delegate`'s job record carries cache read and write counts.
If it does not, recording them needs a `delegate` change first; until then those columns are NULL.

A long session's usage, for the comparison of section 9, is kept in table `session_days` (`role`, `day`, `tokens_in`, `cache_read`, `cache_write`, `tokens_out`, `wall_ms`, `turns`, `cost_usd`, `recorded_by`, `recorded_at`), one row per role and day.
`cost_usd` is NULL unless `yard session record` is given `--cost <usd>`, the figure the harness reported for that day's session; a row without one shows no cost and is left out of the cost comparison.
It is measured from the session's transcript as in Evidence and recorded by admin or any role with `yard session record --role <r> --day <YYYY-MM-DD> --in <n> --cache-read <n> --cache-write <n> --out <n> --wall-ms <n> --turns <n>`.
Recording a day again replaces its row.
It needs no activation, so the baseline week can be recorded before activations exist.

`GET /api/roles/{name}/activations?days=<n>` (default 7):

| Field | Meaning |
|---|---|
| `days[].day` | `YYYY-MM-DD` |
| `days[].activations` | Count |
| `days[].tokens_in`, `cache_read`, `cache_write`, `tokens_out` | Sums |
| `days[].wall_ms` | Sum |
| `days[].misses_by_role`, `days[].misses_by_others` | Misses (section 9) marked that day against the role's posts, by the role itself and by anyone else. Only misses that carry a `post_id` count; the question-pass misses are shown on the System tab already and are not counted here |
| `days[].session` | The `session_days` row for that day, same fields plus `turns`, or `null` |
| `rows[]` | Each activation: `id`, `subject`, `ticket`, `end_reason`, `resumed` (bool), `started_at`, the five usage fields, `stable_hash` (first 8 hex) |

The report also splits the same cost by each run's recorded wake reason and model.
A cumulative resumed cost adds only its growth since the last earlier recorded cost; a missing cost adds nothing.
Helpers count under their activation's reason and their own model, or `helper` outside an activation.
Old runs and missing models show `unknown`; no-key runs are `second_review`, `improve`, `standup` or `status_prep`.
These pairs sum to the split by kind (D-1797-1).

`yard activation cost --role <r> --threads` reads the same cost by owner thread ("Owner threads", section 10), from stored rows, so weeks from before `owner_threads` count the same way (t-1900).
The span is `--days` days ending on `--day`, today by default, in the owner's time zone.

- A run belongs to the thread whose posts woke it or were sent to it: its subject's post or topic, the posts of its sweep, those sent while it ran, and the owner's messages its prompt gave.
  A run given posts of several threads is shared equally between them.
  A run in no owner thread is in the row "not tied to a thread", as is a job run outside any activation.
- A thread is counted in the span its first post falls in, with the cost of all its runs up to the read; a line says how many of those runs ended after the span.
  "Not tied" holds the runs that ended in the span.
- A resumed session's cost counts once, and helpers count under their run, as above.
  Runs with no cost recorded are counted on their own line.
- It prints the number of threads; cost per thread, mean and median; the threads' cost by model; how many started on a cheaper model; how many moved up, as a count and a share of the threads, by reason (`asked`, `corrected`, `required`, `repeated_error`, `run_failed`); and how many have a pick, by model and effort.
  `--json` gives the same and a row per thread.
- Each run keeps its own record of the owner's messages its prompt gave, so a session that starts fresh later changes no old run.
  That record is kept from the migration that added it: of older runs, what a fresh start had already dropped is gone, and such a run is tied by its subject, its sends and what remained.
  A message held for a further turn counts only when the run ended settled, waiting or unsettled, and not when a cheaper run left it for the normal model.
  A thread counts from its first post, with no ended run and no cost yet if its run is queued, running or never started.
  The text view prints a line for each thread with its cost.

Price-weighted usage is a cost column in `yard activation cost`, not a sum of weighted tokens: the `cost_usd` the jobs table records for the activation's own run and the jobs it started, and the same sum on the `session_days` row.
No price table is added.
The column sums one figure per session, not per run, since a resumed session's earlier runs would otherwise count again (section 10): the `cost_usd` of the session's latest run when a resumed run's figure is cumulative, and the sum of its runs' figures when it is per run.
Beside the sum it shows how many of those runs recorded no cost, so a missing figure is not read as zero.

A post is tied to its activation by the column `posts.activation`, stamped from the token's `activation_id`; contracts.md owns it.
The count of unprompted notes (section 9) counts stamped notes only.
A note from a live session has no activation and is not in the count.

## 7. How an activation runs

- A new job kind `activation`, through the local job runner.
  `prepare` builds the `Order`: `prompt` is the brief, and it takes the model and effort of the entry picked from the role's `[models]` step.
  `launch`, `find`, `result` and `cancel` are unchanged.
- **Decided, not built (t-2809):** a role may run on any configured machine with a worker and an approved role-account runner.
  `[roles.<name>] host` defaults to `[service] host`; an owner/admin may choose a placement per role and thread.
  Existing placements stay local until explicitly changed.
  [Role machines](../role-machines.md) owns the placement, remote lifecycle, relay identity, accounts, failure, move, preflight, capacity and display rules, and ends with the ordered build tickets.
  It supersedes the local-only rules below for newly enabled remote placements, not for today's local path.
  A worker routes role calls to the role's own runner, never to the confined lane account.
- It runs with `TMPDIR` set to a new directory of its own, `a<id>` under `[jobs] check_tmp`, mode 0700, with a name short enough for a Unix socket inside it.
  Every activation runs as one user, so in a shared `/tmp` one role's file could stand where another's write failed, or be overwritten with no error, and the wrong text was posted (t-1691).
  The supervisor makes it before the harness starts, and an activation whose directory cannot be made fails rather than run in `/tmp`.
  It is removed when the activation ends; for one that died or was stopped, the runner removes it as it records the end.
  While it cannot be removed the activation is not taken as ended, however it ended: it reads as still running, a stop of it fails, and the removal is tried again, after a restart of yardd too.
  Once an exit has been recorded, time spent retrying removal cannot turn that outcome into a timeout (t-2241).
  A Fiber session keeps the `TMPDIR` it was started with, on every resume (harness.md section 1).
  So the job dir's `session-tmpdir` names that path, and an activation that resumes the session makes the path a symlink to its own directory and removes both at its end; a Fiber session with no such record is not resumed, and the activation starts fresh.
  The briefs say to write a post's text under `$TMPDIR` and to join the write and the post with `&&`.
- It runs under the role's identity.
  At start, `yardd` issues a token with identity `<role>` and `activation_id` set; it is valid only while that activation is `running`, as a lane token is valid only while its claim lives.
  The job gets it as `YARD_TOKEN`, with `YARD_ACTIVATION=<id>`.
  `tokens` gains the column `activation_id`.
  A role with an account gets a token bound to that account's uid, which only the local socket takes, and only from that uid.
- Role activations never run as the confined lane user.
  While any role has no account of its own, yardd must run as the owner-side user that can access the harness login and role folders.
- Jobs outlive a `yardd` restart (worker.md section 5), so an activation that rebuilds and restarts `yardd` is found again by key and its end is recorded.
- Which harness runs it is set by `model`, through `[harness.<name>]` (harness.md section 1).
- An activation holds no build slot.
  It counts against `max_parallel` and `max_tokens_per_day` only.
  A job it delegates (section 3) holds no lane slot; one that builds or runs tests takes a build slot on the control host like any other job.

### In the role's own account

The table describes the built local route.
Decided, not built: remote placements extend it with the worker relay, immutable host/account route and protected policy provisioning in [role-machines.md](../role-machines.md), sections 2–4.
The local-only `YARD_URL=socket` and uid-bound token stay local-only; a remote activation gets a route-bound relay grant, not a network-usable uid token.
Plain helpers follow the activation's machine; builds take that machine's slots.
A move starts fresh and copies no harness conversation (section 6 there).

Built by t-2000 (D-1729-1).
`account` on `[roles.<name>]` names the account; its runner is set up by INSTALL.md, "A role's own runner".

| Rule | Detail |
|---|---|
| What goes through the runner | Start, stop, wait, result and re-find of the role's sessions and of its plain helpers (`yard job run`, with or without `--keep`). A message is written straight to the session's socket in the runner's send directory (worker.md section 7). A `--slot` helper goes to its lane host as before. A helper of the chief or the owner runs as before while that role has no account. A `--edit` job runs as before, account or none (harness.md, Edit mode) |
| Which runner has a job | Before it asks for the start, `yardd` writes the runner's account and socket to the file `runner` in the job's folder of its own state. Every later call about the job goes where that file says, so a job is found after a restart of either side whatever the config says by then. A job with an order and no such file ran in `yardd`'s own runner and stays there |
| A runner's reply | A reply already sent is read even if the runner closes its connection before the read timeout is set. A connected runner that does not answer remains time-bounded; a connection closed without an answer is still an error (t-3051) |
| A runner that cannot be reached | The start fails, naming the account and the socket. `yardd` never runs the job itself. For a session it asks before it records the start, so no token is issued and nothing is marked as running. The connection is refused, too, when the process behind the socket is not the account's. A stop, result or re-find that cannot reach the runner is an error and is tried again: the job is never taken as ended |
| What the role may read and not change | The charter, the authority file, and the session's settings and system prompt. `yardd` writes those two for each session as `policy/<job key>/settings.json` and `system.md` in the role's folder beside its charter (`.activations/<role>/`), directory 0755 and files 0644, and removes them when the session has ended |
| Session log | Yardd reads the marked runner's events over its socket, while running and after ending, off the dispatcher's tick; it never opens the role's home. The same path recovers old missed runs from existing marks. A durable whole-log receipt stops later reads, even without an `end` event. An unreachable runner is retried without loss or duplication. `session-log:<role>` alerts once for sessions ended over 15 minutes ago within 24 hours whose logs are incomplete (harness.md section 3; parks.md section 1) |
| What is in the role's home | Job folders, temp, saved conversations and clones. Its sessions start in `session`, beside the runner's `state` folder; a plain helper that names no folder starts there too |
| How its `yard` reaches `yardd` | `YARD_URL=socket`, which is the config's socket even where `[client] url` is set, because a bound token is refused over the network. The runner's unit names the config in `YARD_CONFIG`, and `yardd` names its own config in each job it sends there, so that a command built from the job's environment finds the socket |
| Changing `account` or `runner` | A reload that changes either is refused while a session or a plain helper of the role runs, naming each. A kept helper outlives its activation and counts until `yardd` has recorded its end. A `--slot` helper does not count, and neither does a `--edit` job. A start and a reload wait for each other, and a start read before an account change is not made |
| The first session after the switch | The usual resume rules (section 3, Resume). `yardd` gives the runner the saved session's id, since the earlier run's job folder is not in the role's home, and the copied conversation resumes. When that resume fails the subject starts fresh with a full brief, once. A session saved on Fiber is not copied and starts fresh |

### Startup-failure hold (t-1292, D-1292-1)

Three consecutive activations that end `failed` with zero tokens hold the activation host, shared across every role.
A known launch that never happened counts as zero; unknown usage alone is not evidence of zero.
Any other activation end resets the streak.
The end transaction records the streak before it raises a failure alert.
A held host launches nothing, including manually queued activations; queued work waits and already running work can end.
There is no timed retry.

When the hold begins, one alert goes directly to the owner, never to a role.
It names the host, the last nonempty stderr line (or says none was recorded), and `yard activation resume`.
`activation_failed` alerts raised while held are dropped.
The owner or admin can run `yard activation resume`; a yardd restart or successful config reload also clears the hold and streak.
The shared singleton row `activation_host` stores the host, streak and hold across store connections.

## 8. What stays a long session

| Case | Why |
|---|---|
| The owner opens a live chat with a role | The session attaches to a topic (below). The talk stays in the chat; its decisions reach the store as they are made |
| A role with no `[roles.<name>]` table or `activations = false` | Not moved yet |
| The chief of staff (section 1, Areas) | By design, not because it has not moved yet: it holds the machines and the tools from outside yard, so it can repair a broken yard, with commands the person runs where admin rights are needed (setup.md section 6) |
| Lane agents | Already started per park by the conductor; unchanged |
| Work that needs a watcher across hours with no event to wake on | Not covered. Express it as a commitment with a trigger or a time. The run's own stalls, churn and idle lanes are the exception: `yardd`'s watch reads them and raises an alert (section 9, "The coordinator's watch duties") |

Amended: owner 2026-12-19, one role per repo (the chief of staff's row).

### A live session attached to a topic

A topic is one thing whether it takes two replies or a design session of hours.
The difference is whether a live session is attached.

| Rule | Detail |
|---|---|
| Attach | `yard topic attach <id> --by <role>` from the live session; `yard topic attach --new --to owner --text ...` opens one first. Stores `topics_attached` (`topic_id`, `role`, `since`, `heartbeat_at`) |
| While attached | `yardd` starts no activation for that topic, including a post `wake_on` match, and `yard activation start` on it is refused. The console shows it as in progress, with the role |
| Posts | The session posts each decision into the topic as it is made (`yard post --reply-to <id>`), and open items as new topics |
| Detach | `yard topic detach <id> --by <role>`, or no heartbeat for `attach_stale_secs` (default 900; `yard topic attach` repeats as the heartbeat). The topic is then an ordinary topic and a later post starts an activation |
| Limit | One attached session per topic; a second attach is refused and names the holder |

## 9. Experiment

The first role moved is the build coordinator: the session that today files yard's tickets, answers parked questions, reads diffs and rebuilds `yardd`.
Its role name is `coordinator`, a role of its own in config with its own token, so its record is not mixed with another role's in the comparison.

### The coordinator's watch duties

The long session also watched, every 30 minutes, for what no event reports.
With no long session, `yardd` reads those conditions itself, with no model session, and raises each as an alert only while it holds (D-1148-1).
The stall and churn alerts go to the role of the ticket's repo unless their `[alerts]` key is set; the idle alert, its key unset, goes to the chief of staff (D-1708-1).
The duties below are those of whichever role takes the alert.
Alerts wait for the fixed-clock batch described in Alert sweeps (section 3); a quiet half hour starts none and costs nothing.
pipeline.md section 8 names each condition and its threshold.

| Duty | The alert | What the role that takes it does |
|---|---|---|
| A dead job | `stall:<ticket>`: a running job with no activity of its own for 45 minutes, or an open PR with no running job, no event for 45 minutes and no head check seen running in them; an open overlap is quiet whatever the stored wait, as are a merge hold or open blocker with the merge next (pipeline.md section 8) | Finds where the job died: the host, the worker, the pass. Restarts or unparks the ticket, or files the yard bug |
| Churn | `churn:<ticket>`: the same park reason twice in a row, except `workflow_edit` or a park held by the alert's sole role (whose park notice names the repeat); a route with two or more roles alerts all of them even if one holds the park; or 3 main merges or repairs with no green head, or the same test failing on three successive heads | Reads why the loop repeats and breaks it: a ruling, a split, a blocker, or a yard bug filed |
| Idle capacity | `idle:<host>`: a host with free lanes while tickets it may take have waited on a lane 10 minutes | Finds why placement passes the host over: its caps, its marks, a lane count gone wrong |

With no chief configured, an unset `idle` goes to the role `[tickets] unknown_filer` names.
A key that is set may name only configured roles.
Quota pacing is not a watch duty: the spend brake already holds a ticket at a cap.

Steps:
1. Commitments with ticket triggers, lessons, misses and recorded session usage (sections 2a, 2c and 6) are built.
   The long session uses commitments and lessons for 1 day.
   Each day's usage is measured from its transcript and recorded with `yard session record` (section 6).
   Misses are marked with `yard miss`.
2. Post, topic and time triggers, brief assembly, activations, usage per activation, the self-improvement run, repeating commitments and the measures of ruling quality (sections 2a, 3, 4 and 6) are built.
   The coordinator moves to activations for 3 days.
   The long session is stopped.
   When a cost measure misses its pass mark after day 1, the experiment stops there and the long session returns.
3. Resume and the decision guard, the journal, sessions with boundary prompts and headlines, compaction with state put back, the standing topic with the owner (since replaced by Direct threads, section 10), and search over the store (sections 3 and 10) are built before the 3 days start.
   The trial is of sessions that keep their context as section 10 gives it.
4. Compare the 3 days with the baseline, per day.

Why 1 and 3: the roles run all day, every day, and one day of 39 to 59 subjects settles cost.
A missed commitment takes 24 hours to count, and the self-improvement run's first changes act on day 2, so the activation side needs days 2 and 3 to show either.
The baseline needs only one day because Evidence already holds four measured windows of long sessions.

The baseline.
For usage and status, the baseline is the build coordinator's column in Evidence: 23 hours, scaled to a day where a measure is per day.
For misses, reply time and price-weighted usage, which the evidence did not measure, the baseline is step 1's day.

`yard miss <post-id> --kind context|commitment --why <s>` adds a row to table `misses` (`id`, `post_id`, `kind`, `by`, `why`, `at`).
Anyone who notices a miss marks it: the owner, admin, another role, or the role itself, which looks for its own in the self-improvement run (section 4).
`by` records who, and every count of misses is reported in two parts, marked by the role itself and marked by others, so a role's own marking can be checked against what others saw.
It works on any post, so both sides of the experiment are marked the same way.

Measures:

| Measure | Baseline | Source in the activation days | Keeps the model when |
|---|---|---|---|
| Cache-read tokens per day | 124M in 23 hours, about 129M a day | `yard activation cost` | Reported; not a pass mark, since a resumed session reads its context from the cache by design (section 10) |
| Price-weighted tokens per day, and quota share | Step 1's day, from `session_days` | The cost column of `yard activation cost` (section 6); quota reading | At most the baseline |
| Model turns per day | 829 in 23 hours | Turns summed over the activation logs | At most half the baseline |
| Context read per turn | ~150k tokens | Input plus cache-read tokens over turns, per activation | Reported; not a pass mark |
| Compactions | 5 in 23 hours | Activation logs | Reported per session; not a pass mark. Each is checked by hand for a ruling made soon after it that the restored state should have prevented |
| Tool calls a service could make with no model | 57% of 715 | The same classifier over the activation logs | Under 15% |
| Unprompted status messages | 171 in 23 hours; ~40% only restated console state | `post` roots stamped with an activation (`posts.activation`, section 6) and with no `reply_to`, per day | Under 10 a day |
| Questions answered wrongly for lack of context | Step 1's day | `misses` with kind `context` | At most the baseline |
| Commitments missed | Step 1's day | `misses` with kind `commitment`, plus commitments `fired` more than 24 hours without `done` or `drop` | At most the baseline |
| Review rounds after a ruling | Step 1's day | For each `answer` or `unpark` by the role on a parked ticket, the review rounds the ticket ran afterwards, up to its next park, its merge or its close, whichever is first, leaving out the first round, which the answer itself starts; the median. A span still running when the count is taken is left out of the median and listed as open, and the count is taken again 7 days later | At most the baseline |
| Rulings replaced | Step 1's day | The role's decision posts of each day that another role or the owner replaced, by a later decision post's `replaces` link, within 7 days. No record ties a finding to a ruling, and a `decisions` row (`D-<ticket>-<n>`) has no replace path, so neither is counted, and the report says so. A decision the role itself replaced is a correction: it is reported beside this count and is not a pass mark; counted at the end of day 3 and again 7 days later | At most the baseline at each count |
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

The three ruling measures are the trial's check on the quality of decisions; the rest measure cost and missed context.
Their counts are small, so a difference of one or two is read by hand, ruling by ruling, before it fails the model.

Subjects per day (39 to 59) and the share resumed after other work (45%) are not pass marks.
They are checked in the activation days to confirm the load was comparable.
