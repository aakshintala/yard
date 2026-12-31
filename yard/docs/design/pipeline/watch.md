## 6. Measures

The trial of this design needs these numbers, each from the store:

- Fix rounds per merged ticket, split by whether its fix jobs resumed the builder's session or started new, and beside both the same repo's tickets of the four weeks before the trial.
  The split alone misleads: a lane starts a new session when its model or host changed, which is when a ticket is already going badly.
- Tokens per merged ticket, by the same split and baseline.
  Every sum is of token usage, never of a reported cost (roles.md section 10).
- Repeated findings: findings an author claimed `fixed` that the next verify left open, per ticket, and the uses of `yard session reset`.
  This is the failure a resumed session adds, one that keeps a wrong idea.
- How jobs end: turns that needed the "End with `yard job end`" line, `no result recorded` parks, and form refusals per job.
- `question` outcomes per ticket, and the time each stayed parked.
- Time from claim to merge.
- CI failures on a head whose local check passed, per repo and week: the price of a narrow check.
- Checks answered by a receipt, and the run time they saved.

`yard stats pipeline [--repo] [--since]` prints them.
The design is kept if resumed tickets take no more rounds than the baseline, with no rise in repeated findings, at a token cost within one and a half times the baseline's; the figures are revisited with four weeks of tickets.

Weeks and days here are in the owner's time zone (`[console] time_zone`): a week begins on Monday at 00:00 there, a bare `--since YYYY-MM-DD` is that day's midnight there, and the dates printed are days there.
`--since` with a time and `Z` is UTC.
From a midnight, the baseline starts at the midnight 28 calendar days before.

## 7. Tick cadence

### Live-size query time

`dispatcher::tests::live_size::live_size_tick_does_not_stall_dispatch` runs in ordinary CI tests, not as an ignored benchmark (t-3028).
It prevents a query plan that blocks all dispatch from merging.
It builds a temporary store from 3,020 generated closed tickets and 228,090 generated events, then runs `ANALYZE` before opening the measured dispatcher's connection.
Histories are spread across tickets; almost all events are edits, a small minority are flake/host filings, and two recent sightings of one test on different tickets force the failure-group lookup.
No live store or statistics are copied.

The **whole synchronous tick must finish in less than 5 seconds**, measured with a real monotonic clock, excluding store creation, seeding, `ANALYZE` and dispatcher construction.
This generous regression budget is not the desired tick latency.
The test asserts that the failure group was actually recorded: a swallowed query error cannot pass as a fast lookup.
In particular it covers the pre-#4834 `flake_tickets_in` join-plan regression.

Covered queries are the tick's unconditional chores and empty-work reads (timed commitments, stop/merge-hold settlement, cleanup, host marks, waits, triage, watch and candidate selection), plus failure grouping's `failed_tests`, `grouped_tests` and `closed_flake_fix`/`flake_tickets_in` reads.
It runs the real tick rather than a copy of its SQL, so changed and new unconditional reads are measured automatically.
Network work and conductor passes run off the main loop and are not timed; populated jobs, waits, activations, open-ticket histories and merged-flake-fix branches are not exercised by this fixture.
When adding or changing a main-loop query, extend this fixture to reach its branch and assert its visible result; do not claim an empty-work read covers a populated branch.
The existing whole-operation read-work bounds below remain in force independently.
Backup compression is replaced with a no-op because it runs asynchronously and has separate lifecycle tests.

The test prints tick time and total fixture/check time under `--nocapture`; report the measured added CI execution time in the PR, apart from compilation.
The initial local measurement added 2.24 seconds of test execution (2.23 seconds fixture/check, including a 0.18-second tick).
Temporarily reverting only the `flake_tickets_in` CROSS JOIN to the pre-#4834 JOIN made the same test fail at 63.41 seconds for the tick against the 5-second bound.
These are local measurements, not a claim about a particular GitHub runner.

### Whole-operation read work

The cost contract is owned by console-api.md, "A read costs what it returns, not what the store holds" (t-2087, D-2100-1), and applies to a whole dispatcher tick as well as a console request.
Hold open/running work and the returned page fixed; grow each history axis alone to 10x: closed tickets, one open ticket's events, one session run's events, ended jobs.
The operation adds no prepared SELECTs and at most 20% SQL VM steps.
A history-returning route keeps its page size or `after`.
Count loaded event content rows too, so Rust filtering cannot conceal a full-history load.
A dispatcher pass or console request reads one ticket's history at most once; `from`, `after`, filters and limits apply in SQL or by file position, never after loading (P-13832, ratified in post 13844).
Console GETs make no writes except a named lookup record kept on purpose, with its reason.
Search keeps D-1324-1 from console-api.md.

`store::testing::count_operation` is test-only: its scope covers every Store connection to that test's database file, on any thread, including a connection opened before measurement.
Different files isolate simultaneous operations; read the counter after participating threads end.
Statements are each prepared SELECT, subqueries included, as with legacy `count_work`.
SQL VM steps are summed across connections exactly, including many statements each below 1,000 steps.
Writes are a signal, not an exact statement count (D-2100-3): each authorizer Insert, Update or Delete against the store's own tables adds one, including trigger writes and writes affecting no rows.
Each such prepared statement adds at least one; a multi-column UPDATE or an upsert may add more.
Zero means no write was prepared.
Temporary tables and SQLite's own schema tables (`sqlite_master`, `sqlite_schema` and their temp forms) do not count.
Event rows count each result row exposing content (`payload`, or `text` or `meta`) from `events` or `session_events` to Rust through a plain SELECT, before filtering there.
A result row counts once for each of those two tables it carries content from; a self-join's row counts once.
Read event content with a plain SELECT, never through a UNION: SQLite reports only the first arm's column origins, so UNION content is not counted correctly.
Count, EXISTS and a single `json_extract` value are SQL work, not event rows.
`yard query` (`store/search.rs::run_query`) keeps its own limiting hooks on a separate connection and is outside the count.
Do not combine scoped and legacy counter hooks on one connection during measurement; existing `count_work` units and limits stay unchanged.

Console-api.md names the retained individual-read cost tests, and `store/work/tests.rs` holds the shared instrumentation contract, including other connections and threads and write-table diagnostics.
`yard/src/dispatcher/tests/history_cost.rs` holds a whole dispatcher tick to the bound, one history axis at a time.
`yard/src/service/console/tests/cost.rs` runs every GET through the real router and owner reader gate on those same four axes, with fixed pages and a fixed session cursor, and additional list/filter/search cases.
Its exhaustive match over the GET dispatch enum in `yard/src/service/console/get.rs` prevents a new route from compiling without a measured case.
The bound and the one exception list are in `yard/src/testing/history_cost.rs`: each entry names the failing operation, axis, measure and open fix ticket.
GET writes are checked even when they do not grow with history; an unintended write is a defect, not a lookup allowance.
No exception entry is listed now: one ticket's events have none since its state is kept (t-2973, contracts.md, Migrations).
An entry for a write names its table, and a write to any other table still fails.
Every entry must still fail and leaves the list when fixed; a newly found failure needs its own ticket.
The console matrix measures and reports all routes and axes before failing.
Search retains its separate matching-history rule and loaded-page coverage in `console/topics/history_cost_tests.rs`.

### Cadence

The dispatcher ticks, then pauses.
A tick runs every chore and starts each pass that is due; the pause sleeps out `[service] tick_secs` (default 30), which stays as the backstop for what nothing signals: CI state, PR changes and anything that fires by time.

A wake signal ends the pause early (t-1101).
It is raised by:

- a job ending: a worker's `finished` message (worker.md section 2), the end of a wait on a job inside a pass (in process or on a worker), and a pass releasing its lane;
- a socket command, once it succeeds, that changes what a tick acts on: `claim`, `unpark`, `answer`, `settle`, `approve`, `ticket new`, `ticket close`, `ticket reopen`, `ticket block`, `ticket unblock`, `park move`, `pause` and `resume`;
- `yard config reload`, once the new config is in force.

A woken pause returns once 2 seconds (never above `tick_secs`) has passed since the last tick ended, so a burst of commands cannot spin the dispatcher.
The signal is one flag, not a count: any number of wakes during a tick or its pause make one following tick, and the flag is cleared as that tick starts, so a wake raised while it runs makes one more.
With no wake, ticks stay `tick_secs` apart.

A tick that has run for 5 minutes, ten times the default `tick_secs`, shows in `yard status` with how long it has run and the step it is in, until it ends (D-1694-1).
The figure is a constant, not a key: a wrong one costs one line of output.
Nothing alerts.
The line and its JSON field: `yard/docs/contracts.md`.

With no tick running, once none has finished for 5 minutes, or twice `tick_secs` when that is longer, `yard status` says the dispatcher has stopped and since when, counting from `yardd`'s start before the first tick (D-2603-2).
The console read and the app say the same, and also say a tick past 5 minutes is running and at which step, since Yard cannot tell a slow tick from a hung one.
Paused shows as paused instead.

A tick that runs for more than 1 s writes one log line when it ends, also when it ends in an error or a panic.
The line gives the tick's wall time and the CPU time of its thread, so a wait on GitHub is not read as work.
Then it gives the wall and CPU time of each step that took 50 ms or more, longest first.
A step that runs more than once in the tick is one entry, with its count.
The steps under 50 ms are one sum.
The line ends with three counts for that tick, of the dispatcher's thread only: model picks made, stores opened and merged configs built (settings.md).
A tick of 1 s or less writes nothing.
The limits are constants, not config keys.
Nothing alerts, and `yard status` and D-1694-1 are as above.

### Launch scan work

The slow-pass line measures `fitting tickets to hosts` (placement and the explanation of why no host fits), `checking quota` (`out_of_quota`), `admitting tickets` (`admission`), and `recording why tickets wait` separately.
Fitting time is not the cost of a model pick: it includes placement and explanation work.
Repeated steps remain one entry with their count.

Picks of a repo share a built runner policy while the config in force is the same `Arc<Config>`; a set, clear or reload is visible to the next pick.
Host refusals, connections and lane tokens are still read on each pick, and ticket marks and host marks are read on the next tick.
Successful stop targets, including no target, are worked out once per ticket per tick across hosts.
Failed reads are not cached: they remain unread fits, and malformed events still fail their own ticket before the shared fit cache is touched.
The three log counts keep their existing meanings.

## 8. The watch

### Merge lock turns

Merge-lock order belongs to the ticket's merge visit, not a pass or claim generation (t-2722; contracts.md, the merge step).
Pass retries and replacement claims keep the first-wait order.
A ticket keeps that place until it merges or really leaves the merge step: a hold, a park, a new push, a merge repair and the other events that end a visit drop it.
Taking the turn, yielding it for lack of a build slot, the start of its own merge check and the discard of that check because main moved all keep it.
A waiter without a live lane claim is skipped until it reclaims a lane, without losing its original position among eligible waiters, even if its claim had already lapsed when it joined (t-2824).
It cannot block healthy lanes while capped or disconnected.
A caller that has used neither a claim nor a lane run still takes turns, for yardd-less callers and tests.
A merge check, including a host check at merge, asks for a build slot without waiting under the merge turn.
A reserved check that has not started yields the turn until it can start; another host's ready ticket can merge meanwhile.
Once a ticket merges after that check was reserved, the check is stale and its ticket can act: it is next in its first-wait order, to discard the check and start a new one.
A ticket which had the turn, gave it up with no check reserved and has not asked since is skipped until it asks.
A ticket which asks while its own lock is live under another holder keeps its place, and is still ahead of later waiters if that holder ends with no merge.
Main also moves with no yard merge, by a push or a merge by hand: a merge check's read of main which differs from the last one counts as a merge does, and the pass asks for the turn again, so an earlier ticket takes it.
A merge call already under way keeps its lease.
An open overlap wait also yields the turn: when the latest `merge.overlap_wait` or `merge.overlap_done` event is `merge.overlap_wait`, the ticket cannot head the queue, recover an expired turn or take a free turn until the overlap wait is done.
This lets the ticket whose merge it needs go first.
An interrupted pass with a running or finished-unread merge check keeps its current turn while it has a live lane claim; a reserved check with no runner handle is not such a check.
Later waiters do not move a recovering check to the back of the queue.
A recovering check uses the exact temporary merge commit when its head and base still match, including when the interrupted pass reset the clean worktree to the pushed head before recording the job end.
A ticket with no running job waiting on another ticket's `merge_lock` raises no stall alert: the ticket ahead is watched on its own.
A self-lock wait, as after lock loss or an interrupted check, is still judged for a stall because no other ticket accounts for its quiet.

Some faults raise no event: a job that died on a host leaves its ticket silent, a loop of parks or main merges goes round without a new kind of event, and a free lane stays free while tickets wait.
Each tick, at most once a minute, `yardd` reads these itself, with no model session, and opens a wait condition for each that holds (D-1148-1; `src/dispatcher/watch.rs`; the merge stall, `merge_stall.rs`).
Its alert goes to the role `[alerts]` names for its key.
Unset, `stall` and `churn` go to the role of the ticket's repo, and `idle` to the chief of staff, or with no chief to the role `[tickets] unknown_filer` names (D-1598-1, D-1708-1; roles.md section 9, "The coordinator's watch duties").

| Condition | Holds while | Key |
|---|---|---|
| `stall:<ticket>` | One liveness rule (t-1167): a ticket is stalled only when it has a running job whose own activity (the job dir's last `events.jsonl` write, or the supervisor heartbeat) is older than the window, or an open PR with no running job and no ticket event inside the window. Ticket events alone never decide that a running job is dead. The window is 45 minutes. `yardd` reads a job's activity as the newest of its job dir's `events.jsonl` write, where the dir is on its own disk, and the last session-log event a worker sent it (harness.md section 3), which stands in for the heartbeat of a job on another machine. A running job is judged by that activity alone: a ticket event, however recent, neither keeps it live nor stalls it. "No activity" means the job is gone or silent: before it counts a running job as live, `yardd` asks the job's host whether the job is alive, and a job whose job dir holds a `lock` naming a supervisor that no longer runs, with no `exit`, is gone, so its session log, however fresh, keeps nothing live (t-1266); a job in a long model turn, its supervisor up and its session log advanced inside the window, is live whatever its ticket events. A job on a worker's machine is judged by its stored session log alone: `yardd` cannot see its supervisor. Only when no activity of the job can be read, or every running job of the ticket is gone, is its last ticket event used. A PR is open from an `open_pr.done` with no `merge.done` or `after_merge.pr_closed` after it, unless GitHub reports it closed. At startup and at most once a minute thereafter yardd reads each such ticket PR, recording only changes between closed and open; the watch and open-PR limit use that observation, including when a PR is reopened. A failed read retains the last observation (or the event-based assumption if none); the next refresh retries. Observation events do not reset the stall clock. Nor is an open PR with no running job stalled while its head's checks were seen running (t-1767): each pass that waits on checks at `wait_ci` keeps when it last read one running (pending and not queued, required or not, excluding yard's own `yard/ci` verdict status), in the store and not as a ticket event. The window then counts from that read where it is later than the last ticket event, so a run that ends has the whole window after it, and a read older than the window holds nothing, as when `yardd` stops reading the head. While a check is still running, this holds only until the wait is `[waits] ci_minutes` old, counted as `ci:<repo>` counts it; past that `ci:<repo>` names the runs, and the rule for a ticket another condition holds applies. A head whose pending checks are all queued or not yet created is judged by its events alone. A running job is judged by its activity, whatever the checks show. A claim row alone is not counted (t-1160, t-1163): a hand-run ticket, a run mark (ticket 189) or a lapsed claim leaves one with no job behind it. Nor is a ticket with a hold. Nor is one with no running job whose open wait is at its merge, caused by a merge hold (ship order), an overlapping ticket ahead or a second review's approval (t-1227; a merge hold set while the ticket still waits at CI or review does not count, that wait is not the hold's): a second review's approval waits on the reviewer: after 12 hours the repo's `second_review.role` gets one reminder card per head, which an approval or a new head resolves, and the lane and the coordinator get none; its stall clock counts from the hold's clear, which is a ticket event, and a stall already open closes when the hold is recorded; the ticket it waits behind is watched on its own. Whatever its stored wait, a ticket with no running job is not stalled while its record holds an open overlap wait (`merge.overlap_wait` with no `merge.overlap_done` after it), or while it has a merge hold or an open blocker and the merge is its next step (t-1383, D-1383-1; t-2432); a hold or blocker with CI, a review or a fix next explains no quiet. The window never starts before the end of the last recorded outage of `yardd` (t-3008; `Store::outage`): nothing ran in an outage, so a ticket silent since before it is not stalled until 45 minutes after `yardd` returns, whether its quiet is judged by its events or its running job's activity. A ticket with no running job whose open wait is `lane_cap` on a connected host with no lane and no job slot free is not stalled either (t-2774): it waits on that host's capacity, not on a job that died. The window then counts from when a lane on that host frees, where that is later than the last ticket event, so a ticket not picked up within the window after it is stalled as before; a disconnected or unconfigured host, or one with a lane and a job slot free, is still judged by the events. A stopped ticket is not stalled: its park is with a role already. Nor is one another wait condition holds while that condition is under 45 minutes old: its alert names what it waits on, and past that the ticket is stalled too | `stall` |
| `churn:<ticket>` | Re-checked before waking: the open ticket is parked and its last two `parked` events have the same `reason` other than `workflow_edit`, and the standing park's taker is not the churn alert's sole role (an `unparked` ends the episode); the park notice names a repeated reason instead when its taker is the alert's sole role. A route naming two or more roles alerts all of them, even when one holds the park. An alert already open when this rule deploys closes on the usual re-check if no cause still holds; or 3 or more of `wait_ci.merged_main`, `wait_ci.merged_main_before_rerun` and `merge.repair_started` came after its last `wait_ci.done`, excluding those made while the repo's main was recorded red, and no job, local check or CI run on its current head is running; or the same named test failed on three successive recorded heads since the last green head, even while work runs. A repo with no main state recorded is green. A recorded decision or a role's `yard note` after the last green head acknowledges the churn through that ruling; only churn after it wakes again. Plain topic posts and activation journal lines do not count | `churn` |
| `idle:<host>` | The host's worker is connected, its lane cap has been above the lanes taken, and its job cap above the jobs in use (a host whose job cap is full can take nothing, t-1251), for 10 minutes by the reading each tick takes after its launch (a lane a merge freed and the next placement refilled raises nothing, even when it frees and refills between two watch passes; a host dropped from `[hosts]` and added back starts its clock again; t-1235), and a ticket the host may take (its marks, its repo served by the host, a host of its kind, not pinned to another host, and a free build slot when its next step runs in one: the check, a command node, or a merge waiting on a host check there; a job node needs only a lane and a job slot) has had an open `lane_cap` or `outranked` wait for 10 minutes. A paused launch writes `paused` rows, so it raises none. Both 10-minute windows remain; the condition must also survive a full dispatch tick after a claim attempt, and is re-checked before waking | `idle` |
| `merge-stall:<repo>` | The repo has a ticket ready to merge and has merged nothing for 30 minutes, counted from when such a ticket first waited or from the repo's last merge, whichever is later (t-2825). Ready means open, not stopped or held, at the merge step, with no merge hold and no open wait on a second review, a blocker, an overlapping ticket ahead, a red main, a release hold, a host check or its own checks; a gate the record still shows shut counts though its wait row has ended (an open blocker or overlap, a held `main:<repo>`, checks or a host check last waited on since CI passed, a second review due on the pushed head with no approval); a repo with an open `release:<repo>` has none. The alert names the merge lock's holder, else the ready ticket that has waited longest, and its wait. It is raised once, and closes when a merge lands or nothing is ready. A paused yard or repo raises none. The 30 minutes start when the watch first sees the repo with a ready ticket, are kept in the store across restarts, and start again after a release hold, a pause or a time with nothing ready | none: the repo's role |

Delivery (t-1281; storage in t-1282, activated in t-1283): every yardd alert to a role waits for the fixed 10-minute clock sweep (:00, :10 and so on), or for the shared sweep with `[roles] sweep_minutes` above 0 (roles.md section 3, "The shared sweep"), where a red main's alert is immediate too.
The exception is each alert for a merge waiting on that role's second review, including its reminder card: it starts its own activation at once, pulling no pending alerts forward.
Owner, role and lane posts remain immediate.
The sweep rechecks pending alerts, resolves cleared causes and alerts whose tickets closed, and queues one `alerts` activation per role with any left.
Membership is frozen; arrivals while queued or running wait for the next sweep.
At launch recheck only the frozen members, omit cleared or answered ones, and start nothing if none remain; do not rebuild the batch.
Each batch starts a new `alerts` session, never resumed.
Only a role's reply naming an alert post with `--reply-to` counts as delivery; a general post answers none.
A reply does not resolve a condition alert, whose cause must end.
On any batch end, including failure or yardd restart, listed alerts still holding without a reply return to the next sweep, with no retry inside the batch.
A batch that ends after a clock boundary waits for the following boundary, not a catch-up sweep for the boundary that passed while it ran.
See roles.md section 3, "Alert sweeps", for the owning delivery rules and evidence.

One rule applies to every alert kind: an alert wakes a role only while the condition or record it reports still holds.
Immediately before starting the activation, yardd re-reads condition alerts (including stall, churn and idle); if the cause cleared it resolves the alert and starts nothing.
Event alerts persist the id of the park, job or finding they report: the same park must still be open, the failed job must still be the ticket's latest job with no newer job started, and a finding must still be open.
Resolved alerts never start a queued activation.

One alert per condition until it clears.
A condition holds no ticket, so a park cannot release it; the watch closes it, with the clearing line on its alert's topic, the first pass it no longer holds: an event on the stalled ticket, a stop or a close, a green head or a different park reason, a lane taken.
A watch with nothing holding writes nothing and starts no activation, so it is never an activation that ended badly.
Quota pacing is not watched: the spend brake holds a ticket at a cap.

## Cost

- The engine: the fold walks a table where it now matches an enum.
  The 30 rules of contracts.md keep their code and move under a node type.
- `yard job end`: one route, one table, form validation.
  Each brief loses its format section and gains four lines.
- Sessions: a resumed fix reads the session's context from cache or pays one cache write.
  A fresh fix job today reads the brief, the diff and then the files it needs again, at full price each time.
  Which is cheaper per ticket is the second measure.
- A new failure: a session resumed with a wrong idea keeps it.
  The reviewer, always fresh, and the verifier, which resumes only a reviewer and only for a small fix, are the guard, and `yard session reset` is the remedy.

## Contract changes

- spec.md 4.4: the step list is the default pipeline; "Each step is a fresh model job" and the fix-job sentence are replaced by section 4.
- `src/conductor/event.rs`: `command.done`, `command.failed`; `job.ended` {`job`, `outcome`, `handoff`}; `check.done` gains `receipt`; `job.model_picked` gains `session` and `why`.
- contracts.md: the rules every event shares say each node event gains `node` and `outcome`; "How the position is derived" opens with the walk of the graph.
- contracts.md, Migrations: `handoffs`, `check_receipts`; `sessions.kind` gains `lane`.
- identities.md section 2: `job end` for a lane on its own job, and a new identity, the reviewer job's token, which permits `job end` on its own job and `slot run` for it, and nothing else (DECISION-797-1); `pipeline show` for every identity; `check forget` and `pipeline check` for a role.
- parks.md: reasons `question` and `pipeline_changed`.
  identities.md: `ticket place` for a role.
  contracts.md: `ticket.placed`.
- descriptions.md: the PR's description is built from `changed`, `check`, `left_out` and `weakened` of the newest author handoff.
- review-rounds.md sections 1c and 3: the claim lines and `EVIDENCE` blocks become form fields; the limits are unchanged.
- roles.md section 10: the sessions table gains the `lane` row.
- `yard.example.toml`: `[pipeline]`, `[forms]`; `[service] tick_secs` (section 7).
- Splitting a big ticket (t-955): repos.md `split_lines`; parks.md reason `too_big`; contracts.md `ticket.split`, `ticket.whole` and the git port's `branch_lines`.
- A verify resuming its reviewer (t-1086): the git port's `lines_between`.
- A decision post minting a `D-` id (t-1231): contracts.md, Migrations: `decisions.post` (migration `202612201200_decision_posts`).
- A moved line counted once (t-1151): repos.md `split_lines`; parks.md reason `too_big`; contracts.md `too_big`'s `seen` and the git port's `moved_lines`.
- The watch (t-1148): `[alerts]` gains `stall`, `churn` and `idle`; console-api.md's table of condition routes gains their rows.

## Decided

1. The pipeline is nodes, outcomes and edges in config, with what happens inside a node owned by its type.
   Rejected: fine-grained nodes; edge expressions; scripted nodes for now.
2. Every cycle is bounded by a `limit`.
   Load refuses a pipeline whose edges reach a merge without passed CI and an approving review, and the merge node checks both itself.
3. A job ends with `yard job end`, an outcome and a form.
   Nothing is parsed from its text.
   An author job has a third outcome, `question`.
4. The handoff form is written at every job end.
   Reviewers read the fields a PR description would hold and no others.
5. One author session per lane, resumed by every author node.
   A new one starts only when the old cannot be resumed.
   Reviewers are always fresh; a verify resumes its reviewer for a fix of no more than 200 lines in the files that reviewer's findings name, never for `second_review`.
6. After a compaction the brief is put back, not a handoff.
7. The local check is yard's step.
   A pass leaves a receipt keyed by tree, command, tools and host, good for a few days; a failure resumes the author; exit 75 with matching slot evidence waits, a refusal parks, and another unmatched exit 75 is a lost-check rerun.
8. What no event reports, `yardd` watches with no model session (D-1148-1): a stall, churn, idle lanes and a repo that stops merging, each raised as a condition alert only while it holds.
   No timer wakes a role.
   Rejected: a coordinator activation every 30 minutes; a watch of quota pacing.
