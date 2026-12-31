## The problem

A park is how the conductor leaves the common path: it stops, writes a `parked` record and waits for `unparked`.
Three documents say who acts on it, and they disagree:

| Source | Who takes a park | State |
|---|---|---|
| spec 4.4 | A lane agent, "a model session started to handle a parked ticket", for every park that does not wait on an edge | Not built, not designed |
| roles.md section 1 | The role whose `parks` list holds the reason, through an activation (roles.md section 3) | Designed, not built; a reason on no list goes to nobody |
| In practice | The build coordinator, who reads `yard status` or the console and unparks by hand | How every park so far was cleared |

A park is a record on the ticket and nothing else: no post, and `yard status` does not list parked tickets (issue #182).
A stopped factory looks the same as an idle one.

Yard is sized for a project that merges about 30 tickets a day.
At that volume a park nobody hears about is a lane held for hours, and a condition that parks every waiting ticket at once (a GitHub outage, a host that drops off the network) stops the factory until someone unparks each one by hand.

## What this design sets

1. A condition that clears by itself is a wait, never a park (section 1).
2. Every park has one taker, a role, recorded on the park and asked on the board (section 2).
3. There is no lane agent.
   The taker is a role, and a role sends a lane back to work with `yard unpark --note` (section 3).
4. A park nobody acts on reaches the owner once, after a set time (section 4).

A start hold on a parked ticket with no unfinished job releases the park even when the ticket keeps its claim (move.md section 3); the hold keeps it from starting again until it ends.

## 1. Waits and parks

The rule for the conductor and for every new failure it learns to see:

| The condition | Is |
|---|---|
| Clears with no change to the ticket, its branch or a decision: a GitHub outage, a rate limit, a host whose worker is not connected, CI still running, a red main | A wait. It holds no build slot, is retried on the dispatcher's tick, and does not count toward `pass_failed` |
| The owner has not yet approved this merge, in a repo that asks for it (repo-policy.md section 4; not built) | A wait, `merge` with cause `owner_approval`. It holds no lane, is not a stall, and its card is the only notice. After the owner turned it down the cause is `owner_declined`, and the repo's role is started with the note |
| Needs someone to change the ticket, its branch, a document or a decision | A park |
| A job ends `blocked: environment`, every `failed:` command of a verify is a slot wait (whatever else it leaves open or raises), or a check exits 75, after `yard slot run` timed out with yardd's recorded cause `full`, `spacing`, `queued`, `repo_full`, `main_fix`, `urgent`, `marked`, `restoring` or `prepare` (the slot's directory was not ready in time, t-2282), still belonging to that job | A build-slot wait. The job ends and frees its lane; the same step runs again when its recorded host has a free build slot that the slot order gives to the ticket, which is then kept for it (worker.md section 6), resuming the lane's session in the same worktree when possible, otherwise starting fresh from the saved work. For `restoring`, no slot is free until the worker registers. A verify runs again on the same head without recording its interrupted verdict or starting a fix; its new and branch findings are kept, open, as `verify.findings_kept`, and the next verify is sent them; its `elsewhere` defects in code main has are filed (`sighting.filed`), and a finding it listed as pre-existing stays open and is sent again. A verify with a failed command that is not a slot wait records its verdict and parks `environment`. A check's wait is not a lost check. It spends no `job.retried`, failure limit or unfinished-job retry. The ticket shows the host and `build_slot` |

Build-slot waits (t-1345, t-2106, t-2217) continue without a park, post, alert or role session, however many times they recur or how long the slots remain busy, except for the host-level sustained-blockage alert below.
The ticket starts no job until a slot is free and the slot order gives it to the ticket; a slot that only changed hands is no reason (t-2493).
That slot is kept for the ticket until a command of its job claims it, the job ends, or 5 minutes after the job started, and the job's brief says so (`slot-kept.md`).
None is kept for a ticket that cannot start: no free lane or job slot, held, blocked, parked or closed.
An `urgent` ticket counts as having a lane while it may take one over the cap, and then goes on as soon as a slot is its to use (order.md section 4).
The ticket keeps its place in the slot order throughout (t-2218), also when the 5 minutes run out: it ranks by the first unserved ask of its waits, ahead of equal builds that began to wait later (worker.md section 6, Slot order).
A host with cap 0 waits; without a known cap, the ticket goes on when no slot is held; a restoring worker must register before its slots count as free.
The historical count is per ticket across steps and heads; `restoring` does not change it, and a job command claiming a build slot or an unpark clears it.
Other causes, including `disk`, `memory` and guards, and an environment failure with no matching timeout record still park immediately.
A later timeout replaces the job and cause without resetting the count.

A build-slot wait active for two hours also counts as having a lane for the shared urgent over-cap allowance (t-2716).
Age is from the first unserved ask in the current run of waits, including repeated job timeouts; if a yardd restart lost that place, use the active wait's `since_ms`.
A red main's fix leads, then urgent work, then the longest waiting eligible ticket; only one urgent or long-waiting ticket per host may use this allowance over the cap.
Capacity and the other admission guards still apply, and slot order does not change (order.md section 4).

A host whose positive build-slot cap is filled by the same holders for two hours raises one informational alert to the chief naming the host, holders and holding times (t-2219).
No waiting ticket is held or parked and no role session starts.
The alert resolves when a slot frees or the holder set changes; a new set must remain full for two hours before another alert.
With no chief configured it goes to the first role in `[alerts] idle`.
The watch measures an unchanged full set from its first observation, so a restart starts that observation again.

A job that did not finish is retried once before the ticket parks.
Three cases share one retry per job kind and commit:

| Case | Rule |
|---|---|
| Ended its turn with no result recorded (`no_result`) | Unless Fiber's reviewer denied the last `yard job end` call: then park `denied` without a retry, with the command's first line (not its form) and the reviewer's reason word for word. A recorded form wins, and refusal of another command does not count. Otherwise, one more job told what the first job left uncommitted and asked to run the tests in the foreground and end through `yard job end` only after they exit. On a `continue` node it resumes the lane's session, as any author job there does, and that note is sent with what is new since the last prompt; elsewhere it is a fresh job with the brief unchanged plus the note. A `STATUS: DONE` in its text does not make it done |
| Cut short (`cut`): a model job whose supervisor or host went with no end recorded (the job's `exit` is `lost`: a restart, a lost worker), or whose harness process was killed with no result line while its supervisor lived (the record says `cut`) | The same: one more job with the same note about uncommitted work. On a `continue` node it resumes the lane's session when the harness can resume the cut job's session, under the session-age rule (pipeline.md section 4), and the note goes with what is new; when it cannot, and elsewhere, it is a fresh job in a new session with the same brief plus the note (`why` `cut`, t-1085). The note is added on every runner, with the way to end only where jobs end through `yard job end` |
| A review, review-behaviour or verify job whose harness ended its turn failed with no verdict and no cut (`no_verdict`, t-1025): its final text ends in the harness client's own line "The run ended without a verdict", as a hub or network fault mid-turn leaves it (a short DNS outage failed three such jobs in four minutes on 12-18); or it lost Fiber's hub, its final text or error output holding the client's line "No answer before the connection was lost", its text often empty and its exit `0` (t-1536) | A fresh job on the same commit with the same brief. A second failure parks `job_failed`, and its `seen` names both job ids. A failure whose text is a model's own answer, and an author's job with this text, keep their own rules. `yard stats` counts these retries beside `no_result`'s |

A job whose runner recorded `exit` `lost` because its supervisor died with no `exit` written is lost, not cut (D-883-1, as worker.md rules for a job whose dir or `exit` is missing): it counts toward no failure limit but a host check's (below), its pass ends, and the step runs again with a new job, with no retry spent.
The retry rule above is for the other cuts.

A job that lost the hub is retried only once the hub on its host answers (its socket takes a connection and says `hub_hello`): before the retry yard asks, on the box or through the worker, every 5 seconds for up to 2 minutes.
The 2 minutes are elapsed time, the asks included: each ask gives the hub 5 seconds or what is left of them, if less, and an answer that comes after them is too late.
A hub still down parks `environment`, its `seen` saying the hub on that host is down, with no `job.retried`, so the retry is not spent and is still there after an unpark.
A host whose worker is not connected waits, as at any other call.

Once the hub answers and before the retry starts, yard stops the session the lost job left behind, on that job's host (t-1537).
It stops only the session whose id that job recorded, or else the one the client's line names (`Session s_…`): never one picked by worktree, name or age, and never the hub.
With no id, nothing is stopped.
The stop sends that session a `close` with `now` and has 30 seconds, or half the claim's lease if that is less.
A session not shown to have exited by then (the close was refused, or the stop failed any other way) may still be running: the retry runs all the same, since a reviewer writes nothing in the worktree, and `job.retried` records the id as `may_still_run`.
The session's tokens, as far as its log can be read, count on the lost job: the larger of each count the job recorded and the log gives, never their sum, since a reviewer's session is its job's alone.
A verdict the old session gives later is ignored: before yard waits for the hub or stops the session it closes the lost job's verdict on the job's row (`jobs.verdict_closed`), and `yard job end` refuses one from then on, also after `yardd` restarts before the job's end is recorded.
A verdict recorded before that counts, and the job is not retried.

A build, fix or merge repair whose context filled up has a retry of its own, `context_full`: one per step since the last unpark, counted apart from the shared retry above, with no other retry on top of it (pipeline.md section 4, "A context that fills up").

A build step's build that ends `blocked: other` having changed nothing does not park the first time: it starts once more on the next model of its list, `job.retried` with `rule` `gave_up`, once per ticket (models.md section 3, which owns the limits).
A second one parks `job_failed` naming both jobs.

The retry is logged as `job.retried` with the first job's id and its rule.
A second cut, no-result or no-verdict on the same commit, in any order, parks `job_failed` as today.
A timeout, a stop, a harness that reported an error or a limit, and a check or command job are not cuts and keep their own rules; `check.lost` is unchanged.

A repo's host check (repos.md section 2) is covered, during the CI wait and at the merge (t-1471).
A host whose worker is not connected, or was refused for its build, when the step reaches it is a wait on `host:<name>`: it holds no build slot, starts no role, and the host-down alert (worker.md section 5) is its only notice.
A host lost after the step started on it, connected and accepted, is the same wait the first time.
The second such loss in a row of the same step, on the same head and host, parks `environment` (D-1471-1).
A loss is the worker going away while the check runs, or the worker being there without the check's job, so for a host check a lost job does count toward this one limit.
A later check job on the same head and host that startup recovery ended as lost counts as the second loss before a new check starts (t-2234).
A job found gone after its host's loss was counted is that same loss, so one reboot counts once.
A host check of the step that completes on that host, a new head and an unpark each clear the count, and one that completes on another host does not; a failure while the host is disconnected or refused never counts, so repeated deploys park nothing.
A host that is not in the fleet, and one that gives no checkout of the head, park `environment` at once, as any other `environment` failure parks.

Built or filed: a GitHub 5xx or transport error waits (#189); a refused merge waits up to its cap (#189); a host with no connected worker waits (#175); a main whose CI is still running is not red (#164, #171).

A wait has no end, so one that lasts needs a voice.
`yardd` keeps one record per condition, not per ticket: `github`, `host:<name>`, `main:<repo>` and `ci:<repo>`, a host's guards, `host:<name>:disk`, `host:<name>:memory` and `host:<name>:cpu` (repos.md section 5), `host:<name>:harness`, a ticket marked for the host whose step has no harness entry the host can run, and `host:<name>:serves_none` (D-820-1), a worker's host connected with a free lane that has served none of the repos with ready tickets for 10 minutes, a constant kept in the store so a restart of `yardd` does not restart it: each repo with a ready ticket, whatever host it is marked for, is missing from its `capacity` (no clone), or has a clone while the host is `only_marked` and the ticket is not marked for it.
It holds no ticket, opens on that tick, names each repo and why ("Serves none of <repo> (no clone)" or "(only_marked)"), and closes as soon as the host serves one of them, has no free lane or is not connected; `yard status` and System's Machines card show it on the host's line.
While the host's worker is not connected, the wait ends on the tick its ticket loses the host mark or a `not-harness` mark it waited under, which `yardd` reads from its own state, but sends no harness alert, since entries cannot be read: worker.md's alert that the host is down is the voice.
The first three open when the first pass waits on them.
`ci:<repo>` opens when a ticket of the repo has waited on one head's checks for `[waits] ci_minutes` (default 60), counted from the step that began the wait, not from the push, since CI running for less than that is the common path; it closes when no ticket of the repo is past that time.

A build held because actual free lanes-disk space is below its repo's nonzero `build_free_gb` plus the host's floor also opens the host disk condition: it names the repo, free space and required total.
A hold only on space promised to running builds does not open it, and the condition does not keep other repos' tickets off the host.
Other slot holds do not interrupt a continuing shortage, and after a restart the condition keeps its age while the held ticket's next pass establishes its wait.
It closes once no build is held for the repo-specific shortage and the host is within its floor (repos.md section 5).
The same delay and role apply as for the host's disk guard.

| Rule | Detail |
|---|---|
| Opened | When the first pass waits on the condition. A `host:<name>` condition counts every open ticket placed on the host, whether or not its claim is live, and every ticket that waits on the host though placed elsewhere, as for a host check (t-1471); a `main:<repo>` condition counts the tickets the red main actually holds: those held at their merge and those waiting `main_red` (order.md section 4), not the ticket marked as main's fix, nor one blocked for another reason. A red main holds no start, so a start is not in the set. The count, the alert's ticket total and the `yard status` row all use that set, since the total is what the urgency of the fix rests on |
| Alert | One `alert` post to the condition's role once it has been open `[waits] alert_after_minutes` (default 30; `ci:<repo>` alerts when it opens): by default the chief of staff (roles.md section 1, Areas) for `github`, and the repo's role (`[repos.<name>] role`) for `main:<repo>` and `ci:<repo>` (each its `[alerts]` key, console-api.md (Alerts a role acts on)), and the role `[alerts] host` names for `host:<name>:disk`, `host:<name>:memory` and `host:<name>:harness`. `host:<name>:serves_none` sends its one alert, from `yardd` to each role `[alerts] host` names (unset, the chief or unknown filer), naming the host, the repos and why, on the tick it opens; none while it stays open, another only after it closes and opens again, and nothing when it closes. `host:<name>` raises no alert of its own: worker.md section 5's alert that the host is down, raised after `host_alert_secs` and sent to `[alerts] host`, is the one alert for a dead host. The `github` alert goes to the roles configured in `[alerts] github`; when unset it goes to the chief, or to `[tickets] unknown_filer` if there is no chief. The post lists how many tickets wait on it; a `main:<repo>` alert names each failed check, its run and the platform it runs on, and a `ci:<repo>` alert the runs that are stuck. An alert that names them waits until `yardd` has read them: a failed read is tried again at the next tick or pass, and the alert is posted once, with them. A brief names a red main's failed checks whether or not a condition is open. It is not repeated |
| Closed | When a pass that waited on it gets past it (a `github` or `github:<repo>` outage ends when one of its holders' passes gets past it, since GitHub has then answered); a ticket that is parked or closed no longer waits, so it stops holding any condition at the next tick; for `ci:<repo>`, when no ticket of the repo is still past the threshold, so the last one to clear closes it, not the first. A condition that closes before its alert posts nothing. One that closes after it has `yardd` resolve the alert with an `event` saying it cleared and after how long; the thread stays open. An `alert` from `yardd` to a role is the root of a topic (console-api.md (Alerts a role acts on)), so the role can post in it; `yardd` resolves it when the condition ends |
| Shown | `yard status` and `GET /api/status` list open conditions with their age and ticket count |

A ticket that waits on its checks can hold `ci:<repo>` and be `stall:<ticket>` too (pipeline.md section 8).
Both alerts are kept: `stall` names the one ticket after 45 minutes with no event, and `ci:<repo>` the repo's stuck runs after `ci_minutes`.
`stall` is held back only while a check of the head was seen running in the last 45 minutes, and no longer once a run still going has waited `ci_minutes` (t-1767; pipeline.md section 8): a normal run can take longer than 45 minutes, and records no event.
Checks that are all queued or not yet created hold nothing back.
Rejected: holding back `stall` for any wait on checks, which would leave a ticket whose checks never start unnamed until `ci_minutes`.

A repo that stops merging is told of apart from any one ticket's wait: `merge-stall:<repo>` opens when a ticket has been ready to merge and nothing has merged for 30 minutes, and reaches the repo's role once (t-2825; pipeline.md section 8 says which waits do not count as ready).

A ticket with no running job waiting on another ticket's `merge_lock` is not stalled (t-2722).
A self-lock wait is still judged for a stall: no other ticket explains that quiet.
Its first-wait order survives pass and claim changes, but an expired lane claim is skipped until it reclaims a lane so disconnected or capped tickets cannot block healthy lanes.
An unread merge check keeps the current turn while its lane claim is live rather than joining the queue again.
The ticket ahead is watched on its own; a queue progressing normally needs no alert per waiter.
Contracts.md's merge step owns the turn rules.

Two more conditions alert a role, once per condition, closed with the clearing line when they end.
A GitHub outage on one repo is `github:<repo>`, and alerts the role `[alerts] github_repo` names after `[waits] alert_after_minutes`.
A required check queued over an hour is `ci-queued:<repo>`; it alerts the role `[alerts] ci_queued` names, beside the `ci:<repo>` alert.
Neither goes to `owner` unless console-api.md (Alerts a role acts on) sends it on.
A stored row under the outage's old name is read as `github:<repo>`; no migration rewrites it.

`session-log:<role>` holds no ticket.
It opens when one or more of the role's sessions ended more than 15 minutes ago, within the last 24 hours, and their logs have not been stored whole; a session with no events counts too.
One alert per opening names the role and number of sessions, routed exactly as `yardd:cpu` (`[alerts] yardd`, unset: `host`).
It closes and resolves that alert when no session in the window remains incomplete.
Completion is a transport receipt, not the presence of a harness `end` event (harness.md section 3).

`yardd` watches its own process the same way (t-1747): `yardd:memory` and `yardd:cpu`, from the samples it keeps (contracts.md, Service).
The limits are `NOW_LIMIT_MB` of memory now and `CPU_LIMIT_PERCENT`, 50% of one core.
They hold no ticket.

| Rule | Detail |
|---|---|
| Opened | After 6 samples in a row over the limit, all of the current run of `yardd`. A figure that could not be read neither counts nor starts the count again |
| Alert | One per opening, from `yardd` to the role `[alerts] yardd` names (unset: `host`'s), on the sample that opens it, not after `alert_after_minutes` |
| Closed | After 6 samples in a row at or under the limit; `yardd` then resolves the alert. A restart leaves an open condition open. To open or to close, a memory sample from a run's first hour does not count, since `NOW_LIMIT_MB` applies an hour after start |

The peak since start is recorded and never alerts: it cannot fall, so one spike would hold an alert open until a restart.
`yard doctor` reports it.

A red main that lasts is work, not waiting.
The `main:<repo>` alert is the repo's role's cue to file the ticket that fixes main, with the check and run from the alert; tickets go on waiting until main is green or the repo's `main_checks` (repos.md) stop counting that check.

Amended: owner 2026-12-19, one role per repo (the alerts' default roles).

Rejected: a park after an outage wait has lasted too long.
Parking an outage turns it into one park per waiting ticket, each needing an unpark, which is the failure this section removes.
Build-slot waits follow the same rule.

### 1b. Several parked members of a group

The members of a `group` node run at the same time (pipeline.md section 1, "Groups"), so more than one can park on one head (t-1739, D-1736-1).

- **The ticket parks after all have ended.**
  A member that parks is recorded as `member.parked` (`member`, `head` and the fields of `parked`) and stops no other.
  While another member runs, the ticket is not parked and starts no taker.
  A `stopped` park is the exception: it stops every running member and parks the ticket at once.
- **One park.**
  The ticket shows one `parked`.
  Its reason, and so its taker, is the first of `spec_gap`, `finding_stuck`, `environment`, `job_failed`, then any other; ties go in `members` order.
  A finding that parks counts for each review that left one.
- **`seen` names every parked member** under the line `parked members of the group:`, one entry each, first the one that gives the reason: `<member>: <reason>: <its own seen>`.
  The logs of all are attached.
  When a single member parked, its park stands as an ordinary one does.
- **A park comes before the fix.**
  With one member parked and findings open from another, the park stands first and the fix starts after it.
- **An unpark reruns only what has no result.**
  Results on the head are kept: a passed check, and a review that ended, with or without findings.
  The members that parked with a job run again.
  A `member.parked` holds only while its `head` is the head, and an unpark or a placement ends it.
- **Findings outlive the unpark.**
  A plain unpark does not answer a finding that parks, so when the park named one and the unpark did not rule on it, the ticket parks for it next, by the rules of its reason and with that reason's taker.
