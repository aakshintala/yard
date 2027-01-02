## 3. Activations

Every role prompt, including a resume or restart, carries a line immediately above its ask stating the owner's availability, its change time if any, and the last time the owner posted or answered if any, in Pacific time.
The line says away is not approval and anything needing the owner's yes still waits.
It is outside the fixed part and every size budget; a change starts no activation and is not sent to a running session.
`yard status` shows the same line read only; lane jobs do not receive it.

A role can run `yard guide` to list the on-demand guides, or `yard guide <topic>` for `question`, `commands`, `decision`, `query`, `lesson`, `channel`, `merge`, `flake` or `release`.
Each includes guidance and command forms; `question` includes the keep-list procedure and worked cards, and `query` names the tables and the command for their current schema.
The guides are built into the CLI and need no service.
The activation preamble keeps only what every session needs at its start; the rest of its guidance is in these guides.
It gives one line per command, made from the command definitions (`cli/command_forms.rs`) with every required flag, at most 150 characters each; the note and commitment forms also state their conditional text requirements: `unpark`, `ticket edit`, `ticket place`, `answer`, `ticket new`, `commitment add`, `ticket hold`, `note`, `post` and `ticket mark` always, then `activation end`, `read`, `resolve`, `settle`, `approve` and `journal add` while the preamble stays within its limit.
`yard guide commands` lists all of them.
A refused question or decision post points to its guide without changing the refusal's meaning.

An activation is one session `yardd` starts for one subject.
Which model it runs on depends on what woke it, when the role sets `wake_models` (section 10, "The model of a session").

| Subject kind | Starts when | Subject id | Ticket |
|---|---|---|---|
| `topic` | Another name posts in a thread the role is subscribed to (a thread opened to the role, a post in one it is in, or a tag: console-api.md, Who gets a post), unless the post's `--fyi` names the role. A post by a configured role starts the role only when it concerns it: it names it (the root's addressee, an `--ask` or `--to`, or a root to `all`), it is a `--reply-to` of the role's question or decision, or of a post of the role's that names the writer, or the role's newest ended run that had the thread as its subject or posted in it ended with a declared wait on the writer (console-api.md, Who gets a post; t-1465). The owner's reply starts only the roles it is for (console-api.md, Who gets a post; t-3019) | Root post id | The topic's ticket |
| `post` | A `post` from `owner`, or an `alert` (except batched yardd alerts, below) or `decision` post (a decision to ratify), is addressed to the role outside a thread (`yardd`'s alerts include a merge waiting on the role's second review of a head, move.md, "A second review for named paths"; t-1158); or an `answer` or `decision` from `owner` is addressed to the role, in a thread or not | Post id | The post's ticket |
| `park` | A ticket parks with a reason in the role's `parks`, and the stop does not wait for the shared sweep (below), whose run is a `due` one; a role's own stop starts no run of it (parks.md section 2, A role's own stop). A stop's `--until` trigger unparks with no run, and one that can no longer fire starts the taker (parks.md section 2, A stop can say when to unpark) | The `parked` event's seq | The ticket |
| `due` | A commitment fires, or a `wake_on` trigger matches | Commitment id (an event reminder, or `--on-time`), a reminder batch written `due:R-<batch id>` (the other timed ones), a part of the shared sweep written `due:S-<part id>` (The shared sweep, below), or the matched record; for a match of a repeating commitment's trigger, its `due` post, written `due:F-<post id>`, so two matches before the role starts are two activations, each with its own ticket (an `every:` fire has no match and goes to a sweep) | The trigger's ticket; none for a batch |
| `alerts` | With the shared sweep off, the fixed 10-minute sweep finds pending yardd alerts for the role (below) | Batch id | None; each member names its ticket |
| `improve` | The self-improvement run is due (section 4) | None | None |
| `status` | The repo's status note is due, or `yard status --note <repo>` asks for one (The status note, below) | The note's id, written `status:<id>` | None |
| `status_prep` | A status note is due or asked for, and its role has a park or a repeated failure to handle first (The status note, The preparation run) | The preparation run's id, written `status_prep:<id>` | None; its list names each ticket |

### Alert sweeps (t-1281, D-1281-1 and D-1281-3)

This is how alerts are swept with `sweep_minutes = 0`.
With it above 0, The shared sweep (below) replaces the clock and the batches; what counts as delivery is the same.

Delivery is active in t-1283, on the storage prepared by t-1282.
`alert_delivery` keeps each alert post, recipient role and answering reply; `alert_batches` keeps the role, fixed sweep time and end time; `alert_batch_members` keeps the original post membership.
Registration is explicit, so migration neither enrolls existing alerts nor changes their wakes.
Replies update only delivery state, not the alert's condition or resolution.

Every yardd alert to a role is batched except an alert for a merge waiting on that role's second review (move.md, "A second review for named paths"), including its reminder card, and the alerts of a red release run (`release:<repo>`) and a failed listed workflow (`workflow:`; order.md, "A failed listed workflow starts the repo's role"; t-1721).
Each such exception starts its own activation immediately and pulls no pending alert forward.
Owner, role and lane posts keep their existing immediate wake rules.

Sweeps run at fixed 10-minute clock boundaries (:00, :10, :20, :30, :40, :50), not ten minutes after an alert.
At a sweep, recheck pending alerts, resolve those whose causes cleared (including an undelivered alert whose ticket closed), and queue one `alerts` activation per role with any left.
Its frozen membership lists each alert's ticket, kind and post id.
A shared CI failure-group alert also lists every grouped test in its entry, including names moved to the post's detail by the board's display budget (pipeline.md, "One failure on many tickets").
Alerts arriving while a batch is queued or running never join it; they wait for the next sweep.

Immediately before launch recheck only those members: omit cleared or answered alerts, resolve cleared ones, and launch nothing if none remain.
Never rebuild the batch or add new members at launch.
Each batch gets a fresh `alerts` session, one per sweep, never resumed.

An alert is delivered only when its role replies naming that alert post with `--reply-to <post id>`.
A general post answers none.
A reply marks it answered for wake purposes, not resolved: a condition alert remains open until its cause ends.
Answered alerts never enter a later sweep.
When the batch ends for any reason, including failure, timeout, stop or yardd restart, each listed alert that has no reply and still holds returns to the next sweep.
There is no retry inside the batch and no resume of its session.

Batching unrelated conversation subjects was rejected because a session is memory of one subject.

### Reminder sweeps (t-1476, D-1468-1)

This is how timed reminders are swept with `sweep_minutes = 0`.
With it above 0, The shared sweep (below) replaces the clock, the batches and the rule for what does not fit; the rest holds in both.

Timed reminders that are not `--on-time` share the alert sweep's clock, timing and membership rules, in batches of their own (`reminder_batches`, `reminder_batch_members`), never mixed with alerts.
At each boundary `yardd` queues one `due` activation per role for the reminders that began waiting at or before it.
The batch is frozen: one that falls due later waits for the next sweep.
One that fires again while it waits keeps its first wait, so a later `every:` fire does not move it past a boundary it was due at.
Immediately before launch, members marked done or dropped are left out, and nothing launches when none remain.
Each batch has its own session, never resumed, and no run of a timed reminder is resumed or restarted, an `--on-time` one included.
A batch with any marked reminder runs on the role's `model`, the unmarked ones with it (section 10, "The model of a session").

The run closes each reminder with `done` or `drop`; a repeating one stays open.
What a run leaves returns by these rules, each reminder on its own:

- A run that ends `failed`, `timeout`, `interrupted`, `compacted` or `stopped` returns every reminder it left open to the next sweep.
- A clean run (`settled`, `waiting`, `unsettled`) that leaves an `at:` or `in:` one open returns it once.
  After the second clean run it stays `fired` and starts nothing more; the 24-hour missed rule reports it.
- An `every:` fire a clean run carried is delivered; the next period fires it again.
- An `--on-time` one left open or failed joins the next sweep.

The whole brief, not only its subject, gives no live reminder but the batch's.
Its Commitments part has only the met ones not yet listed, and its headlines leave out the open and fired ones the role added.

A run counts as a delivery only of what it was shown.
Before the brief is built, reminders that do not fit `subject_max_bytes` whole leave the batch and wait for the next sweep.
Each keeps the time it first began waiting, not the batch's boundary, however long the batch was queued.
A sweep lists the longest waiting first, so one passed over goes ahead of every newer one in its next batch, and at least one is always listed.
Batches already queued still run before it.
The alternative, listing past the budget, was rejected because the budget bounds the brief.
After a compaction the list is put back whole (section 10), since no other part has it.

A timed reminder (`at:`, `in:`, `every:`) keeps the ticket it is about, so neither run has to look it up (D-1468-1, D-1477-1).
`add` stores the ticket the adding run was about, open or closed, and `--ticket <id>` names another.
A run of one reminder's own passes its reminder's ticket on; a sweep's run is about no one ticket, so what it adds has none unless named.
`--ticket` takes a closed ticket, refuses an id that does not exist, and on an event trigger refuses the add, storing nothing: accepting and ignoring it would let a role think the ticket is attached.
An event reminder keeps no such ticket either way.

The shared run's brief, and an `--on-time` run's, give under each such reminder the ticket's state (`open`, `parked` or `closed`), its step (for a closed ticket, where it stood when it closed) and its last event.
A reminder with no ticket, as every row from before, is listed without these.
The ticket only supplies facts: its closing neither fires nor closes the reminder, which is why they are stored apart from the trigger's ticket.

Commitments open before this followed the new rules without being added again.

### The shared sweep (t-2202, t-2203 and t-2204; t-2194; P-14338)

One session handles the stopped tickets, role asks, reminders and alerts that wait for a role, so ten small matters do not cost ten starts.
Three keys of `[roles]` set it:

| Key | Default | Meaning |
|---|---|---|
| `sweep_minutes` | `0`; the shipped config sets `15` | Minutes between boundaries, on the clock (:00, :15, :30, :45). `0` turns the shared sweep off: alerts and timed reminders keep their own 10-minute sweeps (above), an event reminder starts when it fires, and a stopped ticket when it stops |
| `sweep_max_members` | `10` | Members of one session at most |
| `sweep_patient_minutes` | `60` | Minutes patient members wait before they start a session by themselves (What waits, below). `0` makes no member patient; a value below `sweep_minutes` acts at the next boundary. No effect with `sweep_minutes = 0` |

The app's ticket page and `yard status` show an eligible stop as waiting for the sweep, when it began waiting, and the boundary due.
A frozen member waiting to launch keeps its boundary, even when overdue.
A lifted or closed stop, a stop whose run started, and one that exhausted its two clean runs show no sweep wait.
With the shared sweep off, no stop shows a sweep wait.

**What waits.**
Timed reminders, event reminders (each match of a repeating one is a member of its own), the alerts that Alert sweeps batches, and stopped tickets (parks) whose taker is the role, from the stop or from the move that gave it to the role.
A ticket waits once: a newer stop takes the older one's place and keeps the time it began waiting.
A role's `post` or `alert` that asks another role for an answer waits too: the existing concern, subscription, `--fyi`, budget and attached-session rules still decide who owes it an answer.
Each recipient has its own membership.
A matching `wake_on` does not bypass the sweep for that recipient's ask; unrelated matches keep their own starts.

Members are prompt or patient (t-3016).
A **prompt** one makes the next boundary start a session.
A **patient** one does not by itself; it is one of:

- a timed reminder (`at:`, `in:`, `every:`) whose ticket, if it has one, is neither parked nor urgent;
- the alert `yardd:cpu` or `yardd:memory`.
  The list is in the code, so an alert with any other key, a new one too, is prompt.

Every other member is prompt, as is one that an earlier session left or handed up.
A repeating reminder delivered by a clean run is not left by its next fire.
A patient member whose ticket becomes parked or urgent is prompt from then on.

**What starts at once.**
The owner's posts, answers and decisions, and a reminder one of them fires; a decision to ratify; a reminder added with `--on-time`; the alert of a red main (`main:`), of a red release run (`release:<repo>`) and of a failed listed workflow (`workflow:`); and an alert for a merge waiting on the role's second review, with its reminder.
Of stops: one of an urgent ticket, one with the reason `denied`, one that an owner's post brings, and one whose `--until` can no longer fire.
A ticket made urgent while its stop waits, for a boundary or in a part not yet started, starts that stop's own run then, and the stop leaves the sweep.
Answers and decisions, including a decision to ratify, stay immediate.
Other `wake_on` matches, status notes and `improve` start as they did.

**A boundary.**
`yardd` freezes what began waiting at or before it, the longest waiting first, in parts of at most `sweep_max_members`, and queues one `due` activation, `due:S-<part id>`, for each.
A role's boundary is swept once: what comes later, or while a part is queued or running, waits for the next.

With a prompt member, the patient members waiting join it under the same order and limits.
With only patient ones, the boundary queues nothing until the oldest has waited `sweep_patient_minutes`; then all of them go.
The wait counts from when the member first began waiting: a restart of `yardd` does not reset it, nor does a repeating reminder firing again.

**Just before a part starts:**

1. Members closed, answered or cleared since leave it: for a stop, one whose ticket was unparked or closed, moved to another taker, or stopped again for another reason.
   With none left, no session starts.
2. Members that do not fit `subject_max_bytes` whole leave for a further part of the same boundary, queued at once.
   At least one member always stays.
3. The model is chosen from the members that stay (section 10, "The model of a session").
   When the part runs on a cheaper one, members marked `--normal-model` leave together for a further part on `model`.
   When all of those are patient reminders that have not waited `sweep_patient_minutes`, they go on waiting instead, as they do when a part holds nothing else: they join only a part that runs on `model` anyway, or share one at their time.

Reminder sweeps leaves what does not fit to the next boundary; here that would be 15 minutes more for each full brief.

**The run** treats each member on its own: a reminder is closed with `done` or `drop`, an alert or role ask is answered in its own thread with `--reply-to`, a stopped ticket is unparked, answered, moved or closed, or left with the reason written on it, and what it decides about a ticket is written on that ticket.
A stopped ticket is handled for this sweep once its current taker writes a `yard note` on it after the current stop began or, if it was moved since, after its latest move.
A note by another role or from before that stop or move does not count; a new stop needs a new note.
The ticket stays parked and visible in status and parked lists, and a note is no wait for the status note's preparation run (The status note, below).
A session is never resumed or restarted.
After a compaction the part is put back whole.

A role may instead handle an open role-post member with `yard topic pass <post> --why <line>` when it has nothing to add.
The pass records the reason for that role and post, not an end declaration; other members and other recipients remain open.
A passed post is not handed up or returned to a later sweep.
The command refuses non-members, alerts, reminders, stopped tickets and owner posts; they retain their own handling.
Reactions and replies to another post do not handle the member.

**What a run leaves.**
A run that ends other than clean returns every open member to the next boundary.
A stopped ticket handled by its taker's note is no longer open for the sweep, so a clean run need not return it or hand it to the normal model.
`--settled` accepts it when nothing else is open; its refusal names a note as a way to handle a stop.
`--waiting-on <ticket>` remains for park activations only.
After a clean run, a member still open returns once; a second clean run that leaves it starts nothing more.
An alert then stays open and follows its own time to the owner; a reminder stays `fired`, for the 24-hour missed rule; a stopped ticket stays parked and follows the stale and 24-hour rules (parks.md section 4).
The two runs are counted for each stop event and role, so a new stop, or a move to another role, waits for a sweep again.
A role ask is no longer open for a recipient after its reply to that post, after the thread is settled, or after its ticket closes; otherwise two clean runs leave it on the board without another start.
A repeating reminder's fire is delivered by the first clean run.

**One member that needs `model`.**
`yard activation hand-up --only <item> --why <line>` (`C-<n>`, `P-<n>` or `t-<n>`, repeatable) moves the named members of a cheaper run to a further part on `model`, at once, with the line; the run keeps the others.
`C-<n>` of a repeating reminder names all its matches in the run; one match is named by the `P-<n>` of its "What matched".
It is refused for an item that is not open in the run.
Naming every open item of the run is a plain hand-up instead, as without `--only`: the run is handed up whole, and the one line says so.

**The record.**
`role_batches` keeps each part's role, boundary, number, whether it is for `model`, its member count at launch and how it ended; `role_batch_members` its members, their pass reasons for role posts, and which of them a run was launched with; `fire_waits` the matches waiting, `post_waits` the asks waiting per recipient, and `stop_waits` the stopped tickets waiting.
The cost of a part is the sum of its runs' `activations.cost_usd`, and `yard activation show` prints it with the member count.
A run's tokens count in equal shares to the budgets of the members it was launched with; one that left before the launch takes none.
The run's `wake_reason` is `reminder`, `alert`, `post` or `park.<reason>` when all its members have that one key and `sweep` when they are mixed; `sweep` has no `wake_cache` key and uses `prompt_cache`.

Turning the sweep off starts each waiting ask, match and stop at once and gives the waiting reminders and alerts to their own sweeps.
Parts already queued still run.

A post from `owner` wakes the role (spec 4.8), and it is how the owner asks for a change to the role's lessons or commitments (section 2, "What the owner sees").

Each kind the owner's app or console writes to a role wakes it or is skipped on purpose (t-1153):

| What the owner does | What is written | Wakes the role |
|---|---|---|
| Writes to the role in a new thread | `post` from `owner`, no thread | Yes: a `post` subject |
| Replies in a thread | `post` from `owner` in the thread | Yes: a `topic` subject for each role the reply is for, while the thread is open: those it tags, else the writer of the post it quotes, else the thread's lead, plus any role waiting on the owner (console-api.md, Who gets a post; a stand-up's topic, open or closed: section 4, The stand-up). A typed yes or no recorded as an answer (identities.md section 4) is still sent to each session running on the thread, but starts nothing itself: the answer does, as the next row says |
| Answers a question, by a card's choice or in words | `answer` from `owner` to the asker, in the question's thread | Yes: a `post` subject. The answer settles the question's thread, so the `topic` trigger would start nothing for it; the asker is started on the answer instead, and the thread starts nothing more for it. An answer to a role's question inside a thread settles that question alone, and starts its asker and no other subscriber (console-api.md, One question's own state) |
| Closes a question with a note (console-api.md, Kinds, `question`) | `yardd`'s card-resolved `event`, then `post` from `owner` to the asker in the question's thread | Yes, the asker alone, once: a `topic` subject, by the rule below that a settled thread still starts a role for a later post. No other subscriber starts. An open `post:post` commitment of the asker that the note matches fires, with its `due` post, but starts no second activation: the one on the thread lists it. For a question `yardd` asked, the role "A reply to `yardd`" names. A question inside a thread is closed alone, and its note starts its asker alone in the same way. The note is no answer and no approval, and the brief says so on the line before it |
| Records a decision for the role | `decision` from `owner` | Yes: a `post` subject |
| Asks the role a question | `question` from `owner`, a thread's root | Yes: a `topic` subject, the role being subscribed |
| Dismisses an alert (console-api.md, Needs you, Dismiss) | `event` from `owner` in the alert's thread | No, on purpose: only an alert to the owner can be dismissed, and an `event` starts nothing |
| Presses a button, or reacts | `yardd`'s record of it, a `post` from `yardd` in no thread | No, on purpose: the record is not the owner's post and opens no thread |

A post from `owner` addressed to `all` follows t-1147.
A settled thread still starts its subscribers for a later post, busy or idle, as an open one does (a busy role's running activation goes again), including when the post arrived after its settled declaration and the run times out, whether or not the post was delivered to it; a settled park starts nothing.
While a live session is attached to the thread, none of this starts anything (section 8).

An `alert` from `yardd` to a role is both a post and a topic root, with `yardd` and the role subscribed, as console-api.md (Alerts a role acts on) sets out.
It waits for the alert sweep, or the shared sweep when it is on (both above), except second-review alerts and their reminders, and the `release:<repo>` and `workflow:` alerts, which start a `post` activation immediately.
The `topic` and `wake_on` triggers do not bypass batching for a root yardd alert addressed to an activating role.

### The brief

`yardd` assembles the brief from the store.
It is the session's first prompt.
Each ordinary role brief and its preview includes a compact preflight after the cached fixed frame: the canonical configured repos for which the role may request a standard authenticated GitHub token, or none; whether its current grants include `workflows`; and `yard query --schema` for current table discovery.
Improve and stand-up briefs and previews instead mark GitHub token access and workflows unavailable for that activation, while keeping the query guidance.
Status briefs and previews omit the preflight because neither command is allowed.
The repo list follows the same mapping as token authorization, including the chief, import triage and second review, and is rebuilt from current config for each brief.
This is guidance only: it grants nothing, gives no secret, and does not appear in restricted job briefs.
Budgets, order within each part and cuts are in section 6.

1. `briefs/activation.md`: how an activation works, which commands it uses, what it posts and does not post, and when to stop.
   Same for every role.
2. The charter, standing rules included.
3. The live `always` lessons (section 2c).
4. The open and fired commitments, and the `met` ones not yet listed (section 2a).
   A fired one, and one on the subject's ticket or topic, is given whole.
   Every other open one is one line: its id, trigger, ticket and the first 80 characters of its text.
   When a line cut a text short, the part ends with `yard commitment list --role <role>` for the full text (t-1472).
   A focused brief (below) gives only the fired ones, those on its ticket or thread and the `met` lines, then "<n> commitments not about this subject left out; `yard commitment list --role <role>`".
5. The live lessons whose scope matches the subject (section 2c), each cut to 300 characters; when one was cut, the part ends "Full text: `yard lesson list --role <role> --subject <kind>:<id>`".
   The same cut applies to a lesson in a resumed prompt's changes, which then name `yard lesson list --role <role> --history`, since a retired lesson is only listed there.
6. The subject: a topic's posts in order, where an owner post sent as its own message has only its id and "Given below, in the owner's own message" (section 10, "The owner's words"); a post; a ticket's title, done-when list, last 40 events and park report; a fired commitment and what matched it.
   For a returning subject, also the block in "A returning subject".
   The full brief of a Direct thread also holds the conversation's recent posts (section 10, "Direct threads with the owner").
7. Decisions (newest first by time; two entries of one time order a `decisions` row ahead of a post, then the later record first): first the 10 newest `ticket` decision posts and `decisions` rows that name the same ticket, a replaced one left out; then the 5 newest on tickets joined to it by a blocker edge in either direction, since a ruling on a shared cause binds the tickets around it; then the live `repo` decisions (section 2b) of the subject's repo, by any role, newest first.
   A `repo` decision appears only in the second group, whatever ticket it names, so one that is `recorded` or `replaced` is in neither.
   The subject's repo is its ticket's repo, or, for a `post` subject with no ticket, the post's `repo`.
   A subject with neither gets no decisions.
8. The factory now, one line each.
   For a subject with no ticket, for a triage note or an alert post whatever its ticket, and for a status note's pack, the whole list: tickets running, with step and host; parked tickets, with reason, taker and age; open wait conditions (parks.md); each repo's main, with any failed check named; each host's caps and what is in use; and the role's last 10 activations, with subject and how each ended.
   A long session carried this in its head, and wrongly at times: it launched a ticket that was already running.
   A fresh activation has none of it unless the brief says it.
   For any other subject with a ticket, only what bears on it (t-1472, D-1472-1):
   - the ticket's own running or parked line, and its open blockers;
   - each open wait condition about the ticket, its repo, or a host it is on or marked for;
   - its repo's main line, only while main is red or merges are held;
   - its host's line, only while the host is disconnected, paused or low on disk; a ticket with no host yet has none.
     A host whose worker has never registered is disconnected; one that runs inside `yardd` has no worker and is connected;
   - of the role's last 10 activations, those on this ticket;
   - one line of counts for the rest (running, parked and waiting tickets, hosts connected of all, open conditions elsewhere), ending "yard status for the rest".
     With nothing else, the part is this line.
9. The ask: what settles this subject.

The skills the subject's thread carries, or for an alert batch each alert's thread, go whole right after the shared fixed part (skills.md, Skills on posts).

**What a brief is focused on** (t-2199).
A `park`, `post` or `topic` subject is focused: it gets the commitments of part 4 and the journal lines (section 10) that touch it, and a count of the rest with the command that lists them.
A journal line touches the subject when it was written on its ticket, thread or session, or names its ticket.
A triage note, and a post or thread that is an `alert`, keeps every commitment, journal line and factory line, within the budgets.
Other subjects are as before.
Help-page use before and after is measured with `eval/help_use.py` (eval/README.md).

**For your information** (t-1464, D-1464-1) comes just before part 7a, when there is something to list.
It holds reaction inbox items (console-api.md, Reactions), as well as the posts in threads that reached the role without starting it, because the post's `--fyi` names it (console-api.md, Informing a role) or another role wrote it and it does not concern this one (the `topic` row above), and the owner's replies that were for other roles (t-3019), shown as the owner's posts; and that no run of the role has been shown; section 10 says when one has been.
The status note's brief and the self-improvement run's have no such list and mark nothing in it shown, so the posts wait for the role's next other run.
In a park's thread, which starts its taker only and nobody once settled, another role's post is listed for every other subscriber too, named or not.
Another role's post that does not concern this one is listed even when the role has no daily budget or a live session is attached to the thread.
A post that does concern it, and that only one of those two kept from starting it, is not listed, nor is any post in a stand-up's topic, `--fyi` or not.

### A returning subject

About half of all subjects come back after other work, hours later (Evidence).
A return resumes the subject's session (section 10) with what is new.
When that session cannot be resumed, the return gets a fresh session with a full brief, which carries what the earlier activations on the subject left:

| Item | Cap |
|---|---|
| Each earlier activation on the same subject or ticket: id, end reason, ended at | 5 newest |
| The newest one's final text | First 1,500 bytes; left out when the session-age rule starts the activation fresh with a handoff that carries that text whole (section 10) |
| Posts on the subject since the newest one ended, marked as new; the owner's own are given as in section 10, "The owner's words" | Within `subject_max_bytes` |
| Open and fired commitments on the same ticket or topic | In part 4, ahead of the others |

A subject is the same when its kind and id match, or, for a `park` or `due` subject, when the ticket matches.
The block is part of the subject, so it does not touch the stable part.

Resuming is the rule since section 10.
What the evidence measured, 116k to 167k tokens re-read per late return, came from sessions that held every subject of days of work.
A session holds one subject, and the harness compacts it at `compact_window_tokens` with its state put back.

### What an activation posts

| Posts | When |
|---|---|
| `decision` | It decides something within its charter. A rule other tickets in the repo must follow has reach `repo` and names its document (section 2b) |
| `alert` | Something needs the owner or another role and no question form fits: a spend limit, a broken host, a guard it cannot pass |
| `question` | It needs an answer it cannot get from the store |
| `answer` | It answers a question addressed to it |
| `post` | Anything else it adds: a report a commitment's text asks for, a self-improvement run's report, a thread it opens to talk |

It does not post status that restates what the console shows: ticket states, parks, merges, CI results, which lanes run.
`yard guide channel` says: "Post only when you add something.
Do not acknowledge, and do not restate agreement or which side you are on: a post that says only that you agree is not posted."
Next to it, it names `yard activation end --settled` (section 3, How an activation ends) as the way to end settled on a post the role has nothing to add to.
Every subscriber but the writer gets each post, and a post that names a role to act starts it (console-api.md, Who gets a post): it asks one question whose answer changes what the writer does next, or makes one request the reader can act on.
"Agreed?", "anything else?", "let me know" and "OK to proceed?"
on something the role may already do are not questions: it acts.
A reply that gives what the other asked for adds something, since the asker waits on it: a ruling, a ratification, a fix someone waits on, or "done" or "blocked" on work it was handed.
A reply to the owner answers its first line and stops once answered: 3 sentences or 400 characters for a question or remark.
It runs longer only when the owner asks for detail, options or discussion, or a decision needs its choices argued.
It leaves out how a thing was found, what was ruled out and other open work; one closing line may name that work, and the owner asks (`briefs/guides.md`, Posting).
Roots stamped with an activation and with no `reply_to` are counted per day (section 9).

When the owner is waiting and an answer needs a job, a build or anything over about two minutes, the role first posts one short reply with what is already known and what is being measured, then does the work.
This reply is an exception to the ban on acknowledgements: it tells the waiting owner what to expect, not merely that the role agrees.

A role that names a role on a plain post says which it means (t-1466): `--ask <role>` when it must act or answer, `--fyi <role>` when it only needs to know, since a status update sent as a request starts a paid run that has nothing to do.
`--to <role>` is refused there, and so is a reply that names nobody and would reach nobody, except in a thread whose root `yardd` wrote, where the reply is the record of what the role did (D-1466-1; console-api.md, Who gets a post).
