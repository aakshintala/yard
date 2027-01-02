### How an activation ends

The session ends when its process exits.
The preamble tells it to stop once the subject is settled, or once it has posted and now waits on someone.
An activation's prompt carries no status instruction, and nothing reads its text for a status, as with a job that ends through `yard job end` (harness.md section 1): its end reason comes only from the store, the exit and the clock, or from what the activation declared with `yard activation end` (t-1156, D-1156-1).
On exit, `yardd` records it:

| End reason | When |
|---|---|
| `settled`, declared | On a clean exit, the activation's last `yard activation end --settled --why <line>`, whatever it wrote after it. Refused, saying what is open, while the store holds the subject open: a park still parked; an alert yardd closes whose recipient has not replied to the alert post, or another alert not ended; a commitment, repeating or not (a fire of one included), not done or dropped; and on a self-improvement run, which ends by its report. For an alert yardd closes, the refusal names `yard post --reply-to <alert>`; after that reply the declaration is accepted while yardd keeps the alert open until its cause ends. Other alert refusals name `yard resolve` when the role may resolve it and `yard alert hand` only when that command accepts it (D-1343-1). On a post or thread subject, which the store cannot judge, the declaration wins. `yard topic pass <post> --why <line>` (below) is the same declaration, with the post it was made on |
| `waiting`, declared | On a clean exit, the activation's last `yard activation end --waiting-on <name> --why <line>`: `<name>` is a configured role (its own too) or the owner, and no post to it is needed. A later post from that name in a thread of the run, or one the run posted in, starts an activation, though it names nobody (the `topic` row). A run on an owner's answer belongs to the question's thread, even when it posted nothing there |
| `settled` | The post answered or ratified, the owner's post answered by a post that replies to it, the alert resolved (a second review's alert is resolved when its head is approved or replaced, t-1158) or answered (below), the ticket unparked or closed, the commitment done or dropped, the self-improvement run's report written; for a fire of a repeating commitment, the session exited without `timeout` or `failed`, since the commitment itself stays open |
| `waiting` | The subject is a thread the role has posted in, nothing after its last post there is addressed to it or tags it, and another name is subscribed to it; or the activation opened a thread to another role about its subject's ticket and the same holds there; or, about its subject (its ticket, or no ticket), the activation posted to another name or added a commitment, and nothing addressed to the role has arrived since its last such write (D-1071-1), or the subject is a park still parked and the activation recorded a wait on another ticket with `yard activation end --waiting-on <ticket>` (below; D-1174-1), or a kept helper of the activation or of its subject still has its commitment open (An activation delegates; D-1446-1). A post to `all` counts as one to another name only when it carries the subject's ticket and a name other than the role is subscribed to its thread, such as a role it tagged (t-1156) |
| `unsettled` | None of these. With no declaration, the undeclared rows decide as before |
| `timeout` | Stopped at `activation_max_minutes` |
| `failed` | The job failed: a non-zero exit, or an error the harness reported. Its final text is never read for a status: one that exits 0 with a last line `STATUS: BLOCKED` ends by the rows above, `settled` when it unparked its ticket, `unsettled` when it wrote nothing (t-1074) |
| `compacted` | The harness compacted the session and `yard activation restore` did not record it (section 10); the session is reset |
| `interrupted` | `yardd` found it still running when it started (the new run never saw it alive), and its job had ended `lost` (its supervisor went with no exit recorded) because `yardd` stopped or restarted. A job that ends `lost` while `yardd` stays up is a real fault and ends `failed` (D-1114-1) |

An alert `yardd` sent a role is delivered only by that role's reply naming the alert post with `--reply-to`; a ticket post or action does not answer it.
A reply marks delivery, not resolution: a condition alert stays open until `yardd` sees its cause end, and a role-resolved alert stays open until the role resolves it explicitly with `yard resolve`.
The owner's time limit runs until resolution.
Alert sweeps above govern batches and unanswered alerts.

A successful pass on a thread that the role did not start and the owner has never addressed to it also prints `yard topic unsubscribe <root>` as a way to leave it when it is not the role's to follow.
It never suggests leaving a thread the owner addressed to the role, including its Direct thread.

For a role-post member of a shared sweep, the same command handles only that member rather than declaring the run settled (The shared sweep, above).

A role woken on a post it has nothing to add to, such as a thread another role owns, ends settled without posting by recording a pass: `yard topic pass <post> --why <one line>`, from its activation's token (D-1142-1).
The post is the activation's `post` subject, or for a `topic` subject a post by another writer since the role last posted in that topic (the posts that woke it); a pass on any other post is refused.
A pass is refused, with that reason, whichever of those posts it names, when one of them is a post the owner addressed to the role by name (`--to <role>`) or wrote in a Direct thread with the role (section 10): those need a reply.
A pass is an alias of `yard activation end --settled --why` that checks those rules: it writes the same declaration (one store path, so `declared`, `declared_why` and `declared_at` hold it, and `pass_post` the post), the last declaration of either command stands, and `yard activation show` and `list` print it as a declared end with the post; it is drawn as no row on the topic, so the owner's threads carry no "nothing to add" lines.
A clean exit with a pass ends `settled` as any declared end does, before the rows above are read; an exit that fails still ends `failed`.

A role that keeps a park parked until another ticket lands, such as a fix ticket that must merge and deploy first, records that wait: `yard activation end --waiting-on <ticket> --why <one line>`, from its park activation's token (D-1174-1).
The park stays parked, and a clean exit ends the activation `waiting`, so it is not resumed and raises no "failed twice" alert.
That ticket's `merge.done`, or its close when it closes unmerged, wakes the role on the same park, as a `ticket:<id>:merged` commitment wakes it; the role's newest recorded wait on the park is the one that fires, so a later activation that recorded no wait (an unrelated post in the thread) leaves it standing and only a newer wait replaces it; a close after a merge wakes nothing more, and a park unparked or closed meanwhile wakes nothing.
Any other post in the park's thread still starts an activation as usual: a role's when it concerns the taker (the `topic` row).
The wait is refused on a ticket already merged or closed, with an error that says so and tells the role to act on the park now; on the parked ticket itself; on a park already unparked or closed; and from an activation whose subject is no park.
Waiting is never inferred from blocker edges.
The wait is stored on the activation (`wait_ticket`, `wait_why`; a second replaces the first), and `yard activation list` prints it with its reason.
It writes no post.
`--waiting-on` takes a ticket (`t-<n>`) for this wait, or a role or the owner for a declared end (above; t-1156); the last of the two commands stands, and a declared end clears the wait.

Runs of alert batches, of timed reminders and of the shared sweep are outside this paragraph: what they leave returns to a later sweep (above).
So is a status note's preparation run: a clean exit ends `settled`, whatever it left; it is never resumed or restarted, and no end of it raises the "second in a row" alert, since its note follows its first end (The status note, The preparation run).
Any other `unsettled` activation is resumed once into the same session, not started fresh, since its session already holds what it read.
The resume prompt is one line naming the subject and what would settle it: "t-1064's park is still open: unpark it, answer it, or post why you can't.", "P-812 is not answered yet: reply to it, or post why you can't.", or for a self-improvement run "Your improve report is not written yet: write it with the command your brief names, or post why you can't."
(D-1074-1).
A resume that fails (the session cannot be resumed, or was reset) starts fresh, with the earlier final text added to the subject, as any failed resume does, and that fresh start's end counts as the second in a row.
A `timeout` or `failed` one's one restart resumes its session under the session-age rule (section 10, Sessions) and the usual rules for a resume, since the session already holds what it read and its helpers' output, with one line: "Your last session stopped (<reason>) before <what settles the subject>; carry on.", where the reason is `timeout after <activation_max_minutes> minutes` or `the job failed`, and what settles it is, for example, `t-1064's park was unparked or answered` or `P-812 was answered` (t-1084, under D-tokens-1).
The line is the whole prompt when nothing came since the session's last prompt: no event on the subject while it ran or waited, no unseen ticket action by another session, no write to the store after its cursor (a decision another session recorded included); else the usual boundary prompt follows the line.
A self-improvement run and a ticketless event commitment or wake firing are each their own session, so their restart is found by the retry link and resumes the earlier job the same way, with the line and no boundary prompt.
Either restart, and that of an `unsettled` run, is the role's next run for section 3's "For your information" posts: when one is unshown, the usual boundary prompt follows the line, read from the earlier run's session, and `shown_seq` moves as at any boundary; a self-improvement run's and a status note's restart carry none (D-1464-1).
The `met` commitments not yet listed follow either kind of line (section 2a).
An owner's message the earlier run did not take follows either kind of line (section 10, "The owner's words").
Only a first `failed` end resumes: the failure of a restart, a resumed one included, restarts fresh, as any failed resume does (Resume, below), and a restart the rules do not let resume starts fresh with the final text.
A `compacted` one lost its state and is started once more, fresh, with the earlier activation's final text added to the subject; an `interrupted` one is queued again when `yardd` starts and resumes its session, as after `waiting` or `settled`, when the usual rules for a resume allow (same model, a job the runner can resume, not past half the window without hooks), else it starts fresh.
A `stopped` one is not started again unless a role restart requested it (Rules for starts and stops), and the next event on its subject starts fresh too, with the earlier final text when there is one.
A second one in a row on the same subject posts an `alert` to the role `[alerts] activation_failed` names and starts nothing more; when that role is the failing role itself, the alert goes to the failing role's ratifier (section 2b) when it has one other than itself, else to the next role of the list that is not it, and the owner gets it only when there is neither or that role cannot be reached either (D-1156-1); console-api.md (Alerts a role acts on) says when the owner gets it.
No alert is posted, and nothing more starts, when the activation's ticket is closed (except for a commitment subject, whose own state decides whether its work is over), its subject is closed or answered (a park unparked or closed, a thread resolved (except that a stand-up's close does not answer a later owner's request to an ordinary run; stand-up turns keep their own rules), a post replied to after the post that started the run, a commitment done or dropped), or its subject is itself an alert: no alert is raised about an alert (D-1075-1).
The alert is keyed by role and subject, or by role and ticket for a subject that is no park, post or thread.
While one about a role is open, the role's further failures are added to it rather than alerted again, and it ends when an activation of the role ends well or it is closed (console-api.md, A role that keeps failing, t-1369); after that, two new failures in a row alert once more.
Every `compacted` stop also posts an alert to the role listing that activation's writes; when it is the second in a row, the one alert carries both the failure and the writes.
An `interrupted` activation is skipped in the "second in a row" count: it never alerts, it is no failure, and it does not reset the count either, so one real failure after the restart still alerts when the activation before the interrupted one ended without settling (D-1114-1, 3).
The unsettled measure (section 9) does not count it.

The exception is a `timeout` on a post or topic: a reply alone does not end its work, so it gets its one restart even after replying.
A `yard activation end --settled` declaration or `yard topic pass` before the stop does end its work; a resolved thread or closed ticket still ends it too.
A later post that wakes the role after that declaration starts a fresh run, whether its send was delivered or still pending; with no such post the declaration still suppresses the timeout restart.
A later declaration replaces the earlier one, but cannot settle a post that was still pending and never reached the session.
A second timeout in a row alerts as above.
Other ends and subjects keep the rules above (t-2677, t-2920).

### Rules for starts and stops

- The daily cap.
  `max_tokens_per_day` counts a calendar day in the zone of `[console] time_zone` (absent: the host's zone), midnight to midnight, so a day the clocks change is 23 or 25 hours; the same day names a cost, a role's usage, a miss and the cap's alert.
  It sums the tokens each ended activation's job reported, the last figure each running one reported, and the tokens of the jobs they delegated (below).
  A job that reports no usage counts 0 in the cap, and the activation's end record, the `activations` row that `yard activation show` prints, carries `usage: "unknown"` with `tokens` null, never 0; the end writes no ticket event, since an activation may have no ticket.
  A job the chief runs with `yard job run` outside any activation counts against the chief's cap too; with no cap set it is uncapped and still counted.
  The owner token's jobs are uncapped and counted under `owner` (harness.md, t-1211).
- A start the cap blocks stays `queued` and starts when the day turns, in the order queued.
  One alert per role per day is posted at the first blocked start, with the tokens used and the cap, to the role `[alerts] token_cap` names; console-api.md (Alerts a role acts on) says when the owner gets it.
  A start from a post the owner wrote is never blocked by the cap.
  This includes a reply in an ordinary thread, a note closing a question, and a hand-over or follow-up caused by an owner post that arrived while the preceding run was active.
  A later post by a role does not inherit the exemption from an earlier owner post.
- `yard activation stop` ends an activation with reason `stopped`, and stops its kept helpers too.
  It starts no restart and posts no alert; the next event on the subject starts an activation as usual.
  `timeout` means only that `activation_max_minutes` passed.
- Restarting a role from the CLI or console requests the same stop for each running activation, then queues its subject once after its job stops.
  A reply to the owner in that subject's thread means the activation is not queued again; a reply on another thread does not settle this subject.
  As for other starts, a live session attached to the subject's thread prevents the restart.
  A repeated restart while a stop is pending does not queue another copy; a queued activation is not stopped.
  The request survives a yardd restart, and an unreachable runner is retried as for an activation stop.
- A park starts one activation, kind `park`, from its notice to the taker, or waits for the taker's shared sweep (above).
  A park opens no thread (console-api.md, A stop's notice).
- A `wake_on` match with no commitment behind it ends `settled` on a clean exit, as a repeating commitment's fire does.

### The status note

A repo's role writes the repo's status note: one post that tells the owner what changed since the last note, what is going right, what is going wrong and why, with what is being changed about it, and what the role is doing next; what needs the owner is named in the opening sentence and under **From you** (t-1181, D-1181-1; t-1771, D-1771-1; t-3309).
The note replaces the 8-hour snapshot a role posted by habit; that was no code, so nothing was removed.
The chief of staff's note is not this: the chief has activations off.

When it starts:

- On schedule: every `[status] every_hours` (contracts.md; default `4`, `0` turns it off), at the activations tick, for each repo in `[repos]` whose role has activations on, when the repo's last note started at least that long ago and the repo has had pipeline activity since.
  A repo with no settled note yet is due once it has any activity at all.
- On demand: `yard status --note <repo>` (contracts.md), from a role, the owner or admin.
  It starts the activation and prints its id (`A-<id>`); when that is the preparation run (below), it says so and that the note follows it.
  It does not wait for the post or print it: the post shows in the channel, or, after a settled end with nothing to say, nothing does.
- Activity counts only the events that change the pack: a ticket of the repo parked, wrote a `*.failed` event (`ci.tests_failed` included) or was stopped on spend; a merge hold set or lifted on one; a milestone gate ticket made; or the merge of a ticket, `visible` or not. A question or alert to the owner is not activity: the owner sees it as a card, and it starts no note.
  A note is not started while the repo's last one, or a preparation run, is queued or running.
  A note, scheduled or on demand, resets the clock: its row in `status_notes` (`id`, `repo`, `role`, `by`, `at`) is written when it is queued, and the next one is due `every_hours` after it.
  What counts as activity is what came after the last note that ended `settled`, told by ids, not times: a note row also holds the newest event, post and ticket id it saw when queued (`through_event`, `through_post`, `through_ticket`; migration `202612210402_status_note_marks`), so activity of the same millisecond is counted once, before the note or after it; a note whose activation failed, was interrupted or is still live consumes nothing, so the next period counts its activity again.
  A repo with no settled note counts all it has, so a repo yardd could not note for longer than a period is noted once it can.
- With no role for the repo, or the role's activations off, the schedule skips the repo silently, and `yard status --note` refuses, naming which.
  It also refuses while the repo's last note, or its preparation run, is queued or running, naming that activation.

The preparation run (t-1772, D-1772-1).
The note's own run may only read and post, so when a note is due or asked for, `yardd` first starts one ordinary activation of the repo's role, subject `status_prep`, if there is something for it to handle; the note then reports what was done.
With nothing to handle the note is queued at once.
Whether a note is due is decided before this and does not change.

- What it is given, one line each, worked out when its brief is built:
  - Each parked ticket of the repo that the role takes, unless it is left alone (below).
  - Each item of "Stopped or failed the same way twice or more" (below) whose newest stop or failure came after the last settled note, told by that note's `through_event`; with no settled note, all of them.
    A repeat that carries a mark of a parked ticket's line is left out.
- A park is left alone, and starts nothing, when:
  - its own `park` activation is queued or running: that one has the ticket, its repeats too;
  - the role made it by its own stop, which starts no run of it (parks.md section 2, A role's own stop);
  - its line in the pack is marked, "stopped by the owner" or with an owner's decision that holds and was recorded after it began;
  - a wait on it is pending: a stop's `--until` trigger, an open question to the owner on the ticket, or an open commitment of the role (`open`, or `fired` and not yet done) about the ticket or triggered by it.
    The park counts again when the wait ends, or when the ticket parks anew: a question or commitment made before the last release does not hold a later park.
    A journal line is no wait, and neither is a run's declared `--waiting-on`.
  - For the last three, a repeated stop is left out with its park; a repeated failure is still listed, since its cause can be found while the park waits.
- Its brief is the role's ordinary one with that list as its subject, and its rights are the role's ordinary ones.
  The ask: act on each park or leave it, find and fix the cause of each repeat, and leave one journal line on each ticket (section 10, the journal's Write rule).
  It posts nothing to the owner except a question only they can answer.
  It counts against `max_tokens_per_day` like any other run.
- When it ends, for any reason, being stopped while queued included, `yardd` queues the note in the same transaction, so a failed run delays a note and never loses it.
  The `status_notes` row, its marks and so the schedule's clock are written then, and the pack is built after that.
  A run that ended with no note queued gets it at the next activations tick; until then it still blocks a second note.
- Table `status_preps` (migration `202612251121_status_prep`): `id`, `repo`, `role`, `by` (who the note is for), `at`, and `note`, the `status_notes` row its end queued, NULL until then.

The facts pack.
`yardd` assembles it from the store when the brief is built, as the starting point for the activation's read-only investigation.
Each section is a `###` heading, then one line per item, or "None.".
A failed round or a repeat has its reasons on lines under its item.
Every item is listed unless the byte limit below leaves it out:

| Section | What it lists |
|---|---|
| Header | The repo, the time, and when the last note started (or that this is the first) |
| Owed to the owner (parks) | Parks the owner takes, with their park line. Questions and alerts to the owner are left out: the owner sees them as cards (console-api.md, Needs you) (The status note) |
| Merge holds | Each held ticket, who held it, since when and why |
| Parked (taken by a role) | Each other parked ticket with its park line: reason, taker, since when, cause; marked "stopped by the owner" when it is a `stopped` park whose stop the owner or admin made, not a role or `yardd`; and, when an owner's decision on its ticket that still holds was recorded after the park began, with that decision's first line, or, for a record for another recorder only, its id and recorder and none of its words (D-1452-1). An answer that is pending, used, expired, ended, replaced or retracted does not mark it (identities.md section 4a) |
| Open milestone gates | Each open gate ticket an import made, with the count of open tickets behind it |
| Stopped or failed the same way twice or more (7 days) | An open ticket that parked with one reason, wrote one `*.failed` or `ci.tests_failed` event, or stopped on spend, two or more times in 7 days, with the count and the reason of each of its newest 3 stops or failures, or "no reason recorded"; a repeated park or spend stop carries the marks of a parked ticket's line, read at its newest park of that reason. A `wip.failed` whose error is GitHub's refusal of a workflow change (`refused_for_workflows`) is left out of the count and the reasons, since the ticket goes on with it (parks.md section 3); any other `wip.failed` gives git's cause, the text after its first ` failed: `, not the push command |
| Cost | "As expected: leave cost out of the note.", with no figures, unless cost is news (below). Then, for the last 24 hours and as a daily average of the 7 days before: spend, tickets merged, spend per merged ticket and fix rounds per merged ticket, then spend by kind of job and by model for both periods, the largest increase first; a period with no merges says nothing merged |
| Merged since the last note | Each ticket of the repo merged since the last settled note (or the last 7 days, for the first), with its summary, or its title when it has none; the `visible` ones are marked and come first. Yard keeps no deploy record, so merged-not-deployed is read as merged since the owner last saw a note |
| Running now | Each running ticket with its title, step derived from its repo's configured pipeline, time in that step and count of failed rounds, and each round's step and reason: the failed tests or checks (for a local check that names no test, the compiler errors, format diffs, lints and scans its log names), or the first line of each of that round's findings, or "no reason recorded" |
| What the role did since the last note | The role's unparks, answers, settled findings, merge holds set and lifted, closes and tickets filed, with their ruling or summary, then its journal lines about the repo's tickets |
| Milestones | One line per milestone with an open ticket, in rank order: open and done; then the open tickets with no milestone |

A failed round is one `check.failed`, `ci.tests_failed`, `wait_ci.failed` or `merge_check.failed` event, or one `review.done` or `verify.done` with outcome `findings`; `wip.failed`, a job yard retried and a stop are not rounds.
The count runs from the ticket's start, or from its own last `merge.done` when it was reopened after one.
Merging main into its branch resets nothing.

The limit is 24,000 bytes.
When the pack would pass it, merged tickets without `visible` are left out first, then, each only as far as needed: the role's journal lines, then its other actions, oldest first; the reasons of failed rounds, oldest first, the ticket's line and count staying; the reasons of repeats, oldest first; `visible` merges, oldest first; then lines of the other sections, longest section first.
Each section says how many it left out.
What the owner is owed is never cut: when that section and the headings alone pass the limit, the pack goes over it.

When cost is news (t-1589, D-1589-1).
`yardd` decides when a rise in aggregate cost is news, and the note reports such a rise only then; the writer may also report spend its investigation finds bought nothing.
For either, it investigates the reason and says what it checked if the cause is not known.
The pack marks a rise as news by these rules:

- Both against the daily average of the 7 days before: the last 24 hours' spend is at least 25% higher, and its spend per merged ticket is at least 25% higher.
  Spend alone would report a busy day; spend per merged ticket alone would report a quiet one.
  Spend counts the repo's jobs, including helpers attributed to it by `slot_repo`; a merge is a ticket's `merge.done` event, each ticket once; a fix round is a `fix.done` event of a ticket merged in the period.
- With no merges in the last 24 hours, spend at least 25% higher is enough.
  With no merges in the 7 days before, or a first job less than 7 days old, there is nothing to compare with and it is not news.
- A note runs every few hours over the same 24, so when the last settled note was started under 24 hours ago and the same rule, worked out as of its start, was already true, it is not news again.
- Every note is judged as of its start, even when its pack is built later.
  A job's cost is recorded when it ends, so a job still running at a note's start counts as $0 for that note, also when a later note works the rule out again.
  A rise that shows only once such a job ends is therefore news to the next note.

The brief is `briefs/status.md` (the rules and the template), the authority file, the charter and the pack, in that order (section 6 budgets do not apply; the pack keeps its own limit, above).
It carries no lessons, commitments, headlines or factory lines, and of the journal only the lines above, to keep a note under $0.50.
Notes averaged $0.04 from 30 December 2026 to 2 January 2027 on Sonnet 5.6 at low effort, before this investigation was added.

The template (t-3309, the chief's update of 2026-12-30, adopted for every status update).
One post, its four headings always present in this order, each saying "None."
when it has nothing; only **From you** is left out when nothing is owed.
Each heading is a bold line, not a `##` title:

1. The opening sentence, bold: when there is an item under From you, state the most urgent one, what it is and the action ("Choose whether 1.0 supports Grok Build in place of Cursor").
   Otherwise state what changed most ("17 tickets merged; long threads now open at once").
   Never open by saying that something, or nothing, needs the owner.
2. **What changed**: the merged tickets grouped in plain words, `visible` ones first, and one line of milestone counts.
3. **What's going right**: what works or got better, with a before and after figure when the pack gives one that shows the change; otherwise say what works without one.
   A lower or higher merge count is not news by itself: mention the pace of merging only when ready work is waiting to start or finished work is waiting to merge, and say what it waits for.
4. **What's going wrong**: at most 3 items, each a problem someone should act on, with its investigated cause, what it cost, who is fixing it and whether that fix is live.
   Before writing an item the writer looks for its cause; when the cause is not known it says what it checked, and ordinary movements in figures are left out.
   The writer names the ticket fixing the problem, says a ticket is needed if nobody is fixing it, or explains why none is needed.
   It also looks once for a problem absent from the pack: work waiting too long, a repeated failure or spend that bought nothing.
5. **What I'm doing next**: the role's actions, each with when its result will show, or "timing not known" when the pack gives no date for it (the pack gives a running ticket's step and elapsed time, not a date, so no date is guessed); running tickets only where they matter.
6. **From you**: the owner's items, at most 3, each saying what, why it matters, what happens if the owner waits, and the one action.
   The status note has it; the stand-up summary does not, since it asks nothing.

The facts pack gives the inputs: the merges and milestones for What changed; the cost figures when cost is news; the failed rounds and repeats for What's going wrong; the running tickets for What I'm doing next; and Owed to the owner for From you.

The stand-up's summary (`briefs/standup.md`, step 4) uses the same shape, minus **From you**, at most 1,500 bytes, with no ids (section 4, "The stand-up").

A park the role holds is not listed as news: the note says what the role did about it.
A park the owner chose is left out: always when the pack marks it "stopped by the owner", and when it carries an owner's decision that says to leave the ticket parked.
Neither rule hides anything under Owed to the owner.

A note is posted when anything merged, needs the owner or is worth knowing.
Otherwise the role posts nothing and exits: a note with only running tickets and counts is never posted.
The post is a topic root in the repo's status channel (work slug `<repo-name>-status`, `yard-status` for this repo; `yardd` opens the channel in the role's name when the note is queued and the channel is missing), addressed to `owner`, kind `post`, with no card and no ticket.
"Needs you" items are text in the post; cards stay for keep-list asks.

For the channel slug, the repo basename is lowercased, runs of non-alphanumeric characters become hyphens, and leading and trailing hyphens are dropped.
A name beginning with a digit gains `repo-`; an empty name becomes `repo-status`.
The channel name and scope are limited to 140 bytes.

How it ends.
A clean exit ends `settled`, posted or not, since a note with nothing to say is a settled end; any other exit ends `failed`, and the usual restart and "second in a row" alert follow.
A status activation's token may read with `yard query`, `yard ticket show`, `yard job log`, `yard read`, `yard stats` and `yard events`, and post that one root (`yard post --to owner --kind post --work <repo-name>-status`); every other write is refused, naming this section.
It may read the repo with its harness's tools; it cannot file a ticket itself, so it names a needed ticket when no one is fixing the problem.

### An activation delegates

An activation starts with no file read, and a ruling can need the PR's diff, two copies of a document and a test run at the base.
It hands that work to jobs of its own: helper jobs, started with `yard job run` and read with `yard job wait` (harness.md (A role's helper jobs)), or subagents of its own harness.

- A job an activation starts does not delegate further.
  Its brief says so, as a sub-orchestrator's lane brief does today.
  How deep delegation may go is the roles' to decide as a team: it is a line of `briefs/guides.md`, changed by a pull request, and `yardd` enforces no depth.
  Whatever the depth, every job in the tree carries the activation's id, counts against the role's day and is stopped when the activation ends, unless it was started with `--keep`.
- It reads and computes, and the activation makes every write to the store itself.
  The job runs with the activation's `YARD_ACTIVATION` and with `YARD_DELEGATED=1`, and without `YARD_TOKEN`, except a helper started with `yard job run --slot`, whose token runs `yard slot run` for its own job and reads, and nothing more (harness.md (A role's helper jobs), With a build slot), and a helper of a role on another machine, whose token has the same rights over its relay (role-machines.md section 2).
  With `YARD_DELEGATED` set, the `yard` CLI refuses every write before it looks for a token, so it does not fall back to the role user's token file (identities.md section 2); reads still work.
- This stops a mistaken write, not a hostile job.
  A delegated job runs as the role's user and could unset the variable; it is trusted as far as the activation that wrote its brief, and a write it made would be recorded under the role's name.
- A delegated job runs plain commands (a build, a test run, `gh`, a read).
  It never runs a command that starts jobs of its own or drives a ticket's fix round: that is the lane's work.
- A delegated job runs on the control host, unless it is started with `yard job run --slot`: then it runs on a host that builds its repo, in a fresh checkout of the base branch, and its builds go through that host's build slots (harness.md (A role's helper jobs), With a build slot; the daily app QA walk is one).
  A ticket's test that needs another host, such as a suite that only builds on a Mac, is not delegated: the activation asks for it in its `unpark` note or `answer`, and the ticket's own job runs it on a host that can.
- When the activation ends, `yardd` stops any of its jobs still running.
  Their time is inside `activation_max_minutes`.
  A kept helper is the one exception.
- A kept helper (`yard job run --keep`; t-1446, D-1446-1) is for a job expected to run longer than about 10 minutes when the activation has nothing else to do: it ends, which frees its `max_parallel` place, and the job's end starts the role again.
  - The call that creates the job records a `job:<id>:ended` commitment holding the activation's subject.
    With only that left, the activation ends `waiting`.
  - When the job ends, for any reason, the commitment starts an activation on that subject, resumed by the usual rules (Resume).
    Its ask names the job and `yard job wait <id>`.
    One activation is started for at most 4 ended jobs, all named in its ask, which has a fixed budget; the commitments of the others stay open and start the next one when it ends.
    It can settle the park, post or thread it was started for.
  - When the subject can take no activation by then (the park is unparked, the ticket or thread closed, or the subject was a sweep that ended with its activation), an ordinary `due` activation starts instead, and its post names the job and the old subject.
  - Nothing starts while the activation that started the job runs, or while another of the role runs on that subject: the end waits for that activation to end.
  - Once an activation of the role has read the ended job with `yard job wait`, or run `yard job kill` on it, the commitment is `done` and starts nothing, also when the job had ended by itself before the kill.
    An activation its end had already queued, on the subject or a `due` one, is withdrawn, unless another event on the subject or another unread helper needs it, or it is a restart.
    A wait is a read only once its answer has been written to its client: when the job's text cannot be read, or the client left first, the commitment stays as it was, so the result is not lost.
    While one waits or kills, it holds the commitment for some seconds at a time (`held_until`), so a tick cannot start a second activation between the job's end and the read.
    A kill by admin is an end like any other.
  - Its limit is `[jobs] job_timeout_secs`, longer by its waits for build slots as any job's is (worker.md section 2), whether or not its activation has ended.
    `yard activation stop` stops it too and drops the commitment; no other end does.
  - A role has at most `max_parallel` kept helpers running.
    One more is refused, naming them.
  - Rejected: a higher `activation_max_minutes` for one role, which loosens the limit on all its activations and still holds the place.
- Their tokens count against the role's `max_tokens_per_day`.
  An activation's `delegated_jobs` (a count) and `delegated_tokens` are sums over its helper rows: jobs of kind `helper` whose `parent` is the activation.
  A helper with no reported usage adds 0 to the day cap and leaves `delegated_tokens` marked unknown: the known rows add up, and the total says how many were not, never a silent 0.
  With no helpers both are 0.
  A harness subagent's tokens are already in the activation's own usage.

A helper is a yard job with the activation as its parent, listed and summed by that parent (harness.md (A role's helper jobs)).
`yard job run` refuses a model whose harness has `carries_env = false`, since `YARD_DELEGATED` would not reach it.

### Resume

Every activation after a session's first resumes it when the session's last activation ended `waiting` or `settled`, however long ago that was; the one retry of an `unsettled` end resumes it too, with the one-line prompt of section 3 (How an activation ends), and so does the one restart of a `timeout` or `failed` end, with its own line; it starts fresh after any other end; a resume that fails starts fresh too, as the one restart a failed end queues, and that fresh start keeps its own restart before the owner is alerted, since the resume was not a try of the work; section 10 gives the sessions, the prompt a resumed session gets and the cases that start fresh.
A new activation row is written each time, with `resumes` set.

A new park on a ticket therefore resumes the session that handled the last one, when that one ended `waiting` or `settled`, whenever it comes.
A ticket that parks three times in a quarter of an hour on three refusals is one session's work, not three cold starts.
While an activation on the ticket is still running, the new park waits its turn (section 5) and is resumed into the session when that one ends.

Passing a question on.
A role that cannot settle a park's question, because it is about cause, scope, design or acceptance, opens a topic to the role that can, with the ticket set and the question quoted, and ends.
The ticket stays parked.
Its activation ends `waiting`; the other role's reply is on the same ticket, so it resumes the same session, which then answers the park with the ruling, naming the decision it relays.
It does not hold its thirty minutes open for the reply.

Reason: the role keeps its train of thought across a wait, whether the reply takes ten minutes or five hours.

An activation whose start failed before it had a job, such as one whose role's runner could not be reached (section 7), says nothing about the session: the next start on the subject looks past it to the run before and resumes that one by the same rules (t-2000).

### Only writes outlive an activation

What an activation learns survives only as: posts, decisions, commitments, lessons, and ticket actions (`unpark`, `answer`, `settle`, `ticket new`, `ticket close`).
It has no file of its own.
It also leaves journal lines, which wake nobody (section 10).
Its final text is kept as the job's `log`.
The self-improvement run reads the first 600 bytes of a retried one, an immediate restart includes it, and a returning subject's brief includes the newest one's first 1,500 bytes.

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
| `log` | Path of the final text, or the startup error when no job launched. Startup errors are kept under `[jobs] state` in `activation-start-errors/A-<id>.log`; a recovered job's result takes precedence |
| `declared`, `declared_on`, `declared_why`, `declared_at`, `pass_post` | The last `yard activation end` or `yard topic pass`: `settled` or `waiting`, the name it waits on, its `--why` line (one line, 300 bytes at most), ms, and for a pass the post it named; NULL when it declared nothing (migrations `202612201001_activation_declared`, and `202612201002_pass_is_a_declaration`, which folded t-1142's `pass_why` into `declared_why`) |
| `wait_ticket`, `wait_why` | The ticket `yard activation end --waiting-on` named and its `--why`, or NULL (section 3, How an activation ends; D-1174-1) |

Activations are not rows in `jobs`: `jobs.run_id` needs a run, and a run needs a ticket.

Commands:

| Command | Effect |
|---|---|
| `yard activation list [--role <r>] [--days <n>]` | Rows, newest first |
| `yard activation show <id>` | One row, its declared end and `--why` line when it has one, and its log path |
| `yard activation end --settled --why <line>`, `--waiting-on <name> --why <line>` | From an activation's token: declares how it ends (section 3). The last declaration stands; refused as section 3's table says |
| `yard activation brief --role <r> --subject <kind>:<id>` | Prints the brief it would send, starting nothing and recording nothing |
| `yard activation start --role <r> --subject <kind>:<id>` | Starts one by hand (the owner, admin or any role) |
| `yard activation stop <id>` | Cancels its job and its helpers, kept ones too; end reason `stopped`, which starts no restart and no alert (section 3) |
| `yard activation resume [--host <host>]` | Clears the startup-failure hold of every machine, or of one (section 7; the owner or admin) |
| `yard role host <role> <host> [--subject <kind>:<id>]`, `yard role move <role> --subject <kind>:<id> --host <host>` | Choose or change where a role runs (the owner or admin; [role machines](../role-machines.md)) |
| `yard activation end --waiting-on <ticket> --why <line>` | From a park activation: the park stays parked until that ticket merges or closes; a clean exit ends `waiting`, and the merge or close wakes the role on the park (section 3) |
| `yard activation cost [--role <r>] [--days <n>]` | The per-day table of section 6 |
| `yard activation cost --role <r> --threads [--days <n>] [--day <d>]` | Section 6's view by owner thread |
| `yard read --decisions --ticket <id>` | Every live decision on the ticket, with every owner answer on it (a console answer, or one recorded in session, shown as "owner, in session, recorded by <role>" at the time the owner said it) marked `holds` or `replaced`, newest first, then every live decision on the tickets joined to it by a blocker edge, newest first, one line each: the list a brief's "decisions left out" line names, so the count that line gives can be read back whole |
| `yard read --decisions --repo <owner/name>` | Every live `repo` decision of the repo, newest first, one line each: the list a brief's "repo decisions left out" line names |
| `yard read --decisions --owner [--all]` | The owner's rulings as one list (t-1205): every owner answer recorded in session (`owner_session`) and every console answer that holds, newest said first, one line each: its id (`D-...` or `P-<post>`), when the owner said it, its subject (`ticket <id>`, `topic <post>` or `-`), where it came from (on the console, or in session and the role that recorded it) and the owner's words whole, never cut. Pending, used, expired, ended, replaced and retracted ones drop out; `--all` adds them, each marked with its state, a replaced one with the later answer that holds over it and an ended one with the role that ended it and why. `--json` gives the same as records. To any role but its recorder, a record for its recorder only is one line without its words, in this and every form of the read (identities.md section 4a, "For the recorder only"). Takes no `--for`, `--ticket`, `--repo`, `--topic` or `--by` |
