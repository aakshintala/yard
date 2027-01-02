## 10. How a session keeps its context

What this section protects is context, not a small prompt.
A session may grow until the harness compacts it, and a compaction does no harm when what it drops is put back or can be looked up.
Cost is judged as price-weighted tokens per role per day, with the measures of ruling quality beside it (section 9), and not by the size of one turn.

Why size is not the measure.
A cached token is read at about a tenth of the price of an uncached one, so a turn on a warm session of 150,000 tokens costs about what 15,000 uncached tokens do.
A session that wakes after the cache has expired writes its whole context again at about twice the input price: at most about 300,000 tokens' worth at the window below, against a role's day of about 12 million (section 9).

UNVERIFIED: how a subscription's quota weighs cache reads and writes.
Section 9 reads the quota beside the token counts.

### Sessions

A session is a role's memory of one subject: one conversation in the harness that every activation on that subject resumes.
Every activation belongs to one session.
"Thread" in yard's documents means only what the console shows, a root post and its replies, which the store calls a topic; a session is private to one role, and two roles in one topic each have their own.

| Subject | Its session |
|---|---|
| `alerts`, `due:R-`, `due:S-` | Each sweep batch has a new session, even with ticketed members; never resumed or reused across sweeps |
| Any subject with a ticket | The ticket (except an `alerts` batch) |
| A topic with no ticket | The topic |
| A post with neither | The post |
| A Direct thread with the owner (below) | The topic, as any topic. The `dm` session of a role's old standing topic gets no new activation and stays readable |
| A fired commitment or `wake_on` match with no ticket, and each reminder batch | Each firing or batch is its own session. One session per repeating commitment would carry every pass's subjects; its continuity is the journal and the headlines |
| `improve` | Each run is its own session |
| `status` | Each note is its own session: its pack is fresh each time, and the note before is not read |
| A stand-up topic | The topic, as any topic. Its first turn, when the session has not been reset (`yard session reset` and an unrestored compaction each ask for a fresh start), adopts the role's `improve` run conversation as its job when that run ended `settled` within the cache TTL (section 4), and records the run's fixed-part hash, so a later turn sends the activation's fixed part as changed. The role's ordinary runs there, which the owner's posts start, share a second session, so a turn never waits for one (D-1511-1) |

Table `sessions`: `id`, `role`, `kind` (`ticket`, `topic`, `post`, `dm`, `due`, `improve`, `alerts`; and `lane`, a lane's author session with no role, pipeline.md section 4), `key`, `job` (the harness conversation, or NULL before the first activation), `fixed_hash`, `shown_seq` (the store sequence number the session's last prompt was built at), `shown_event` (the newest ticket event seq the session's last prompt listed, kept as it was by a prompt that lists none; events keep their own sequence, apart from the store's writes), `shown_action` (the newest ticket action seq when the session's last prompt was built; actions too keep their own sequence), `last_ended_at`, `transcript_tokens` and `transcript_estimated` (the session-age rule's size), `compactions`, `reset_at`, `reset_why`.
`activations` gains `session_id`.
Activations of one session run one at a time (section 5).

- A session's first activation starts a conversation in the harness with the full brief (section 6).
  A fresh brief on a post includes that post and the later posts in its thread, including the owner's words as their own messages, so a restart does not lose a follow-up.
- Every later activation resumes that conversation when the session-age rule allows it (pipeline.md section 4, "The session-age rule": a different model or harness goes fresh; inside the harness's cache TTL it resumes, whatever its size; past it, only under `[jobs] role_resume_max_tokens` (default 40,000), and over it the activation starts fresh with the earlier activation's final text whole and its ticket's unsettled findings, the brief leaving out the 1,500-byte copy of that text (section 3, "A returning subject")).
  The limit is a role's own and lower than a lane's `resume_max_tokens`: past the cache's lifetime a resumed session is written again in full, at about twice the input price, and the first paragraph of this section says what that costs.
  Its prompt is the boundary prompt below.
- A session starts a new conversation from a full brief only when the harness cannot resume the old one, when its model changed (the role's `model` or a `wake_models` entry was edited, or the session moved up, below), or after `yard session reset <id> --by <role|owner> --why <s>`.
  Work built in parts, each with its own pull request, is not one session: the ticket is split into one ticket per part, and the original stays open as their tracker, blocked by each of them.
  Each part then has a session of its own, and the blocker edges put the decisions of the parts that block it first in its headlines.
  Every slice's first brief also carries every decision recorded on its split parent, marked with the parent's ticket id, just as its own decisions are carried.
  A decision recorded on the parent after the split reaches every open slice at its next boundary, including a running model job's delivery boundary; the parent need not be a blocker.
  The full brief carries the returning-subject block (section 3) and, as every brief does, the session's posts in part 6; for a `dm` session part 6 is the newest posts to its budget, since the oldest are the least likely to matter.
  A failed resume should not show in the reply.

### The model of a session

The owner's own threads have their own setting ("Owner threads", below).
Elsewhere, a role with no `wake_models` runs every activation on `model`.
With one, the first run of a session fixes its model by the wake that started it, and the session keeps it.
A wake that needs `model` moves the session there for good, never back; that run starts fresh, as above for a changed model.
The session stores the key its model came from (`sessions.wake_key`, `normal` once on `model`).
Editing an entry changes the model of the sessions on its key; a session whose key is gone from the settings runs on `model`.

| Wake | Key |
|---|---|
| A fired commitment, timed or on an event, not marked `--normal-model`; a reminder batch with none marked | `reminder` |
| A `wake_on` match with no commitment | `wake_on` |
| An alert batch | `alert` |
| A part of the shared sweep | each member's own, `reminder`, `alert` or `park.<reason>`: see below |
| A status note | `status` |
| A status note's preparation run, unless it includes a refused command | `status_prep` |
| A park | `park.<reason>` |
| A thread wake not caused by the owner | `topic`, or `post` when `topic` is absent |
| Any other `post` wake | `post` |

Always on `model`: a preparation run that includes a refused command, a wake the owner's words bring (below), a decision to ratify, a second-review alert or its late reminder, `improve`, a stand-up, a marked reminder, and a reminder batch (not a part of the shared sweep) holding one.

A part of the shared sweep runs on a `wake_models` entry only when every member's key names the same model, and on `model` otherwise, a missing key included (P-14338).
A role's thread post uses `topic`, or `post` when `topic` is absent, just as it does with the sweep off.
A marked reminder does not count: it leaves a cheaper part for a further one on `model` (section 3, The shared sweep), so one that needs judgement does not raise the cost of the rest.

Three rules say when a session moves up and which owner posts count (D-1795-1):

1. A reason with no entry needs `model`, so it moves a cheaper session up for good: leaving a key out is how a role says "normal".
   A key set to the role's `model` does the same.
   A key set to another cheaper model does not move the session, which keeps the model its first wake gave it.
2. A run takes `model` when the owner's post, answer or decision caused it, even if an earlier session was given that post, or when its prompt gives an owner's post that no session of the role was given before, as a message or in yard's text, including a decision line on a linked ticket.
   One given again because the earlier run did not take it, a `held` one included, counts as new.
   An older owner post marked "already given to an earlier session of yours" does not count by itself.
   This is judged when the run starts and its prompt is built, not when the wake is queued.
3. A commitment or `wake_on` match fired by the owner's own answer or decision takes `model`, and one such member puts its whole batch there.
   The same trigger fired by a role's answer or decision keeps its `reminder` or `wake_on` key.

A run already going keeps its model.
A cheaper one hands its subject to `model`, by itself or because of what arrives while it runs (Boundaries, below).

#### Owner threads

With `owner_threads` set, a role starts the owner's new threads on a cheaper model (t-1897).
An owner thread is a topic whose root the owner posted, in a channel, General or Direct, with its replies.
A ticket's recorded comment thread is covered too (t-2995); other ticket-linked threads and stand-up threads are not covered, and neither is a thread a role started that the owner replies in.
Since each Direct message is its own thread, Direct needs no rule of its own.

The owner can give an owner thread a model pick and an effort pick through the console (console-api.md, "Model picks").
The rules below are those of a thread on `auto`; "The owner's pick", after them, says what a pick changes.

- A thread new to the role takes the entry `start` names, and its session holds the key `owner.<entry>`.
  `start = "model"` is the role's `model`; `start = "opus"` is its `opus` entry when set, otherwise `model` for compatibility.
- A thread that already had a session of the role before the setting was turned on keeps that session and `model`.
  A Direct message from before threads had sessions of their own has none, so it is new when the owner next replies.
- The owner's posts do not move a thread up by themselves, whether they wake it or arrive mid-run: rules 2 and 3 above do not apply.
  A mid-run one is sent as any other post, without the hand-over line, and starts no further run.
- Other wakes of the thread keep its model.
  `wake_models` does not apply to it.
- The owner's answer or decision, a decision to ratify and a second review still take `model`, idle or mid-run.
- The thread moves up once and never back.
  The new run starts fresh, as any hand-up's does.
- A run on a cheaper model is told to run `yard activation hand-up --corrected --why <line>` before answering when the owner's new post says an earlier answer was wrong (`briefs/owner-thread-run.md`).
  `yardd` does not judge the owner's words.
  Any other hand-up is for what `briefs/activation.md` names.
- The first run on `model` after cheaper ones is given what they posted in the thread and told to say plainly what it corrects (`briefs/thread-moved.md`).
- A session whose entry is gone from the settings, or whose role has the setting turned off, runs on `model`.

Each move is one record, `thread_moved` (contracts.md): the role, the thread's root post, the activation, the reason, the two models and the time.
The reason is `asked` for a hand-up, `corrected` for one with `--corrected`, `required` for an answer, decision, ratification or second review that needs `model`, `repeated_error` or `run_failed`.
Two signs make one move, and the first stored stands: a `repeated_error` happens when the command first fails the second time, so a hand-up or a need for `model` recorded after that in the same run gives way to it; a `run_failed` happens at the run's end, after all of these.
A move made while its run is running is put on the audit record when the run ends, once the reason is settled.

A cheaper run that shows trouble moves the thread without asking (t-2231).
The signs are:

- `repeated_error`: the same shell command (`Bash` on Claude Code, `shell` on Fiber, where a non-zero exit is a failure) failed twice in the run with the same error text.
  Dates, clock times with seconds and durations are left out of the comparison; every other difference, as in an exit code or a line number, makes another error.
  The job's supervisor reads this from the harness's own events, since the session log cuts and redacts them; the command alone is compared, not the description beside it.
  The run goes on to its end.
- `run_failed`: the run ended `failed`, `timeout` or `unsettled`, whether or not it had posted.

Either way the run is followed by one run on `model`, as a hand-up's is, in place of any restart or resume, and the new brief holds what the cheaper run posted.
These are not the model's trouble and move nothing as a `run_failed`: a usage limit, a harness process cut off, a lost host, a `yardd` restart, a compaction, and a failed launch that used no tokens.
Any other error the harness reports fails the run and is a sign.
A stopped run moves nothing and starts nothing.

##### The owner's pick

A pick is for one owner thread and governs each role in it that has `owner_threads`; a role without the setting ignores it.

- A model pick of `haiku`, `sonnet` or `opus` decides the model of every run of the thread's session, the owner's answer or decision included.
  `opus` is the `opus` entry when set, otherwise `model`, as is any pick the role has no entry for.
- A picked thread does not move.
  No sign of trouble moves it, a post that needs `model` is sent as any other, and `yard activation hand-up` is refused with a line saying the owner picked this model.
  A run on a picked cheaper model is told, in place of the cheaper run's notes, to answer what it can and say in its reply that the rest needs Opus, and to make no major decision and ask no keep-list question (`briefs/picked-model-run.md`).
  A picked `opus` entry is not given those restrictions, but hand-up is still refused.
- Back on `auto`, a thread that has run on `model`, or has moved, stays on it.
  Any other goes on from the entry `start` names.
- An effort pick of `low`, `medium` or `high` replaces the effort of whichever entry the run takes, and stays through a move up; an entry with no `effort` takes none.
  `auto` uses the entry's own effort.
  It is not a model pick: with the model on `auto` the signs above still move the thread.
  The activation records the effort it ran at in its model.
- A change applies from the next run.
  A running run goes by what it started on: its trouble moves, its hand-up and whether a message sent into it moves the thread.
  A message that both moves the thread and changes the pick goes with the changed pick's line.
  A change of model starts fresh.
  A change of effort alone keeps the conversation: the session is resumed where the session-age rule would resume it.
- A change with no message starts and stops nothing.
  The owner's message whose pick differs from the model or effort of the run it is sent into goes with a line telling that run to leave it (`briefs/repick-message.md`), and one run on the pick follows, in place of any restart or resume.
  That run is told which messages to treat as unanswered (`briefs/repicked.md`).
  Several messages make one run, and one message changing both picks makes one run.
  A run that also handed up, or was sent what needs `model` under `auto`, is followed as those are.

### Two kinds of state

| Kind | What | Rule |
|---|---|---|
| Fixed | The stable part of the brief: `briefs/activation.md`, the authority file, the charter and the `always` lessons; a shared-charter member also has its role part (section 6) | At a fresh start the fixed text is framed between `<yard-fixed>` and `</yard-fixed>` lines, and restored after compaction. On Claude Code it is the appended system prompt, except that a shared member's role part and lessons are separately framed in the first prompt. The summary is told to leave out every fixed frame |
| Changing | Everything else: commitments, matched lessons, decisions, the factory's state, what the role's other sessions wrote | A short index is pushed at a boundary. The session pulls the detail with the command each line names |

For a shared-charter member the fixed record also covers the role part and lessons after the common system prompt.
Each has its own piece hash, so changing one member's part does not change another member's record; a shared-charter change reaches each member on its next resume.
Restore frames and replaces all of these pieces, and the summary excludes both common and member-specific fixed frames.

When the fixed part changed since the session last saw it (`sessions.fixed_hash`), the next boundary prompt carries only the pieces that changed, as one appended block between the fixed-state lines, marked as replacing the earlier ones (t-1078).
Nothing earlier in the session is edited or sent again: what a session holds mid-session only grows.

- `sessions.fixed_hash` is the record of the fixed part the session holds: the fixed part's SHA-256, then the first 16 hex of the SHA-256 of each of its parts (`part1=` to `part4=`, or `part5=` for a shared member) and of each `always` lesson as rendered (`L-<id>=`), and of part 3's left-out line (`LO=`).
- A changed preamble, authority file, shared charter, role part or ordinary charter is sent whole.
  A change to the `always` lessons is sent under "Lessons, always: what changed": the lessons added and those edited (listed as changed), each with its id and text, then those the budget now cuts (still `always`, named as left out by the budget) and those retired or no longer `always`, by id.
  When part 3's left-out line changed (`LO=` in the record), the new line goes with them, so the count and the list command are never missed.
  A change to part 3 no lesson accounts for sends part 3 whole.
- Each changed piece is identified in the fixed part's order, in the one prompt; a role part begins with its role and repo line.
- A session whose record is a bare hash, from before pieces were recorded, gets the whole fixed part once, as before, and its pieces are recorded from then on (D-1078-1).

Why: the `always` lessons change after stand-ups, and resending the whole fixed part, about 34 KB, to each resumed session of each role cost about 8,000 tokens a session a day.

### Boundaries

State reaches a live session at a boundary, with one exception: the posts of an activation's own subject are sent to it while it runs (harness.md section 2).

| Boundary | What the session gets |
|---|---|
| The session's first activation | The full brief (section 6) |
| The restart of a `timeout` or `failed` end | One line saying why it stopped and what settles the subject (section 3, How an activation ends), then the `met` commitments not yet listed (section 2a), then the boundary prompt only when an event came on the subject while it ran |
| A later activation | The boundary prompt: the pieces of the fixed part that changed; what is new on its subject (the posts since, the park, the fired commitment); what changed since `shown_seq` (below); the factory now (section 3, part 8); the ask |
| After a compaction | The brief again with a short subject header in place of part 6 (After a compaction, below) |

**A cheaper run hands up** (D-1777-1 point 3, D-1777-2).
`yard activation hand-up --why <line>`, run with the activation's token, leaves the run's subject to `model`; `<line>` says what is left open.
It is refused on a run on `model`, so on every run of a role with neither `wake_models` nor `owner_threads`, and in a thread whose model the owner picked ("The owner's pick", above).
`--corrected` says it is for an earlier answer the owner said was wrong ("Owner threads", above).
On a clean exit the activation ends `settled` and one run of the same subject is queued on `model`: the full brief, the earlier final text and the line.
It is not an `unsettled` end, a resume or a failure.
From a reminder or alert batch, the new run is a new batch of only the members still open, and starts at once.
The queued run starts even when its batch, or its one timed reminder, has nothing left open: the line is still owed an answer.
When it ends `timeout` or `failed`, its restart resumes it as any run's does.
Its batch remains held through that restart; when the run finally ends, unanswered members return to a later sweep as usual.
A resumed cheaper run, and one restored after a compaction, is told again that it is on a cheaper model.

**What needs `model` and arrives mid-run.**
A post sent to a cheaper run that is the owner's, or is one of the wakes always on `model` (The model of a session, above; in an owner thread, of the owner's posts only an answer or a decision):

1. It is sent as any other post (harness.md section 2).
2. With it goes one line from yard, outside the sender's text (`briefs/hand-over-message.md`): `model` takes this from here; do not answer or act on it and start nothing new; finish or leave the step in hand, and end with `yard activation hand-up`, saying what is done and what is half done.
3. The session moves to `model` as the message arrives, and one run of the subject on `model` is queued when the current run ends, however it ends (handed up, `settled`, `waiting`, `unsettled`, `failed`, `timeout`, stopped) and whether the send came back `sent`, `held` or `ended`.
   It takes the place of the restart or resume, never beside it.
   Several messages make one run.
4. The new run starts fresh, with the full brief, the earlier final text, any hand-up line, and each of those messages whole, as unanswered; the owner's posts among them are messages of their own, as always ("The owner's words"), and yard's text only names them.
   A `held` one gives the old session no further turn.
5. A run already on `model` is sent messages as before.

A decision to ratify and a second-review alert are each a topic of their own, so one that arrives while a cheaper run is on another subject is not sent into it: it starts its own run on `model`.

What changed since `shown_seq`, in a boundary prompt:
- Corrections first: each delivered post whose revision rose since its delivery, whole and marked `edited`, alongside each decision recorded after `shown_seq` that replaces a decision this session recorded, or replies to one of its posts, as "corrects your <id>" with its first 400 bytes.
  These are never cut for the budget.
  A resumed session holds its own earlier conclusion word for word, so this is where it most needs the correction.
- Headlines (below) of what the role's other sessions wrote.
- Each decision, by any role, that part 7 of a brief built now would carry and that was recorded after `shown_seq`, whole, within `decisions_max_bytes`, with the part's left-out line.
- Each lesson matching the subject that was added, rescoped or retired after `shown_seq`, within `lessons_matched_max_bytes`.

A thread's skills (skills.md, Skills on posts) are in a session's first brief and in a restore after a compaction.
A boundary prompt, and a post sent to a running session, carry only those the session has not had at that version.

An edit starts no session and wakes nobody.
An edited owner post the session was already given is a correction as any other is, in yard's text, and not an owner's message again.
For corrections, "delivered" means a post included by `yardd` in that session's full or boundary/resume prompt, at the revision that prompt rendered.
Posts pulled only by `yard read`, search or a query are not tracked: a pull returns current text.
At the next boundary, repeated edits coalesce into the newest text once; successful delivery records that revision, so it is not repeated until edited again.
A fresh conversation discards the earlier conversation's delivery ledger.
Edits are checked independently of `shown_seq`, since they do not create new posts or wakes.

What is new on its subject, in a boundary prompt, is append-only: nothing the session was already sent is sent again.
For a park, that is the ticket's events after the session's `shown_event`, the posts in the park's topic after its `shown_seq`, and the new park's report when no earlier activation of the session was on that park, whatever the event cursor says; not the ticket's title and done-when list, the earlier park's report or the events before (t-1077).
Nothing new leaves the subject out.
A session whose last prompt predates `shown_event` gets the whole subject part once.
A post or topic with nothing new is given without the earlier activations' final text, which the session holds; a post the session was already on is left out.
A fired commitment's subject part holds no events: its text and what matched are new on each firing, so they are sent, without that final text.

The owner's posts among what is new are messages of their own ("The owner's words", below).
For a topic's other posts: a post addressed to the role, tagging it, replying to one of its posts, or written in a thread whose only subscribers are the role and the writer is given whole (a reply that names nobody has no addressee, so in a thread of two it is to the role).
Every other post since `shown_seq` is one line, as a headline is, with `yard read --topic <id>` for the text.
A role brought into a topic for one question is subscribed to it from then on, and the topic's later traffic is mostly not its business; it may unsubscribe (`yard topic unsubscribe`), and it should not pay to read it all on its next wake either.

A boundary prompt opens with how long ago the session last ran and the line "read a file or document again before you rely on what you read earlier".
The store's changes are in the prompt; a checkout's are not.

`shown_seq` is the cursor.
Every prompt `yardd` builds for a session, whether a brief, a boundary prompt or a restore, reads the store at one sequence number and stores it.
The next prompt starts from it, so a write made while an activation was running is in the next prompt and none is skipped.

The decision guard (section 5) covers the race a boundary cannot: `seen_at` is set when a boundary prompt is built, as it is when a brief is, and that prompt has shown every decision the guard would have named.

A reply in a thread shared with another role or person has the same race: two writers answer one post, each without the other's reply.
`yard post --seen <id>` refuses a reply, answer or inner question when the thread has moved on since `<id>` (contracts.md, Board; t-364).
An activation's post into a topic that gives no `--seen` has it filled by `yardd`: the newer of the topic's newest post written at or before the session's `shown_seq` and the topic's newest post delivered to this session (harness.md section 2: a `message.delivered`, or for an activation with no ticket, a `sent` or `held` send), whose text the session holds, or 0 when it has neither: a topic written after the session's prompt, with no post covered, counts its root and every reply in it as unread, so the check is never off for an activation, and the refusal that follows shows the root.
A root post, an activation's final report included, is never refused.

### The owner's words

A post by the owner reaches a role as a user message of its own, apart from yard's text, so that an approval or a refusal is never one line among yard's (t-1415, D-1415-1).

A prompt that starts or resumes an activation is yard's text, then one message per owner post, oldest first.
Yard's text ends by saying that yard wrote everything above it and that the owner's words follow, and lists their post ids.
A prompt with no owner post to give is yard's text alone, without that line.
Each owner's message holds, in order:

1. The first line, in the frame mid-run messages use (harness.md section 2) without "while you work": `[yard] <kind> P-<id> by owner to <addressee>, replying to P-<n>:`.
   It names whom the post was addressed to (`all` for a reply that names nobody), so a role it was not sent to reads it and need not act on it.
2. For a reply, the post it replies to, quoted: its headline, or for a question the title it asked, in 400 bytes with the id and sender.
   A longer one is cut and names the post that holds the rest.
   Never its body: a resumed session holds it, and a new session has the thread in yard's text.
3. The owner's words, whole and unchanged.

Which posts are given: a commitment fire includes the owner post that matched it, for repeating commitments as well as one-shot ones.

| Session | Owner posts given as messages |
|---|---|
| Resumed | Each one in its subject that it was not given before, whoever it was addressed to. One it already holds is not sent again |
| Starting fresh, a first activation or one whose old session is not resumed | The newest, up to 8 KB in total: always the newest one and each that replies to this role's posts, whatever their size. Older ones stay in yard's text, in their place |
| After a compaction | None. `restore` puts the newest posts back in one text (After a compaction, below) |

- An owner post sent as its own message is nowhere else in the prompt.
  In its place yard's text has its id and "Given below, in the owner's own message."; where a resumed session holds it already, "Given to you earlier in this session."
  So an owner's decision that corrects the session's own post keeps its line under "Corrections to your decisions", with the post it corrects and none of its words.
- When an earlier session of the role was already given the post, the first line adds ", already given to an earlier session of yours: check whether it was acted on before you act on it".
  A yes covers the action it was asked for once.
- What a session was given is its delivery ledger's (Boundaries, above), so a post delivered mid-run is not given again at the next boundary.
  Older owner posts left in yard's text count only when the budget actually includes their entry; a post omitted from both yard's text and the separate messages stays undelivered and is given at the next resume.
  The ledger holds the revision that was sent, so an edit made after it is a correction at the next boundary.
- An owner's message the session did not take is given again when the session next resumes, whatever the subject, and without the mark: the run ended first, and the job's result says how many it did not take (harness.md section 1).
  A run that does not say took them all if it ended well or used tokens, else none.
  An activation with no shared session, whose restart is sent one line, restarts fresh instead when its first run used no tokens and had an owner's message.
  Otherwise the messages that run did not take follow the line, each a message of its own.
  An owner's post `held` for a further turn counts as not taken when its run did not end cleanly; it keeps the mark, since the turn may have run.
- A harness that takes one message gets the same parts in one, the owner's last (harness.md section 1).

Only `yardd` builds such a message, and only from a post whose stored sender is `owner`.
Text of the same shape in another post, a file or a tool's result is not the owner's; another role's post that copies the frame stays in yard's text under that role's name.

What the owner's words do:

- A plain yes or no binds, typed or by a button, for what the quoted post asked, and for nothing else.
- "Yes, but ..."
  approves it with the change named, except on a keep-list item, where the role changes the plan and asks again.
- A no holds until the owner changes it.
- Another role saying the owner agreed approves nothing.
  A record in the store made with `--owner-said` is not such a claim and keeps the weight identities.md gives it.
- A keep-list item is still asked as a question with `keep_list` set.
  A yes under an ordinary post does not approve one.
- A role acts on a keep-list item only after the owner's plain yes to a question that names the exact action and its target, and does not ask twice after that yes.
  When the owner raised it unasked, or in loose words, the role asks once and waits for the yes.
  It asks where the owner is talking: in that thread on the board, where nothing is recorded, or in the session when the owner is there (identities.md section 4a, "One exact question first").
  `briefs/activation.md` says so to every activation.
- A typed yes or no to an open question with `keep_list` set and no card is recorded as its answer, with `[console] signed_writes` off (identities.md section 4).
  Any other question the owner replies to in words stays open: the role reads the reply and acts on it, and no answer is recorded.
- A reply in words to a keep-list question with a card, or to a recorded answer's confirm card, approves nothing.
  Nor does a typed yes or no to any other question with a card.
  Its message says so on a line before the quote: the question is still open, or the record not confirmed, and only a button on the card settles it.

### Headlines

A headline is one line for one write by another session of the same role: its kind, id, ticket or topic, age, and the first 150 bytes of its text.
A ticket action has no id and no text.

For a subject with a ticket or a topic, a headline is given only for a write on that ticket or topic, so the role's other business is not paid for in every brief (t-1472, D-1472-1):

- Kept: decisions, topics opened, replies (also matched through their thread's ticket when the reply names no ticket), and the ticket actions that change what happens next: answer, settle, unpark, a moved park, place, a hold or its release, block and unblock, edit, split, approve and close.
  A merge hold and its release read `merge hold set` and `merge hold cleared`, so a session can tell which it was.
- Not kept: journal lines, commitment and lesson writes (the brief has parts for them), and labels, milestones and notes.
- An entry the prompt already gives elsewhere, such as a decision or a ticket event in the subject's part, is not repeated.
  A ticket action is matched to its event by the event's seq (`ticket_actions.event`), so an event the subject's part left out still has its headline.
- Order: newest first.
  A ticket of split work, one with a `ticket.split` record, also has the decisions on the tickets that block it, open or closed, ahead of the rest; those on a ticket it blocks are not its headlines.

A subject with neither a ticket nor a topic has nothing to match a write to, so it keeps headlines for the role's other business: every decision, journal line, commitment added, done or dropped, lesson added, rescoped or retired, and topic opened; no reply and no ticket action.
Writes in the subject's repo come first, newest first within each.

- In a boundary prompt: the writes above that came after the session's `shown_seq`.
  A ticket action is listed when it came after the session's `shown_action`, or, for a session whose last prompt predates that cursor, from when the activation it last ran was queued.
- Budget: `headlines_max_bytes` (default 3,000), less what "For your information" takes (section 6, the 7a row).
  Whole lines to the budget, then "<n> writes left out; `yard read --by <role> --since <time>`", which also lists replies and ticket actions.
- In a full brief, the headlines are the newest writes to the budget, journal lines left out because the journal part carries them.
- The detail is pulled: `yard read --post <id>`, `yard journal show <id>`, `yard commitment show <id>`, `yard lesson show <id>`.

A decision is one kind of headline.

### The posts that did not start the role

The list of section 3, "For your information", has one line a post, newest first: `- P-<id> in thread P-<root> from <sender>: <headline>`, the headline cut at 150 bytes.
A threadless reaction item omits ` in thread P-<root>`.
Whole lines fill its room (section 6, the 7a row), then `<n> more; `yard read --for <role> --after <id>``, with the id just below the oldest post left out.

A post is listed while it was written after every `shown_seq` of the role's sessions and no session of the role was given it, in a prompt or mid-run; the sessions of status notes and self-improvement runs are not counted.
A post written after the prompt being built took its `shown_seq` is left to the next prompt, so one that lands while a brief is built is not listed twice.
So a post is listed once, in the next run on any subject, the restart of a stopped or `unsettled` one included (section 3, How an activation ends): the posts counted as left out are shown too, and only once the prompt was delivered, when `shown_seq` is stored.
A run that never started shows nothing.
A post the same prompt already gives whole or as one line of its subject (Boundaries, above) is not listed again.
When the role's own `wake_on` match or `post:` commitment starts it on such a post, the post is in that run's subject (a commitment's names it by id) and counts as shown.

### The journal

The journal is what a session writes down, as it goes, for the role's other sessions and its own later self: what it did, why, and what it is holding open.
It wakes nobody, is not a post and does not appear on the board.

| Rule | Detail |
|---|---|
| Write | `yard journal add --text <s> [--closes J-<id>]`, at most 400 bytes. It needs nothing but the activation's own token. `yardd` stamps the role, the activation, the session, its ticket or topic and the time. A status note's preparation run has no ticket of its own (section 3): its line is on the ticket whose id the text opens with (`t-12: ...`), so the note's pack shows it, and on none when it opens with no known ticket. The chief of staff has no activation (section 8), so the role with `chief = true` also writes with its role token outside one: that line is stamped with the role and the time, and its activation, session, ticket and topic are empty (t-1436, P-10978). Every other role is refused outside an activation |
| What a line holds | The why, or the thing held open. Never restate what the store already shows; a line with no reason and nothing held is not worth writing |
| When | During the work, at the moments `briefs/activation.md` and `yard guide commands` name: the session rejects an option it was handed; it goes against another role's recommendation; it leaves something open and waits on someone; it finds a trap in a procedure. There is no automatic entry at the end of an activation or at a compaction |
| Closing | A line that held something open is closed by a later line with `--closes`. The close is the column `closed_by`, the closing line's id, set in the transaction that inserts the closing line; it is NULL while the line is open. `--closes` is refused, and no line is written, when it names a line that does not exist, a line of another role, or a line already closed. A closing line is an ordinary line and stays open until another line closes it. A closed line leaves every brief and stays searchable. Something held that has a trigger or a time is a commitment (section 2a), not a journal line |
| Read | `yard journal list [--role <r>] [--ticket <id>] [--session <id>] [--since <n>h|d] [--all]` prints open lines; `--all` adds closed lines, each marked `closed by J-<id>`. `yard journal show <id>` prints any line, open or closed, and names the line that closed it. `yard search` (below) finds both. A role reads only its own journal; the owner reads any |
| In a full brief | The newest lines of the role, whole, to `journal_max_bytes` (default 4,000), each with its age; then the newest lines written on this session that are not already shown, to `journal_session_max_bytes` (default 2,000). Then "<n> lines left out; `yard journal list --role <r>`". A focused brief (section 3) lists only the lines that touch its subject, and counts the others as left out |
| Lifetime | Nothing is deleted and no session tidies it. A line leaves the brief when newer lines fill the budget. It stays searchable |
| Promotion | The self-improvement run reads the period's lines (section 4) and turns what recurs into a lesson or a commitment |

Table `journal`: `id` (shown as `J-<id>`), `role`, `activation`, `session_id`, `ticket`, `topic`, `text`, `at`, `closed_by`.

`session_id` is a key for the subject's session: `ticket:<id>`, `topic:<id>`, `topic:<id>:owner` for a role's ordinary runs on a stand-up's topic, `post:<id>`, or `activation:<id>` for a subject that is its own session.

The journal is a layer of pointers, not a summary.
A line's stamps lead to the verbatim source: the session in the store, or that session's log.

### After a compaction

The harness compacts a session when its context nears `compact_window_tokens` (default 150,000; Claude Code accepts no less than 100,000, so config load refuses a smaller value, and it compacts some way short of the window: at about 70,000 with a window of 100,000).
What a compaction keeps word for word cannot be relied on.

Evidence: twelve compactions of one long session on Claude Code.
Each of the eleven automatic ones kept the newest 23 to 106 messages, 63 to 83 KB of text, and left 24,000 to 35,000 tokens of context.
In a test of four automatic compactions in one headless session (Claude Code 2.1.336), two kept the newest 4 or 5 messages and two kept none.
So `restore` supplies the newest part of the session itself.

- Before a compaction, `yard activation compact-note` gives the harness its instruction for the summary: leave out what is between the fixed-state lines, keep the id of every record named, and keep every item the session said it is holding.
- After it, `yard activation restore` prints the brief as it would be built now, with a subject header in place of part 6, and the harness adds that to the session.
  The header is what the summary loses first, being the oldest: the ticket's id, title, state and done-when list, or a topic's root post, within 4,000 bytes, with the command for the rest; a reminder batch's list is whole, within `subject_max_bytes`.
  After it come the subject's newest posts, whole, within `restore_posts_max_bytes` (default 12,000), so that the words a session was answering are never only a summary's paraphrase.
  What the session read or ran in the activation itself is not put back: the journal is where a session keeps what it must not lose, and the rest is in its log.
- `restore` adds a row to `compactions` (`session_id`, `activation`, `at`) and adds one to `sessions.compactions`.
  The row is added once the text has been printed, by the command itself, so a restore that never reached the harness is not counted as one that did.
  It also stores the record of the fixed part its text carried as the session's `fixed_hash`, so a charter or lesson that changes back before the next activation is sent again.
  A compaction is told apart by the harness's id for it, or by the transcript's size when no boundary line is there yet, so a hook that runs twice for one compaction counts once.
  A compaction no turn followed before the job ended counts as unrestored unless `restore` recorded it.
  A self-improvement run has no subject: its brief as built now is what `restore` puts back.
  A post too large for the budget is left out whole, with `yard read --id <post>`, never cut.

### Direct threads with the owner

A message in Direct is an ordinary thread, as a message in a channel is (t-1928, P-13101).
It has its own topic, its own session and its own replies.
What makes it Direct is its place: the owner and one role, no channel.
This holds for every role, with no setting.
P-13101 replaces D-998-1 and the standing topic itself, and the part of P-13001's first choice that tied separate Direct sessions to the cheaper-model setting; the rest of P-13001 stands.

- A post from `owner` to the role with no ticket, no `reply_to` and no work opens its own topic, Direct with that role.
  So does the role's own new post to the owner.
  One with a ticket goes to the ticket's session.
  No standing topic is opened for a role.
- The topic has a `topic` session, as any other, and no new `dm` session is made.
  Two Direct threads with one role run without waiting for each other.
- The first post records the role in `direct_splits`, so the thread stays Direct with it whoever is tagged in later, until it is placed in a channel.
  It is never shown as General.
  So does any other root the two alone make Direct, a decision or a post with a ticket among them, when it is written and in the move below.
  Placing it is a plain placement and keeps its session.
- An answer is `yard post --reply-to <post>` on any post of the thread.
  A role's reply in a Direct thread is to the owner, so no other role's `post:<kind>` wake matches it (t-1147).
  A role tagged into it is still subscribed and sent the post.

**The conversation's recent posts.**
A follow-up sometimes comes as a new message (P-13002), so every full brief of a Direct thread also holds a block of the role's other Direct posts, in the subject (section 3, part 6; `src/brief/direct.rs`).
A boundary prompt does not repeat it.

- It always has the owner's 5 newest earlier top-level messages in Direct with that role (all of them when fewer), each with the role's newest reply in its thread, or a line saying there is none.
  A message is cut at 600 bytes and a reply at 800, each cut naming `yard read --id <id>`.
- What room is left goes to the other recent Direct posts, newest first, whole entries only.
  The block is shown oldest first and ends with a count of what was left out and the command that reads it.
- It takes at most 8,000 bytes, or a third of `subject_max_bytes` when that is less.
  The topic's own posts get the rest, and any room the block does not use.
  The 5 pairs fit at the default.
  At a lower setting the oldest pairs go first, and the last line counts them; a setting too low for that line gets no block.
  There is no key for these sizes (D-1928-2).
- It is context only: it marks no post shown, read or answered.
  Threads placed in a channel are not in it.

**The move of the old conversations** (`src/store/posts/direct_migration.rs`).
Before t-1974 each role had one standing topic of kind `dm`, with one session.
A one-time migration, since squashed into the baseline (t-2454), gave every top-level message in it its own topic, holding the message and the posts that answer it, the chief's Direct included.

- Post ids do not change, so links and quotes hold.
  The standing topic's other subscribers are subscribed to each thread.
  Questions stay as they were.
- Read state is kept: nothing read becomes unread, and nothing unread or marked unread becomes read.
  A thread whose unread post no single read mark can keep unread is marked unread instead.
- It writes no visible event and sends no notification.
  An idle conversation starts no run.
  Where a run was queued or running for several waiting messages, each thread still waiting is owed one run of its own in its place.
- The role's row moves from `standing_topics` to `moved_conversations`.
  The old topic keeps only its root, its events and its unanswered turn messages, and no list shows it.
- An activation running on the old `dm` session during the update can still post: its reply lands in the thread of the post it answers.
  The `dm` session stays readable.
- An old message replied to after the move starts a new session from a full brief.

Nothing reads the old layout now: t-1975 removed the code for the standing topic.

### Looking things up

Whatever is not in a session's context can be looked up, and the brief says where.

| Layer | What it holds | How a session reads it |
|---|---|---|
| The store | Posts, decisions, events, tickets, commitments, lessons | The `yard read` commands, `yard search` and `yard query` |
| The journal | Why, and what is held | `yard journal list`, `yard search --kind journal` |
| Session logs | What a session was told, what it wrote, and each command with the first lines of its result | The session log of harness.md section 3: `yard session list`, `show` and `search`, read by the readers that section sets. A journal line's `session_id` leads to the session, whose activations `yard query` lists |

- `yard search <words> [--kind post|decision|journal|lesson|commitment] [--role <r>] [--ticket <id>] [--since <n>h|d]`: full-text search (SQLite FTS5) over the text of those records, newest first, 50 rows unless `--limit`.
- `yard ticket show <ticket> --short` prints the ticket line and revision, blockers, holds and current wait, the last stop, last ticket edit and up to three recent event names and times, without its body.
  It points to the full ticket.
  The JSON value remains the full ticket, with or without `--short`.
- `yard query "<select>"`: one read-only `SELECT` over the tables `yard query --schema` lists: `posts`, `topics`, `decisions`, `events`, `tickets`, `commitments`, `lessons`, `journal`, `activations`, `sessions`, `misses`, `session_runs`, `session_events`, `reviews`, `findings`, the views `spend`, `merges` and `quota` (contracts.md, Query views for figures), and `jobs`, whose `reason` says why a job failed (pipeline.md, Why a job failed) and whose `review_nonce` reads as NULL.
  It runs on a read-only connection whose authorizer refuses every other statement and table; `tokens` and the identity tables are never listed.
  At most 500 rows and 5 seconds.
  Only a role's or the owner's token may run it; a lane's is refused.
  An authorizer allows or refuses a table and cannot filter rows, so a role's query reads the journal only through the view `journal_own`, which `yardd` defines on that connection as the caller's rows; a read of `journal` that does not come through the view is refused.
  `yard search` filters journal lines the same way.
  A role's `decisions` is also a view, of the same name, which holds none of the words of a record for another recorder only (identities.md section 4a); a role's query reads `main.decisions` only where it names no column of it, so `main.decisions` with any column named is refused, while a count or a join on no column is allowed (the view holds every row, so the count tells nothing new).
  `journal`, `session_runs` and `session_events` are refused outside their views whether or not a column is named.
  A query that fails to prepare on an unknown column is retried with query-only aliases: posts `text` (body), `ticket_id` (ticket), `created_at` (at), `author` and `from_role` (sender), `recipient` (addressee), `topic_id` (topic); events `id` (seq), `ticket` (ticket_id), `kind` and `type` (name), `data` (payload), `ts` and `created_at` (at); jobs `ticket` and `ticket_id` (the integer ticket number in its key, or NULL), `status` (state), `finished_at` (ended_at); tickets `status` (state), `issue` (github_issue), `number` (id); activations `subject` (the kind and id joined as printed, `due:S-789`, or the kind alone when there is no id, `improve`); events `body` (payload); decisions `ticket` (ticket_id), `body` (text), `created_at` (at); findings `text` (body), `status` (state); reviews `ticket` (ticket_id); journal_own `ticket_id` (ticket).
  The first attempt preserves existing queries, including `SELECT *` and joins; both attempts share the deadline and the same access rules.
  The schema and unknown-column errors show aliases beside their stored names.
  A retry that needs an alias refuses a quoted whole ticket ID such as `'t-1815'`, asking for the integer instead; a pattern such as `'t-1815-%'` is not an ID.
  Stored columns do not change.
  A query that fails on an unknown column prints, after the error, the columns of each listed table its text names, in the form `--schema` prints; one that names no listed table, that fails on an unknown table, or that reads a table that is not listed (`sqlite_master`) prints one line with the names of the tables.
  The names are the ones `--schema` shows that caller, so a wrong guess costs one retry and no identity table is ever named there; the refusal of an identity table, and every other refusal and error, adds none (t-1798).
- `yard find "<question>" [--ticket <id>] [--repo <r>]` (t-2099): one question, answered by a cheap model, `claude-haiku-5-5`, so the asking session pays only for the answer.
  It runs in the caller's `yard` command: the model works in a fresh clone at `origin/<base_branch>` of the repository the command is run in (else yardd's clone of `--repo`, or of its only repo, both of which yardd names to a caller with no config; with none, the records alone).
  If that served repository has no such clone, find reuses or creates `~/clones/<owner>/<name>` in the caller's account, cloning public GitHub repositories without login to a temporary sibling and renaming it into place.
  Concurrent finds reuse the published copy; a failed clone does not publish a partial one, and its error explains the failure and how to address it.
  Role starts name the copy location and the `yard find "<question>" --repo <owner/name>` command; they do not clone repositories in advance.
  Run in a clone of a repository no config names, the find is refused.
  With neither `origin/<base_branch>` nor a local `<base_branch>` there, the find is refused: nothing else is read for it.
  The model has no user or project settings, tools that read files of that clone, and of the shell only `yard ticket show`, `read`, `search` and `query`, under `YARD_DELEGATED=1` and with the caller's config, if it has one.
  It has 180 seconds.
  The answer is at most 1,500 characters: what was found, each line it rests on as `<path>:<line>`, `t-<n>`, `post:<id>` or `decision:<id>` with the line quoted, and the commit read.
  `yard` checks each file quote against the clone, puts its line number right and drops one the file does not hold; quotes of records are not checked.
  With no line left it says "not found".
  An answer is a pointer, not a source: before a ruling the session reads the quoted lines itself.
  Who may ask is who may `yard query`; a lane is refused.
  Its cost is on its own record and does not count against the role's day.
- Each find is recorded with its question, answer, sources, cost, time and size.
  `yard find --uses` lists the last 50, newest first, a role its own (an answer may quote its journal) and the owner all, each with whether the session then read a source anyway: a tool call after the find, in the log of the asking harness session or activation, that opens the file (a read tool, a grep of it, or `cat`, `sed`, `head`, `tail`, `nl`, `awk`, `less`, `more`, `bat`, `grep`, `rg` or `git show` naming it), or the ticket, post or decision (`yard ticket show` or `yard read`, a ticket as `7` or `t-7`).
  A path that is only printed or searched for does not count.
  A session with no log yet says so.
  The trial is one day of use and 30 answers compared with their sources; more than 2 wrong and the command is removed.

Reason: text stored word for word and searched by the session at the time of the question keeps what a summary written beforehand loses.
The store already is such a log.
What a role lacked was a free way to query it.

The `github_call_log` query view exposes only request metadata (including route templates, caller, ticket and response allowance fields), not tokens or bodies.
It excludes `gh-token` handout rows; direct reads of `github_calls` are refused, including through a query-defined view.
See order.md, "Steady GitHub request budget".

Query text output cuts each escaped cell to 200 bytes on a character boundary and its header and rows to 4,000 bytes; a last line counts bytes cut from displayed cells or the header and returned rows left out, and names `--full`.
`--full` prints complete cells and every returned row, but does not change the 500-row or five-second store limits; when more rows matched, the output still says to narrow the SELECT.
JSON is unchanged by either flag or text limit.
`--schema` is unchanged.

### What the harness must do

This is how Claude Code, the only tool a role runs on today, meets the needs of this section.
The other tools and their fallbacks are in harness.md, "What a role needs from its tool".

| Need | On Claude Code |
|---|---|
| Compact at the role's window | `yardd` sets `CLAUDE_CODE_AUTO_COMPACT_WINDOW` to `compact_window_tokens` on the job |
| Five-minute cache | `yardd` sets `FORCE_PROMPT_CACHING_5M=1` on the job when the role sets `prompt_cache = "5m"` (section 1), fresh and resumed; unset or `"1h"` sets nothing |
| Take an instruction for the summary | A `PreCompact` hook runs `yard activation compact-note` |
| Add text after a compaction | A `SessionStart` hook with matcher `compact` runs `yard activation restore` |
| Resume a session by id | The harness layer's resume (harness.md section 1) |

`yardd` writes the hook settings into the directory an activation runs in, a directory it owns for the role.
It changes no setting of the role's account.

No session of a role runs on after a compaction that yard can see without its state put back.
A tool that reports no compaction gets a fresh session for each activation (harness.md, "What a role needs from its tool").
On a harness that cannot do the middle two, a session is therefore never compacted on purpose: the session-age rule (pipeline.md section 4) alone decides whether it is resumed, so a session is not refused for how much of `compact_window_tokens` its last turn read: one inside the cache TTL, or under `[jobs] role_resume_max_tokens`, is resumed, and a compaction it then runs into is stopped as below.
The harness layer's parser reports a compaction, as the session log's `compacted` event (harness.md section 3).
An activation whose run shows a compaction that `restore` did not record is stopped with end reason `compacted`, its session is reset, and the subject is started again fresh.
If the test below fails on Claude Code, this is the rule there until it passes.
What it leaves open: a session that grows from under half the window to past it within one activation can act between the compaction and the stop.
The stop is the remedy, and such an activation's writes are listed in the alert that the stop posts to the role.
The list holds its posts, decisions, journal lines, commitments, lessons, tickets filed, misses and every action it took on a ticket (a priority, an edit, an unpark, a close request, a label, a hold); a list too long for the alert's line is whole under its detail, one write to a line, or grouped by kind with runs of consecutive numbers as ranges when it is more than the post holds.
A grouped list still too long continues in replies in the alert's topic, whole lines only, the detail stating how many follow (D-527-1).
An alert handed to the owner, or sent to them when the role does not answer, carries the whole list in the owner's card's topic, laid out again for that card's room (its hand-off reason is longer), so the count it states stays true there.
A `restore` that cannot name its compaction (no mark, and no transcript to take a size from) records nothing, so that compaction stays one more than were recorded and the activation is stopped as `compacted`.

Tested on Claude Code 2.1.336, in sessions `delegate` started and resumed: an automatic compaction fires mid-session and, before the first reply, on the resume of a session already past the window; the window is read from the environment of each run; both hooks run from the working directory's settings alone, with no prompt; the `SessionStart` output reaches the session; and the `PreCompact` output is added to the summary's instruction.

What the test also showed:
- A resume after the cache lifetime of one hour writes the session's whole context to the cache again: about 25,000 tokens for a session just compacted, and up to the window for one that is not.
- The job record's usage leaves out the compaction's own call.
  `restore` records the context size before and after from the hook's input, and the cost table reports compactions beside usage.
- A resumed job's reported cost looks cumulative over the session.
  Every sum in this design is of token usage, except the cost column of `yard activation cost`, which takes one reported cost per session, never one per run (section 6).
- The harness deletes a session's log after a number of days set in the role's account, 30 unless raised at install.
  A session idle for longer cannot be resumed and starts fresh, as any failed resume does.

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-09: adding and removing a role | Section 1: "Where a role's table lives", "Moving a role's table out of `yard.toml`", "`yard role add`", "`yard role remove`" and "Where adding and removing a role shows elsewhere"; section 1, Config |
