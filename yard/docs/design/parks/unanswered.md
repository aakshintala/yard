## 4. A park nobody acts on

| Rule | Detail |
|---|---|
| Two-hour reminder | Two hours after the stop, if it still stands, `yardd` sends one notice to the taker, or to the role its latest park activation declared it waits on. The notice starts that role as a post does; it does not alert the owner. A hold, a pending `--until`, an owner taker, a declared wait on the owner, or an open question or post to the owner suppresses it. A move or a change in the waiting role starts a fresh two hours and permits one new reminder; another declaration of the same role does not. The delivery is kept across restarts. A declared wait on a ticket rather than a role leaves the taker as the recipient. This reminder changes neither stale nor 24-hour alerts (t-3203) |
| Stale | A park whose taker has not acted on it for `[parks] stale_hours` (default 4, at least 1). A held ticket raises no stale alert, and any open stale alert is resolved while the hold stands, including for a park that coexists with an older hold. An action is a record on the ticket the taker wrote (an unpark, answer, move or ruling) since the notice was written, or a post in a park thread of old; the clock starts with the notice. While a stop's `--until` is pending (section 2) the park is not stale; when the trigger ends without unparking because it can no longer fire, the clock starts then. Measured by action, not by posts alone, since a park has no thread. A stale park's alert goes to the taker's backup first (Who is alerted, below), and a park that stands 24 hours reaches the owner whatever a role says (A day parked) |
| The owner's park | A park whose taker is `owner` is skipped: it is already in the owner's Needs you, and the absent test means nothing for the owner (D-149-1) |
| The owner holds the move | While a question or post a role sent the owner on the park's ticket, or in the topic the ticket was filed from, is open, the park is not stale and gets no alert: the owner already sees the question in Needs you, and the taker waits on the answer. A question is open until it is answered, a post until the owner writes after it in its topic, and either until its topic is settled (answered, or withdrawn by `yardd`'s resolution). When it ends, the clock restarts from that moment and runs its full limit, so the taker gets the 4 hours or 30 minutes to act on the answer, and one alert is allowed for the restarted clock though the park was alerted before (t-1229, D-1229-1) |
| A taker that keeps failing | While a failed-twice alert about the taker's role is open, its parks raise no stale alert: a park that would have gone stale is counted on that alert instead (console-api.md, A role that keeps failing). When the alert ends, the clock of each of the role's parks restarts from that moment and runs its full limit, and one alert is allowed for the restarted clock though the park was alerted before (t-1369) |
| A moved park | A `park.moved` writes a new notice to the new taker, which starts a fresh clock and allows a fresh alert: the new taker can sit on it too. So the alert is once per taker, bounded by the number of moves (D-149-1) |
| A taker that is not there | The limit is `[parks] absent_minutes` (default 30) while the taker has no running activation and no connected `yard wait`. A taker is connected while a `yard wait --for <taker>` call is open, and for 60 seconds after one returns. A `yard wait` that is retrying after `yardd` restarted is not connected. A taker that is working gets the 4 hours; one that is gone is reported at once. A park the taker made by its own stop (section 2, A role's own stop) started no run, so the taker is not treated as absent: the limit is `stale_hours` from the park, until the park is moved |
| What happens | One `alert` to the taker's backup, naming the ticket, the reason, the taker (who was due to act), the age and what the taker last declared on the park. Not repeated for that park while its taker stays the same (t-1370) |
| Who is alerted | The backup is the role that gets the taker's own failed-twice alert (console-api.md, Alerts a role acts on; D-1156-1): the taker's ratifier when it has one other than itself, else the first role of `[alerts] activation_failed` that is not the taker. The owner gets the alert at once when there is no backup or the backup is not there, and later when the backup has neither acted on the ticket nor closed the alert with a reason 60 minutes after it was sent. A reply does not restart the 60 minutes. A park whose taker is `owner` is unchanged |
| Acting on a backup alert | An unpark, answer, move or ruling on the ticket, by the backup or the taker. Nothing else counts: not a note, a post (in a park thread of old either), a declared wait, or another record on the ticket such as a lane change. It closes the backup's alert at once, so the owner does not get the 60-minute card (D-1370-1) |
| Closing it by hand | `yard resolve` of the backup's alert without `--text` is refused, saying a reason is needed. With one it closes and the 60-minute card is not sent; the 24-hour alert still applies (D-1370-1) |
| Handing it on | `yard alert hand`, as for the other alerts a role acts on. The handed card is the owner card of A day parked (D-1370-1) |
| A day parked | A park that has stood 24 hours alerts the owner once, with the taker, the reason and the last declared wait, whatever was declared. The clock starts when the ticket parks, a pending `--until` or not, and runs on across moves between takers, so a move does not restart it; the alert is sent once a park. A ticket on hold, one with an open question to the owner (The owner holds the move), and a park the owner takes get none (D-1370-1) |
| One owner card | The aim is at most one open owner card for one stopped ticket. When an owner card is already open at 24 hours, nothing more is sent: that card counts as the 24-hour alert, and a line on it says so. From then on it closes only as Closing the 24-hour alert says, not as When it is resolved does; a card for several alerts stays open while it counts for one of them. When an earlier card was closed and the park still stands at 24 hours, the 24-hour alert goes out. While the 24-hour card is open, no stale card of the ticket goes to the owner (D-1370-1) |
| Closing the 24-hour alert | It closes when the park moves or ends, the ticket is held, or a question to the owner is open on it. A taker's ruling or note that leaves the ticket parked does not close it. A move that closes it raises no second one (D-1370-1) |
| A day parked and a failing taker | While a failed-twice alert about the taker is open, the 24-hour alert is held back and the park is counted on that alert. When that alert ends and the park still stands past 24 hours, it goes out then (D-1370-1) |
| The clocks | Every clock of these rules is read from the store, so a restart of `yardd` changes none of them |
| A taker waiting on another role | When the taker's latest activation on this park ended with a declared `waiting`, the taker is not absent: the park gets `stale_hours`, counted from that activation's end. At that limit the alert names the role it declared it is waiting on and does not say it is not running. A taker that never started, or whose activation failed or ended unsettled, still gets `absent_minutes` (t-1368) |
| When it is resolved | `yardd` resolves the alert once its cause ends, with the clearing line on the alert's thread (console-api.md, "When it ends"). The line is an `event` from `yardd`: it takes the alert out of Needs you, `nav.needs_you` and the badge, and closes nothing, so a reply in the thread still reaches the taker. The cause ends when the park is unparked, moved or settled, its ticket closes, its taker acts on it after the alert (an action as in Stale), a question or post to the owner on the ticket is open (The owner holds the move), or a failed-twice alert about its taker ends after the alert (A taker that keeps failing). For an alert that went to the backup first, acting is only what Acting on a backup alert lists, by either role; an owner card that counts as the 24-hour alert ends as Closing the 24-hour alert says (D-1370-1). Each pass checks every open stale alert, not the transitions, so alerts left open from before this rule are resolved on the first pass (t-758) |
| With activations (roles.md section 3) | An activation on a park that ends unsettled twice already posts its alert (roles.md section 3; console-api.md (Alerts a role acts on) says who gets it); the stale rule covers a taker that never started. A run of the shared sweep that leaves the park returns it to the next sweep, once after a clean run, and posts no such alert; the park then follows the stale rules (t-2203) |
| A parked ticket and its lane | A parked ticket does not take a lane (#131), so a stale park costs a ticket's time and no capacity |

## 5. What to measure

`GET /api/rounds` (review-rounds.md) gains, over its window:

| Field | Meaning |
|---|---|
| `parks[]` | Per reason, most first: `{reason, count, median_secs, p90_secs, repeat_share, total_secs}`. Every park that began in the window, on a merged ticket or not (by park time, as `description_notes`). A park runs from the `parked` record that stops the ticket to its `unparked`, `close.requested` or the `after_merge.done` that closes it (a ticket may close while parked); a repeated `parked` record while it is already parked is the same park. A `spend.stopped` begins no park here: it is a brake, and `unassisted` counts it. An open park is counted and runs to now. A repeat is a park whose ticket has an earlier, ended park with the same reason, at any time; `repeat_share` is repeats over count, in whole percent as `by_cause`. Durations are whole seconds, nearest rank; `total_secs` is their sum |
| `park_moves[]` | Per reason and pair of roles: how often `yard park move` sent it from the first to the second. A reason that mostly moves gets a new default taker |
| `waits[]` | Per condition, longest open first: `{condition, opened, open_secs, peak_tickets}`: times opened, total time open in whole seconds, most tickets held at once. A span counts in the window it opened in, whole: its full time open and its own peak, even past the window's end. A span that opened before the window does not count, and nothing is clipped, so a peak is never one from before the window |
| `waits_from` | Where the wait record starts for this window: the latest of the window's start, the time `condition_spans` was added and the time the daily delete last cut at. Time before it is not counted |
| `unassisted` | `{count, total}`: tickets merged with no park and no hand between claim and merge, of all merged in the window. The System tab prints "1 of 3" |

`unassisted` is the number the project exists to raise.
It is reported on the System tab beside the rounds table, with `parks[]` and `waits[]` under it.

Waits are recorded in a table `condition_spans`: `condition`, `opened_at`, `closed_at`, `peak_tickets`.
A row is written when a condition opens, in the transaction that opens it; its peak is raised whenever its holders are written while it is open; `closed_at` is set when it closes.
A condition open when the table was added gets a row with the time it opened, and the report cuts it at `waits_from`.
Counting from the open `conditions` rows was rejected: it drops every closed condition.
Closed rows are deleted once a day when they closed more than `[store] wait_days` ago, and the delete's cut is kept in `condition_spans_cut` (one row, only moving forward, as `held_from` does in worker.md section 6b); `waits_from` is the latest of the window's start, the time the table was added and that cut.
The delete reads `[store] wait_days` (default 90) and runs with `ticket_waits`'s.

Assisted.
A merged ticket is assisted when, between its first `claim.done` and its `merge.done`, it has a stop, or a record a person or role wrote that changes what the pipeline does with it.
A record that only orders or labels it does not count.

| Counts as a hand | Does not count |
|---|---|
| `parked`, `spend.stopped` (a stop) | `rounds.acknowledged` |
| A decision post on the ticket by a role (`yard note`), or a decision recorded on it (`yard decide`), which the next brief carries: a post or a row, with no event | A decision post by `yardd`, or one whose reach is `repo` |
| `unparked` (`yard unpark`, with or without a note or ruling) | `ticket.marked`, `ticket.not_harness`, `placement.moved` (a mark, or `yardd`'s move after a lane wait) |
| `questions.answered` (`yard answer`) | `ticket.fixes_main`, `role.mark_changed` (labels) |
| `findings.settled` (`yard settle`) | A priority, a block or unblock: these write no event on the ticket |
| `park.moved` | An Activity entry and a notice that no job reads |
| `ticket.edited`, `ticket.body_changed` (a body edit) | Every record the conductor writes for itself: a step's `.done`, `wait_ci.rerun`, `job.retried`, `tier.raised` |
| `tier.set` (a tier change) | |
| `job.stopped` (a stop of its job) | |
| `diagnose.again` (a rerun) | |
| `head.adopted` (`yard adopt`), `override.ran` | |
| `decision.retracted` | |

A `plan_review` park is a planned stop, not a failure (D-1260-1): the park never makes a ticket assisted, and neither does a plain `unparked` that releases it (the role accepting the plan).
A ruling at it (`unparked` with a ruling), a split (`yard ticket close --split`) or a replan (`yard ticket place` under a decision, whose decision counts as a hand) still counts.
It stays in `parks[]` with its wait time, so the time spent in review shows.

A hold or release writes no event and is refused on a claimed ticket, and a steer of a running job has no record yet: each joins the left column when it gains one.

### 5a. Blocked time, by the ticket that blocks

Waiting for another ticket to merge is not a park and is not a limit, so neither section 5 nor worker.md section 6b counts it.
That time is a decision: someone cut the work as a chain.
The report gives it per blocking ticket, so the chain that cost most can be cut again as parallel tickets.

The store keeps a blocker edge with no time, and removes it on `yard ticket unblock`, so the time cannot be read back today.

| Rule | Detail |
|---|---|
| What is recorded | A table `ticket_blocks`: `ticket`, `blocked_by`, `started_at`, `ended_at`. One open row for each edge whose two tickets are both open |
| When a row opens and ends | In the transaction that makes the change, not at a tick, so no time is unrecorded while `yardd` is stopped. It opens when the edge is added, at `yard ticket new` or `yard ticket block`, and only when both tickets are open: an edge to or from a closed ticket opens none. It ends when the blocking ticket closes, when the edge is removed, or when the blocked ticket closes. Adding an edge that exists opens no second row |
| Edges that exist when this is built | Each edge with both tickets open gets a row that starts at the migration. Time before it is not known and not guessed; `blocked_from` says where the record starts |
| How long rows are kept | As `ticket_waits`: `[store] wait_days` after the row ends (settings.md), deleted by the same daily delete |
| `blocked[]` on `GET /api/rounds` | Per blocking ticket, over the window: `ticket`, its title and state, `tickets` (how many it blocked), `total_secs` (the sum of its rows, cut to the window and to `blocked_from`) and `sole_secs`, cut the same way, so neither counts time whose rows may have been deleted. Ordered by `sole_secs`, longest first |
| `sole_secs` | The part of `total_secs` in which this was the blocked ticket's only open blocker, read from the rows of this table alone. It is an upper bound on what a new cut would win back, not a measure of cause: it counts an edge added to a ticket already at work, which continues its passes but waits at merge (DECISION-t-1318-1), and it counts time the blocked ticket was also parked, stopped for spend or held. The store keeps no history of holds, and a ticket that has not started is seldom any of the three. Rejected: recording parks and holds here too, which copies two records to refine a number read once a week |
| `blocked_from` | Where the record starts for this window: the latest of the window's start, the time the migration ran and the time the daily delete last cut at. The store keeps the last two as one mark that only moves forward, as worker.md section 6b keeps `held_from`, so an old open row or an empty table does not move it back |
| Where it is read | `GET /api/rounds`; the System tab, as a table "Blocked on a ticket" under "Where waiting went", ten rows, then a "Show all <n>" button under it when `blocked[]` has more, which opens the rest in place from the rows already read, and "Show fewer", which puts it back; no new route or view, and the open state is the page's alone, not kept; and `yard waits`, as a second table (worker.md (Why a ticket waited)). Both print "since <date>" when `blocked_from` is later than the window's start, and both head the `sole_secs` column "Only blocker (upper bound)", so it is not read as exact |

Rejected: counting blocked time as a reason in `ticket_waits`.
Its rows describe waits on limits or pipeline steps; blocker-edge time is kept separately.
A ticket already at work can still have a `ticket_waits` row while its blocker is open (DECISION-t-1318-1).

## Contract changes

| Where | Change |
|---|---|
| spec.md glossary | Remove "lane agent" |
| spec.md 4.4, "Leaving the common path" | Replace "Any other park gets a lane agent ..." with: every park has one taker, a role (this document); a condition that clears by itself is a wait |
| `src/conductor/event.rs`, `parked` | Adds `for` |
| `src/conductor/event.rs` | New `park.moved` (`from`, `to`, `by`) |
| contracts.md Board | New post kind `park`, written only by `yardd`, from `yardd` to the taker, in no thread (console-api.md, A stop's notice). A park thread written before that is resolved by `yardd` on `unparked`, `close.requested` or `park.moved` |
| contracts.md Service | Wait conditions, their alert and clearing note, `[waits] alert_after_minutes` and `ci_minutes`; `[parks] stale_hours` and `absent_minutes` |
| contracts.md, the `reason` values | Adds `environment`, `denied` |
| contracts.md Jobs | A job's result may carry `blocked` (`kind`, `text`, `command`) |
| contracts.md Conductor | After every job the work is saved to `refs/yard/wip/<branch>`, and the branch is pushed at the push step only; `ci_missing` records its cause; a conflicting PR with no checks parks `merge_conflict` |
| contracts.md CLI | `yard note`; `yard ticket mark` and `yard ticket block` exist |
| `src/conductor/event.rs` | New `placement.moved` (`from`, `to`, `by`), `wip.saved` (`commit`), `wip.failed` (`error`) |
| worker.md section 5 | A ticket runs on the host its newest `placed` or `placement.moved` names |
| briefs | `build.md`, `fix.md`, `merge.md`, `check-repair.md`, `diagnose.md` gain the `STATUS: BLOCKED` forms of section 2 |
| console-api.md | `POST /api/tickets/{id}/unpark`, `POST /api/tickets/{id}/park-move` |
| `src/conductor/event.rs`, `push.held` | Adds `remote` |
| `src/conductor/event.rs`, `worktree.rerooted`, `after_merge.save_unused`, `after_merge.branch_deleted` | A reroot from a save leaves the worktree clean and the next author job lays the save over; an unused save is noted with the branch's delete (D-747-1) |
| contracts.md CLI | `yard park bundle <ticket> --out <file>` |
| contracts.md Conductor | `yard unpark --ruling` on a `workflow_edit` park with nothing pushed starts a fix job; a close whose saved commit changes a workflow parks `workflow_edit` |
| identities.md section 5, the `workflows` permission | Points here for the two cases |
| identities.md section 5, the `workflows` permission (t-1170) | A first push of a branch behind main on a workflow merges main first, and a conflict in that merge takes the merge repair (t-1456); GitHub refusing it once main is in the branch parks with the behind wording |
| `src/ports/git/mod.rs`, `WorkflowFiles` (t-1170) | Adds `behind`: each workflow path whose blob at the head is the merge-base's and not main's tip's |
| contracts.md Events, reasons (t-955) | Adds `too_big`; `ticket.whole` on its ruling |
| contracts.md Events, reasons (t-1151) | `too_big`'s `seen` says how many moved lines it counted once |
| contracts.md Events, reasons (t-1260) | Adds `plan_review` |
| roles.md section 1, `parks` | A reason on no role's list takes the default of section 2; two roles listing one reason fail config load |
| contracts.md Config, repos.md section 2 (D-1064-1) | `[repos.<name>] role` is required and names a configured role; a reason on no `parks` list goes to the repo's role; the triage role decides no park |

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment of 2026-12-07: blocked time, by the ticket that blocks | Section 5a |
