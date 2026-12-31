## 6. Lane cap and build slots per host

Both caps already exist per host: `[hosts.<name>] lanes` and `builds` in the config, and the `slots` table that a role sets with `yard caps`, never above the worker's `capacity`.
What changes is that the dispatcher reads them for every host instead of only `[service] host`.

- Effective cap for a host = the lower of a role's cap (`slots`, else config) and the worker's `capacity`.
  The host's ceiling lets whoever runs it lower the load without touching `yardd`.
  Once a worker has sent `capacity`, an omitted `lanes` sets no worker lane ceiling: the role's cap still applies, but the over-cap allowances in order.md section 4 are not bounded by a worker lane ceiling.
  An in-process host's configured `lanes` remains its ceiling.
- A connected worker that has not yet sent its first `capacity` has zero lanes and zero builds: nothing starts or builds on the configured limits, which its ceiling may be below.
  Until yardd has read that `capacity`, a launch on the connection fails as on a down host and the pass waits, so a build slot taken on the caps of a moment before (the host down, or an earlier connection) starts nothing over the new ceiling.
- A ticket placed on a host no longer in `[hosts]` is listed as unplaced whether it holds a claim, is blocked, or is a candidate.
  A close needs no free lane: it ends a ticket's work, and a ceiling at zero must not keep it from stopping its job.
- Hold logging (t-2981): when a free slot is withheld, `build slot hold_start` names `host`, `ticket` and `rule` (`absent_check`, `seeker` or `kept_job`).
  `build slot hold_end` names the same fields and `held_ms`; repeated polls do not repeat the lines.
  The started job's five-minute kept-slot limit is unchanged.
  To measure after deploy, reconstruct the free-slot timeline from the numbered grant/free lines and the configured cap, restrict it to periods with a build-slot waiter, and intersect it with these hold intervals, grouped by host and rule.
  Count overlapping intervals only once for total empty-slot time; keep per-rule totals separate, including unclassified empty time and intervals cut by a restart or the measurement window.
  Compare the same duration and workload windows before and after deploy, and report the free-to-grant median and 90th percentile as well as empty slot-hours.
  The reproduced mechanism is not proof that it explains all the reported production gaps.
- `Shared.slots` becomes one `BuildSlots` per host; `Gated` takes the pass's host's.
- Slot order: first, while its repo's main is red, a build of the ticket marked as main's fix (`fixes_main`) takes the next free build slot ahead of every other waiting build, merge checks included (order.md section 4, The fix of a red main goes first for a build slot).
  Then a build of an effective-urgent ticket goes before merge checks and other builds, on every host; priority is reread while it waits, and an urgent build that does not fit holds nobody back.
  Then a merge check (the repo's `merge_check`, run at the merge step) goes ahead of every other build and check waiting on the host, since it is short and its result ends a ticket.
  A repo's host check (`host_checks`, repos.md section 2) sorts with merge checks on the host it names (t-917).
  A slot that frees while a merge check waits is kept for it; other builds take a slot only when one is free beyond the merge checks waiting (t-626).
  Among builds these rules rank equal, the one whose wait began first takes the next free slot; this is the plain order (t-1509, D-1509-1).
  Build slots have no started-ticket rank: the rule that a started ticket goes first is for job slots only (order.md section 3).
  A build the host does not fit (memory, disk, its repo's share) holds nobody back; while one that began first fits, a build behind it that would take its room waits with cause `queued`.
  A `yardd` check whose wait ran out keeps its rank until `wait_secs` plus 30 seconds after its last ask.
  When that absent check would hold a free, usable slot ahead of an asking build, yardd requests its ticket's next pass at once and raises the dispatcher wake; it does not wait for the retry time.
  The dispatcher clears `not_before` only if the ticket's last pass ended in a build-slot wait (including a build-slot admission hold), never for a rate limit, error or another wait.
  The slot is held for at most 15 seconds from that wake, or until the original `wait_secs` plus 30-second limit if sooner, one slot for each such check.
  There is at most one slot wake per ticket per `wait_secs`; once its wake's hold ends, nothing further is held for it in that interval.
  The slot state and wake request are handed over without acquiring dispatcher state while the slot lock is held.
  While it is away, whether it is a red main's fix, its mark and its priority are read again as a waiting build's are.
  After the limit it holds nothing, and its first-wait time counts only if it asks again (kept a day).
  A check that ended or was stopped is dropped at once.
  All asks of one `yard slot run` use one key.
  A ticket keeps its place (t-2218, D-2218-1): the time of its first unserved ask in its run of build-slot waits.
  Its next job or check ranks by it, inside the order above, after the job ended and the lane was released, in a fresh session, at a later job or step, and after any number of timeouts, so once it asks, later arrivals do not pass it and it takes the next slot it fits.
  A merge check discarded because main moved leaves the ticket that place, whether or not it got a slot, so its next merge check ranks by its first wait; a host check does the same.
  The place a merge or host check took a slot in ends once the ticket leaves the merge step: it asks for another build, or a push, a failed check, a merge repair, an overlap wait, a moved worktree or its merge is recorded.
  The place ends too when a guard of the ticket claims a slot, or when the ticket parks, is unparked, closes or is reopened; a slot given back unclaimed, as one that came after the run's cap, does not end it, and neither does a guard naming its command's pid after its first claim.
  A run or check that began to wait before the place ended keeps its own rank, and its next ask begins the ticket's new place at the time of that ask.
  A slot is left free for a ticket that is not asking in one case (t-2493): the ticket's last job or check ended in a build-slot wait (parks.md section 1).
  Its pass starts a job only when a slot is free and this order gives it to the ticket, counting its place, the builds asking and the other waiting tickets.
  That slot is then kept for the ticket, and other builds wait with cause `queued`, until a command of its job claims it, the job ends, or 5 minutes after the job started, whichever is first; a check takes it as it starts.
  When the time runs out the ticket's place stays.
  Between two passes of waiting tickets, an asking build refused because a free slot belongs to one of these tickets (a seeker) requests that ticket's pass with the same wake and 15-second cap as an absent check, never later than its original retry time plus 30 seconds.
  Triggering on the refusal also covers a slot that becomes usable when a guard clears, rather than when a running build frees it.
  If the ticket does not ask in time, the next asking waiter gets the slot; the ticket's place stays for its next ask.
  Each host keeps or holds one such slot at most; a second waiting ticket goes on once the first's command has claimed its slot.
  None is kept or held for a ticket that cannot start (no free lane or job slot, held, blocked, parked, closed): the next in the order gets it and the ticket keeps its place.
  A red main's fix, then an urgent build, then a merge check may take a lower-ranked kept slot no command has claimed.
  A kept slot is in memory only: a restart frees it.
  A run that names no ticket has its job's place alone: it ranks by the place of that job's last unserved run when it asks within 5 minutes of the job's last ask, with no slot left free for it meanwhile, and the place ends when a run's guard claims a slot or when the job has not asked for 5 minutes.
  `yardd` cannot tell a run that is over from one that is late to ask, so a place is not moved: the first run of the job or ticket now asking ranks by it, and a late run that asks again has it back, though another got a slot meanwhile.
  Of two runs of one job or ticket at once, the first keeps the place and the second ranks by its own first ask, at the back.
  A run outside a job keeps its place only across its own asks.
  Places are per host and in memory only: a restart starts the order again.
  A build of a ticket marked for the host (`host:<name>`) goes ahead of every unmarked build of its effective priority or lower, after a red main's fix: while it waits and would fit, such a build waits with cause `marked`; an urgent build is not held for it, a merge or host check is held for a marked build of its level or below and a marked build is not held back by an unmarked check's kept slot, and a marked build the host does not fit holds nobody back (order.md section 3, A ticket marked for a host goes first there).
  A queued merge check reserves capacity only where it fits, including beside earlier checks' reservations.
  Stopping a check withdraws its queued key even when the stop already ended its job, so its pass can release the lane.
  If a `slot take` caller disconnects, yardd gives back its grant only if still unclaimed: a retry may already have claimed that same run's key for a live command (t-2251).

- A ticket with an active build-slot wait at least two hours old shares the urgent slot-waiter's one-per-host over-cap allowance (t-2716): it counts as having a lane for keeping a slot, under worker capacity and all other guards.
  A red main's fix comes first, then urgent work, then the longest waiting eligible ticket.
  Age begins at the first unserved ask of the current run of waits, through job restarts and timeouts; after yardd loses that place on restart, use `since_ms`.
  The build-slot order above is unchanged.
  A released CI pass that is still reading settles before such a waiter takes an extra lane, and a lane host drained to zero jobs does not admit a review-worker job over the cap.
  If admission is refused after keeping a build slot, it releases the unstarted keep on the job's host, including the review worker.
- Refreshing the build queue (t-2091): waiting builds on a host share one periodic read of the waiting and absent builds' fix status, host marks and priority, about once a second.
  The store is read outside the queue lock; a slower old read never replaces a newer result.
  A reader that leaves or stalls does not prevent a later refresh.
  A slot that becomes available still gets a fresh read begun after it became available, rather than relying on the periodic read.
- Ordinary placement on a host with work only it can do (t-2907): the host-check and host-kind scope, the work that counts, priority and urgent and red-main exceptions, wait detail, and the rule for moves are in order.md section 3, "Ordinary work on a host with work of its own".
  This does not reserve a build slot.
  A ticket already placed there goes back there for its later fixes and checks, except that it moves off before its next job or check once that work waits (parks.md section 3, Moved for a host's own work; t-2908).
- Each tick, the dispatcher runs held tickets on their own host as today, then places each ready ticket on a connected host that serves its repo (`capacity.repos`), ties in config order.
  A host with a free lane always ranks above one without.
  Among hosts with room, rank first by the shortest build-slot queue per slot, then by free lanes minus parked tickets that will return to that host (t-2982).
  The parked backlog includes every open, still-stopped `parked` or `spend.stopped` ticket with a recorded placement (or an old `claim.done`, on the service host); exclude `host_lost`, closed tickets and tickets with a later unpark or close request.
  Use the newest placement after a move.
  Count a running parked pass only once.
  This changes placement preference only: parked tickets still take no lane, all lane and repo caps stay unchanged, and a backlog cannot prevent an otherwise eligible host from taking work.
  The sweep rule and red-main rule stay as they are.
- Recurring machine faults hold **new, unmarked placement** on a host (t-2982).
  Three distinct tickets parking there within an inclusive 30-minute window for the same `environment` or `pass_failed` fault set the hold.
  Other park reasons do not establish a machine fault.
  Group by reason and the whole `seen` message before its `host:` evidence lines, with whitespace collapsed and ids/numbers stripped as for dispatch stops; job, model, head, worktree and log metadata do not split one fault into separate groups.
  Empty messages do not count.
  These are conservative message-based groups, not semantic diagnosis of differently worded reports.
  - The hold persists beyond the window and across yardd restarts.
    A store projection consumes only new matching events after a saved sequence; its fault windows count each ticket once, and stored holds do not age out.
    A later successful model job (`job.ended` outcome `done`, `approved` or `findings`) on that host, or a role's `unparked` there (`by` present and not `yardd`), clears the hold and the counting window.
    The actual job host, including a host check's host, wins over the ticket's placement.
    A role can clear it by unparking a ticket there after repairing the machine; automatic unparks do not clear it.
    New faults must reach three distinct tickets again.
  - `yard status` lists `host:<name>:placement` with the normalized fault and clearing instructions; the host alert role receives an immediate condition alert, closed when the hold clears.
    The dispatcher refreshes these conditions every tick, even without ready work.
    No GET creates a hold.
  - Avoid a held host only when another eligible host has a free lane, after repo, mark, kind, fit, guards and own-work rules.
    If every eligible host with a free lane is held, use the usual placement preference, including parked pressure.
    A host mark and an existing placement bypass the fault hold; neither lane admission nor caps are changed.
- A host for a label (t-835, D-835-1 and D-835-2): `[repos.<name>] host_for_label = { "area:app" = "mac" }` names a label and a host kind, `mac` or `linux`.
  A host's kind is the `os` its worker's `capacity` reports; a host that runs in process is of yardd's own.
  Nothing in `[hosts.<name>]` sets it, since a config value could be wrong and the worker cannot be.
  - A ticket carrying such a label is placed only on a host of that kind that serves its repo, and waits for a lane there; it never goes to another kind, whose lane check cannot see the failures the rule is for.
    Its lane wait's detail adds "waits for a lane on a mac host (area:app)".
    With no connected host of its kind serving the repo it waits on `host`, its line "waits for a lane on a mac host (area:app): no connected mac host lists <repo>".
    A wait move (section 6b) sends it only to a host of its kind.
  - A ticket carrying none of the labels goes to a host of another kind when one has a free lane, and takes a lane on a named kind only when no other host that would take it has one free.
    That counts only hosts that would take it under parks.md section 3, guards included: a host past a guard has no free lane, and an `only_marked` host never takes an unmarked ticket.
  - Labels naming two kinds hold the ticket on `host`, its line "labels name both mac and linux; remove one", until a role removes one.
    TOML tables have no order to pick from.
    Two labels naming the same kind are that kind.
  - A lane-wait move (parks.md section 3) follows the same rule: a labelled ticket moves only to a host of its kind, and an unlabelled one to a named kind only when no other eligible host has a lane to give.
  - A ticket already placed on a host the rule now bars (the key set, or a label added, after it was placed) is not moved from its worktree: it waits on that host, its line "placed on example-linux, a linux host, but labelled area:app for a mac host; remove the label or mark it for example-linux", until a role fixes the label or marks it.
  - A `host:<name>` mark overrides the rule.
    With the key unset, placement is as above.
  - Config load refuses a kind other than `mac` or `linux`.
    It does not check that a host of the kind serves the repo: at a reload, hosts may not have connected yet.
- Test slots (ci-throughput.md section 5): `[hosts.<name>] test_slots`, default 0, gives a host, in `yardd` or a worker's, a second pool where a split check's `check_test` runs once its `check_build` has passed and freed its build slot.
  A test slot is guarded by the host's CPU ceiling and the repo's `test_mem_gb` and `test_free_gb`, promised against builds as builds are; `test_slot_threads`, set, is its `NEXTEST_TEST_THREADS`.
  A build prefers the build slot its ticket last used when that one is free.
  A worker host splits too (D-874-1): the hand-off runs in the gate on the same host, and yardd asks the worker's runner for it with the `test` call: `awaits` (the check's build passed alone and its tests have not started), `slot_of` (the test slot a running test job holds, also while its rerun or base run runs) and `start` (the slot and threads; the worker starts the test job beside the build's, so the check's files, exit and base stdout then come from the test job's directory, and it watches the check again so its `ended` follows the tests, not the build).
  `test_slots = 0` is no split.
- `admit` counts lanes per host.
  `yard run <ticket>` through `yardd` accepts `--host` naming any connected host.
- `yard status` lists each host: connected or down since when, lanes in use of cap, builds in use of cap, and the build slot kept for a ticket that waited for one, with the ticket and, once its job started, the seconds left (JSON `kept`: `ticket`, `left_secs`; null when none is kept).
- A host whose worker never connected shows `connected: false`, `down_since: null`.
  A host with no `worker_token` shows `connected: true`, `in_process: true`.
- `yard run --host <h>` is refused up front when `<h>` does not list the ticket's repo, naming both.
- A ready ticket whose repo no connected host lists, or a ticket placed on a host no longer in `[hosts]` (it waits as on a down host, and nothing of it runs or stops in `yardd`), appears in `yard status` as `unplaced: [{ticket, repo, why}]`, recomputed each tick even while launching is paused, with one log line per ticket per run of `yardd`, not per tick.

## 6a. A cap on jobs, beside the cap on lanes

The lane cap counted a ticket from its claim until it is parked or done, "whether it is running or waiting on CI".
A lane therefore stands for two things at once: a worktree, which costs disk, and a running model session, which costs memory and a subscription's rate.
They are not used together.
Measured over five days on the busiest host: six or more tickets held its six lanes two thirds of the time, and about three jobs were running on average.
A ticket waiting on CI or between two steps kept a lane from a ticket that had work to run.

A second fault, in the same place.
A ticket that is unparked needs a free lane, and held tickets are tried before ready ones.
A claim lapses when its lease does, so a ticket parked longer than the lease came back as an ordinary ready ticket and waited behind every ticket claimed since.
One waited fifteen hours after its unpark while ten others started.

| Item | Rule |
|---|---|
| The lane cap | Tickets this host holds that are not parked, running or not, less those waiting on GitHub's checks without a lane (below). With them it bounds the tickets at work and the branches moving against one base. It does not bound worktrees: a parked ticket, or one on checks without a lane, keeps its worktree and takes no lane, so disk is held by the free-space floor (repos.md section 5), not by this cap. Its name and its settings stay |
| The job cap | New, per host: model jobs running at once. It bounds memory. A check is not a job here: it takes a build slot, as today. The cap is per registered host, not per machine. The review worker registers as its own host (`worker:review`) and its jobs count under that host's `capacity.jobs`, never under a lane host's. It has no lanes, so nothing fills in for it: with `capacity.jobs` unset the review worker has no job cap, as today; where one machine runs both, as yardd's host does, whoever runs it divides the machine's memory between the two ceilings, and the two ceilings are the only limit on model jobs there. The memory floor (repos.md section 5) holds a lane host's new placements and builds; it does not hold a model job on a lane already held, and the review worker sends gauges too, but yardd ignores its readings. So the job caps are set to what the memory bears at its worst, not to what the floor would catch. A role's activation is not a ticket's job and is not counted either: it runs under its own limits (roles.md), so a full job cap never keeps a role from starting, and a role's session takes no slot from a lane |
| Who sets it | As the lane cap: `[hosts.<name>] jobs`, the worker's `capacity.jobs`, and any role with `yard caps --host <h> --jobs <n>`. The effective cap is the lower of the role's and the host's ceiling, each filled in when it is not given: the ceiling is `capacity.jobs`, else `capacity.lanes` (for a host that runs in process, `[hosts.<name>] jobs`, else its `lanes`); the role's cap is the one set with `yard caps`, else `[hosts.<name>] jobs`, else the effective lane cap. So a host where nobody sets `jobs` runs as it does today |
| A job that finds the cap full | The pass ends as a wait `yardd` set itself (`Wait::Held`, as for a full build slot): no wait condition, no park, no error. The ticket keeps its lane. A host at cap 0 holds its tickets' review-routed jobs (review, behaviour, verify) too, though the review worker's own pool counts them |
| Which waiting ticket gets a free job slot | Effective priority as order.md section 3 gives it: `urgent` first, among urgent tickets a red main's fix first, then the time `urgent` was set; then `normal`, then `low`. Then a ticket marked for the host whose slot it asks (`host:<name>`) before an unmarked one (order.md section 3, A ticket marked for a host goes first there). Then the earliest claim. Milestones and whether a ticket is started do not order job slots: work in flight is finished before work newly claimed. A ticket is waiting for a job slot from the pass that was refused one until it gets a slot, parks, is held, becomes blocked from running a pass, loses its lane or closes. A pass that ends waiting on anything other than a job slot or the build slot needed for that job ends the wait, including a GitHub rate limit; it asks again when it can launch. A build-slot hold keeps the ticket's existing place. A blocked ticket that can still run a pass after pushing its head remains eligible until its pass waits on something else. A pass that ends without asking again ends the wait, and no clock does, so a `wait_secs` of 0 keeps the place until the ticket's next pass. A free slot goes to the first waiting ticket in this order, and a ticket that asks while a waiting ticket ranks ahead of it is refused. A ticket that has not yet asked is not waiting: between two tickets that both ask for the first time, the first to ask gets the slot. `yardd` keeps the waiting set in memory, so after a restart it is empty and the first slots go in the order tickets ask, until each has asked once: one job starts out of order for each slot free at a restart |
| A resumed ticket | This row orders lanes, not job slots: a ticket waiting for a job slot already holds a lane. order.md section 3 gives the order lanes go in, and this row adds its last keys. Within those keys, a ticket that has a placement and is not parked is tried before a ticket not yet placed, whether its claim is live or lapsed; placement does not lift a `low` ticket over an unplaced `normal` one of its milestone. A placed `normal` ticket goes before milestone order, as a started one does; a placed `low` ticket goes first within its milestone rank and effective priority. Among placed tickets the one that has waited longest goes first: the time of its last unpark, or of its placement when it was never parked. An urgent ticket not yet placed still goes ahead of a normal one that is resuming, and while main is red its `fixes_main` ticket goes ahead of every other urgent ticket, placed or not (order.md section 3). Among the other urgent tickets a placed one goes ahead of an unplaced one whose `urgent` was set earlier. After this order, a ticket marked for a host moves ahead of the unmarked tickets of its effective priority directly before it (order.md section 3, A ticket marked for a host goes first there) |
| A `fixes_main` ticket | While its repo's main is red, and only then, it may start a job over a job cap a role set above 0, under the host's ceiling, one per repo; a cap of 0 starts nothing. It may start over the lane cap likewise (order.md section 4). At the ceiling it takes the next job slot that frees, ahead of every other waiter |
| After a restart | `yardd` counts the model jobs its hosts report as running or pending (`register.jobs`, or its own job rows for a host in process) before it admits any, as it does for build slots. A pending job holds its slot until it is reported running, ended or stopped: its supervisor may already be starting. A review worker connected that has sent no `capacity` yet has a job cap of zero until it does, so a job it still runs after a restart is counted before any is admitted |
| A repo's ceiling | `[repos.<name>] lanes` and `builds` stay. A repo gets no job ceiling |
| A sweep | Its rule stays on lanes: a sweep holds its whole repo against other lanes, running or not |
| `yard status` | Each host shows `jobs: <n> of <cap>` beside `lanes: <n> of <cap>`, `waiting: <n>` for the lanes held with no job running (on CI, between steps, or for a job slot), and the tickets on checks without a lane; the JSON keys are `job_slots`, `lanes.waiting` and `lanes.released`, with `lanes.at_merge` for those waiting to merge without one. A host with no job cap (a review worker that gives none) shows `jobs: <n>` with no cap, and `job_slots.cap` is `null` |
| The spend brake and the quota share | Neither reads a cap. The spend brake compares a ticket's cost, summed over its jobs; the quota share sums tokens by kind of session. More lanes changes neither; more jobs spends faster and is what a role watches them for |
| How many lanes a base branch bears | A role reads it from the record, not from a rule: how often a ticket parks `merge_conflict` and how long those parks last, which `GET /api/rounds` gives in the `merge_conflict` row of `parks[]`, set against the tickets merged in the same window. parks.md section 5 gives that row. The cap does not wait for the measure. Lanes are raised while that holds and lowered when it climbs |

What a role does with it: raise a host's lanes to what its base branch bears, with the disk's floor as the stop, and set its jobs to what its memory bears beside its build slots.
Both are `yard caps`, under the worker's ceilings.

What neither cap does.
A subscription's quota and GitHub's hourly request limit belong to an account, and every host draws on the same one.
A cap per host cannot keep two hosts together from draining it; that needs a budget across hosts, which this section does not give.

Rejected: renaming `lanes` to a count of tickets in flight and giving `lanes` the new meaning.
Every config, `yard caps` call and document would change to say what they say now.
Rejected: deriving one cap from the other (in flight as twice the jobs).
The two track different things, disk and memory, and hosts differ in both.
Rejected: a limit on how long a parked ticket keeps its place.
A parked ticket takes no lane; its place costs nothing until it is unparked, and the tickets that resume ahead of new work are never more than the host held.

A red main's fix may take a waiting ticket's lane (ci-throughput.md section 6, order.md section 3): when no host that can run the fix has a lane, the last ticket in order that holds a lane and waits on CI with no job running is parked `evicted` and keeps its claim; it waits only behind the fix, and is unparked when a lane frees on its host or the fix merges or closes.

### A ticket waiting on GitHub's checks

A ticket that waits on GitHub's checks runs nothing on yard's machines, so it gives up its lane (t-1808, D-1808-2).
In one day tickets held lanes for 39 hours that way, with every lane full and both servers at about a quarter of their load.

| Item | Rule |
|---|---|
| Which waits | A ticket with no job running whose wait reason is `ci` or `ci_queued` (section 6b): pending, queued or missing checks, a rerun, a failed run not finished, and checks judged again at the merge. A merge hold or an overlap wait gives the lane up too (below). The merge lock and `github` waits keep their lane. A build-slot wait frees its lane by its own rule (parks.md section 1) |
| The bound | `[hosts.<name>] ci_released`: the most tickets on the host waiting this way without a lane. Default half the lane cap in effect, rounded down; 0 turns it off. Past it a waiting ticket keeps its lane, and one that kept it gives it up only when a later pass of it ends on such a wait with room under the bound. By default a host has at most 1.5 times its lanes in tickets at work. The open pull request limit (order.md section 3) is still computed from lane caps |
| What it keeps | Its claim, worktree and host. It is still held, so claims and drains treat it as before |
| Coming back | A pass that only reads GitHub, the store and local git takes no lane, and no cap, hold or sweep refuses it. Before the pass starts a step, makes a fresh worktree or runs a host check, the ticket counts again at once, over the lane cap, the repo's `lanes` and other repos' holds if need be. No new work starts on the host until the count is back under the cap, so the ticket goes ahead of it. While such a pass runs and has not taken the lane back, new work counts it against the lane cap and other repos' holds, since it may yet go on; `yard status` does not. Job and build caps still apply |
| Going back to waiting | When the pass ends on such a wait again the bound is asked again; so a rerun, which is a step, takes the lane only while its pass runs. When it ends on any other wait the ticket holds its lane |
| A repo's hold | It uses none of its repo's hold (repos.md section 5) while it has no lane. It counts again when it returns, and nothing is stopped for that |
| Sweeps | It still shares its repo with a sweep: neither starts while the other is there |
| Evictions | It is never evicted for a red main's fix, since that frees no lane. A `fixes_main` ticket without a lane still counts as its repo's one fix over the cap |
| The record | Its open wait row, with `holds_lane` false, and nothing else. A pass that only reads leaves the row open; taking the lane back ends it. Releases and returns are counted under the admission lock, so two passes ending together at the bound release one. A `yardd` restart ends the row with the others and opens it again in the new run, so the count is the same after it |

### A ticket held at its merge

A ticket at its merge with a merge hold, or waiting for an overlapping ticket to merge first, has nothing to run, so it gives up its lane (t-2803).
On 28 December one wide change had 18 of 48 lanes tied up this way while ready tickets waited.

| Item | Rule |
|---|---|
| Which waits | A ticket with no job running whose wait reason is `merge` and whose cause is `merge_hold` or `overlap` (conductor-holes.md section 4). The merge lock and `github` waits keep their lane |
| What it keeps | As on checks: its claim, worktree, host, saved work, approvals and place in the merge order. A sweep and an eviction treat it as one on checks without a lane |
| No bound | `ci_released` limits only waits on checks, and these do not count towards it |
| Work not saved | A ticket whose latest save failed keeps its lane, and its wait's `detail` adds `keeps its lane: its work is not saved` |
| Coming back | Each tick, before lanes are counted, a hold that was cleared or an overlap wait that is over turns the row's cause to `hold_over`, still with no lane. The ticket then takes the next free lane on its host as a placed ticket, ahead of every ticket not yet started; a red main's fix and urgent tickets still go first (order.md section 3). A pass made while the wait stands that needs work, such as a rerun or a merge of main, takes the lane back over the cap as one on checks does. A pass under way when the wait ends does not: it stops before the work, and the ticket waits for a free lane. A requested close starts no lane work and proceeds without a free lane whether the hold or overlap still stands, has ended, or is already `hold_over` (t-3348) |
| Merge turn | A ticket without a lane never holds the repo's merge turn: a waiter whose open wait holds no lane is passed over (t-2772) |
| Counted as | Waiting to merge: `yard status` and the console's System page leave it out of the lanes held and out of the tickets on checks without a lane |
| The record | Its open wait row, with `holds_lane` false. A `yardd` restart opens it again in the new run |

Rejected: raising the lane caps.
That admits more building tickets even when none waits on GitHub; this frees a lane only while one does.
It was rejected here before, because a ticket one fix from done would then wait behind new work for a lane.
It does not: it comes back over the cap, and new work waits for it.
More open work can lengthen GitHub's own queue.
If it does, the bound fills, waiting tickets hold lanes again and new starts slow.

## 6b. Why a ticket waited

The problem.
A ticket that could run and does not is held by one limit at a time: a cap, a floor, a build slot, GitHub, the spend brake.
`yardd` works out which one every tick and keeps none of it.
The reason a ticket is not placed lives in memory (`unplaced`), a run that ended in a wait records only the word `wait`, and a condition's row is deleted when it closes.
So nobody can say where a week's waiting went, and a cap is tuned by guess.

The rule: `yardd` records each stretch a ready ticket spent waiting, with the one limit that held it.

New unplaced `lane_cap`, `job_cap` and resulting `outranked` rows name a host only when the ticket must run there: its `host_mark`, or the sole host in `config.host_order()` that passes `serves()`, the repo's kind rule and `mark_bars()`.
Otherwise `host` is null, so `yard waits` charges no one host and System shows the ready count once across all machines.
Placed rows are unchanged.
Old closed rows keep their recorded host: no migration guesses restrictions that were never recorded, and those totals age out of the reporting window.
System counts open `lane_cap` waits by host; `yard status` reports the same count as `hosts[].lane_cap_waiting` and `waiting for a lane` in text.
Its `lanes.waiting` instead reports lanes held without a running job, as in section 6a.

| Piece | Rule |
|---|---|
| Which tickets | An open ticket that is not parked or held (`yard ticket hold`); a ticket with an open blocker has waits once it has a pushed head, since its passes continue up to merge (DECISION-t-1318-1). A blocked ticket without a pushed head is not waiting on a limit; parks.md section 5 reports parks |
| A blocker added while a job runs | The job is read when it ends, on a ticket with no pushed head too: its row is closed, and its result and work are recorded. The pass then waits on the blocker before it starts anything, a next step or a retry. The blockers are read in the transaction that reserves a job: a job reserved before the blocker was added counts as running, and one asked for after it is never reserved. From there the ticket is passed over like any blocked one, with no running job and no stall alert, and once the blocker closes it goes on from that result without running the job again. A parked or held ticket has the same gap, and is left as it is: no pass reads its job until it is unparked or released |
| What a stretch is | A row of `ticket_waits`: `ticket`, `reason`, `host` (null when no host is in question), `cause` (null, or a fixed word or words the reason's row below gives; it holds no measurement), `detail` (null, or the text `yardd` gives today for that refusal, as it stood when the row opened; free memory and the like go here), `holds_lane` (whether the ticket counted against its host's lane cap when the row opened, by the lane-cap rule of contracts.md; a placed ticket that was unparked and waits to get a lane back does not, nor does one on GitHub's checks that gave its lane up, section 6a), `started_at`, `ended_at` (null while open). A ticket has at most one open row, and a ready ticket with no job always has one: `tick` when nothing refused it. A ticket with a model job running has none. A job of any kind that takes a build slot (a check, a build, a fix) and is reserved but still waits for the slot is the "Inside a pass" row below |
| When it is written | Not per tick. Each tick the dispatcher has, for every such ticket with no job, the first refusal it met; when that reason, host, `cause` or `holds_lane` differs from the ticket's open row it closes the row and opens another, in one transaction. So an `outranked` ticket gets a new row each time a different ticket takes the slot. A job starting, a park, a hold, a block of an unstarted ticket or a close ends the open row |
| Between passes | A pass that ends in a wait opens the row with the reason of its `Wait`. Until the time `yardd` set for the retry, the dispatcher leaves that row alone, whatever it would refuse: the ticket is waiting on what the pass met. From the retry time the ticket is judged like any other, so the next pass ends the row, or the dispatcher's refusal (`paused`, say) replaces it |
| Inside a pass | The time any job spends waiting for a build slot is a row too, with reason `build_slot` and the cause in `cause`, opened when `take` first holds it, split when the cause it is held for changes (full, then memory), and closed when it gets the slot or gives up. It is the one row a ticket may have while a pass runs |
| After a restart | `yardd` keeps one row of `yardd_runs` per run: `started_at`, `first_tick_at` (null until the run's first tick), `version` (the running binary's version, written when the run starts; System's `deployed`, console-api.md (System)) and `last_seen_at`, rewritten at each tick and in each transaction that opens or ends a row of `ticket_waits`. A run writes no row of `ticket_waits` before its first tick, but for the rows it opens again at its start (section 6a), which begin at that tick and are reported nowhere until then; ticks start the passes, so every time in a row of a run lies between that run's `first_tick_at` and its `last_seen_at`. On start `yardd` ends every open row at the last run's `last_seen_at` (a run that never ticked has open only those it opened again) and writes the new run's row, in one transaction, so a crash during start leaves either both or neither; the first tick opens new rows |
| Time recorded | A run recorded from its `first_tick_at` to its `last_seen_at`; the run that is answering recorded to now, as its open rows count to now; a run that never ticked recorded nothing. Everything else in a window is not recorded: `yardd` was stopped, was starting, or ran for up to one tick before it stopped. It is reported as not recorded, not as down, and no row lies in it |
| How long rows are kept | `[store] wait_days`, default 90 and at most 90, the longest window `GET /api/rounds` takes; older closed rows are deleted once a day. A read over a longer window says so: it carries `held_from`, the latest of the window's start, the first `started_at` in `yardd_runs` (when recording began) and the time the daily delete last cut at, which the store keeps and which only moves forward. It is not read from the rows or from the setting, so an old open row, an empty table or a `wait_days` raised after rows were deleted does not move it back, and System and `yard waits` print "since <date>" when that is not the window's start |

The reasons are a closed list in code.
A refusal `yardd` gains later gets a name here before it merges.

| Reason | The limit | Today's source |
|---|---|---|
| `lane_cap` | Every lane on the host was taken for the whole tick. `cause` is `placed` for a ticket resuming and `unplaced` for a new one | admission |
| `outranked` | A lane or job slot was free or came free in this tick and went to a ticket ranked above this one. `cause` is that ticket and the key that ranked it (`t-12 priority`), one per key of order.md section 3 and section 6a: `main_fix`, `priority`, `urgent_time`, `placed`, `started`, `waited_longer`, `claimed_earlier` (a job slot, section 6a), `marked` (a ticket marked for the host, order.md section 3), `milestone`, `share` (the winner was behind this one with no lane share, order.md section 3, A share of lanes for some milestones) or `id` | admission |
| `repo_lanes` | The repo is at its lane ceiling | admission |
| `open_prs` | The repo's open ticket pull requests are at its lane count, so no unstarted ticket starts (order.md section 3, Open pull requests limit new starts) | admission |
| `started_limit` | Work in progress is at `started_limit`, or the free places are owed to other repos, so no unstarted ticket starts (order.md section 3, Work in progress limits new starts) | admission |
| `job_cap` | Every job slot on the host was taken for the whole tick (section 6a). `cause` as for `lane_cap` | admission |
| `build_slot` | No build slot: full, the repo's share, a guard, memory or disk: `cause` is `full`, `repo_full`, `guard_disk`, `guard_memory`, `guard_cpu`, `spacing` (a build 30 seconds after the last start on a host that reads its CPU pressure: repos.md section 5), `unread`, `clearing` (the repo's cache is being cleared), `unkept` (the slot's hold could not be stored), `memory`, `disk`, `main_fix` (a red main's fix that fits waits too, and goes first: order.md (The fix of a red main goes first for a build slot)), `urgent` (a fitting urgent ticket's build waits too and goes first), `marked` (a build marked for the host that fits waits too, and goes first: order.md (A ticket marked for a host goes first there)), `queued` (a build that fits and is ahead in the plain order gets the slot: section 6, Slot order), `restoring` (yardd restarted and the host's worker has not registered since: its holds from before the restart are not yet restored, so no slot is given there to a check, a `yard slot run` or a split check's tests, t-922, t-1230), `stopped`, `test_full`, `test_unread`, `test_guard_cpu`, `test_memory`, `test_disk` or `test_other`. These cover the variants of `HeldBack` and guard limits; details are in `detail` | `HeldBack` |
| `memory`, `disk`, `cpu` | The host is past that floor, or its CPU pressure ceiling (repos.md section 5) | placement, admission |
| `host` | No connected host lists the repo, the host is down, or it has sent no reading | placement, admission, `Wait::HostDown` |
| `no_tools` | The host has no tools version yet (section 9) | `Wait::NoTools` |
| `paused` | Launching is paused | admission |
| `sweep` | A sweep ticket holds the repo, or this one is the sweep and lanes are busy | admission |
| `spend` | The spend brake | admission |
| `backoff` | `yardd` is waiting before it retries a failed launch | `not_before` |
| `ci` | Checks are running, or a run is being started again or has not finished failing | `Wait::ChecksPending` when not `ci_queued`; `Rerun`, `FailedRunNotDone`; `Wait::Pr` with no checks reported yet (`NoChecks`) |
| `ci_queued` | A required check is waiting for a runner, as far as `yardd` has sighted it: from its queued sighting, which comes well before the alert's threshold. This design adds no reading of GitHub. A wait is `ci` until the sighting is written, so a queue that clears between two reads is counted as `ci`. It is what `queue_clock` answers today, called and not written again: the wait is `ci_queued` when that function gives the queue a start for it, which leaves out a sighting for an earlier head or step and one from before the event that started this wait. `yardd` records a queued sighting only on `ChecksPending`, and this reason follows it: it is not given for the other two | `Wait::ChecksPending`, with that event |
| `github` | GitHub refused, limited or did not answer a call, or its read of the pull request is stale | `Wait::RateLimited`, `Pr`, `PrNotRead`, `StaleConflict` |
| `main_red` | A merge held while main is red | `Wait::MainRed` |
| `merge` | GitHub refused the merge for another reason. Also `cause` `owner_approval` and `owner_declined`: the owner has not approved it (repo-policy.md section 4; not built) | `Wait::MergeRefused` |
| `merge_lock` | Another ticket holds the repo's merge lock, is recovering its unread merge check, or is ahead for its next turn (contracts.md, the merge step; t-473, t-2573, t-2722). Pass and claim changes keep first-wait order, and a waiter without a lane does not hold the turn (section 6a). `cause` is that ticket, `detail` the repo. With no running job a wait naming another ticket raises no stall alert; the ticket ahead is watched on its own. A wait naming the ticket itself remains subject to stall detection | `Wait::Held` |
| `own_limit` | `yardd`'s own limit on a port | `Wait::Held` |
| `no_model` | No model on the step's list can be used | `Wait::NoModel` |
| `dispatch_stopped` | Dispatch is stopped; `cause` names the kind and `detail` its reasons | `Wait::DispatchStopped` |
| `pass` | Another pass of the ticket is still running | `Wait::PassRunning` |
| `tick` | Nothing refused it: it waits for the dispatcher's next tick | the dispatcher |

`Wait::Held` names a port limit, a build slot hold, a merge held while main is red, a job cap, a repo merge lock, a global or repo pause, or a release-red hold.
It maps to `own_limit`, `build_slot`, `main_red`, `job_cap` (or `outranked`), `merge_lock`, `paused`, or `merge` with cause `release_red`, respectively.

Where it is read:

| Place | What it shows |
|---|---|
| `GET /api/rounds` | `held[]`, over the window: per reason and host, the number of tickets, the total time, the median and 90th percentile stretch, and the most tickets waiting at once. An open row counts to now. Each row also gives `lane_secs`, the part of its total spent by tickets that held a lane while they waited, so a large `ci` or `job_cap` row reads as lanes held with no job. `unseen_secs` is the time not recorded in the window: the window from `held_from` to now, less the time recorded by the rule above, so the totals are not read as all the waiting there was. It sits beside `waits[]` (parks.md section 5), which counts conditions. Field by field: `held[]` rows carry `reason`, `host` (string or null), `tickets` (distinct tickets), `total_secs` and `lane_secs` (ticket-seconds: each stretch's seconds summed over tickets, so two tickets waiting together count twice and the total can pass the window; `lane_secs` is the part of `total_secs` spent by tickets holding a lane), `median_secs` and `p90_secs` (nearest rank, over the stretches), `peak_tickets`; longest `total_secs` first. Each stretch is clipped to the window. Top level: `held_from` (ms) and `unseen_secs` (integer wall-clock seconds from `held_from` to now that no run recorded, not part of any `held[]` total). That ticket adds these rows to console-api.md's `/api/rounds` table with the fixture, since the console check holds the table and the fixture to the server's reply |
| The System tab | A table from `held[]`, "Where waiting went", largest total first, with a last line, "Not recorded", and a link to the parks report beside it, since stopped tickets are not in this table |
| `yard ticket show` and `GET /api/tickets/<id>` | The open row: `waiting: <reason> on <host> since <time>`, and in JSON `waiting: {reason, host, cause, detail, since}` or null. A `paused` row whose pauses are all lifted shows as `tick` (contracts.md). Under it, for `yard ticket show` only (not the API), while the ticket's build-slot wait is active, `build-slot wait since <time>` (JSON `slot_wait_since`, epoch ms, else null): the two times below |
| `yard waits [--days <n>] [--json]` | `held[]` as a table, for a role with no browser. `--days` defaults to 7, as `GET /api/rounds`, and is at most 90. No repo filter: `held[]` has no repo |

Two times, and what each means.
`since` in `waiting` is the start of the open row: this stretch of one reason, host, `cause` or `holds_lane`, so it moves each time one of those changes.
`slot_wait_since` is the start of the ticket's build-slot wait, `slot_waits.since_ms`: it is set when a job's wait for a build slot begins and cleared when the job gets its slot.
A reason change inside one wait (`build_slot`, `lane_cap`, `build_slot`) does not move it, and nor does the slot order's place for the ticket.
It is shown only while that wait is active and the ticket is not parked, held or closed.
Neither time is in `yard waits`, which counts rows; the console and the app do not show `slot_wait_since`.

What a role does with it: a cap or a floor is raised when its reason leads the table and lowered when it never appears.
The numbers also decide whether quota needs a rule of its own: `no_model` and `spend` are the quota's two marks here.

Rejected:
- A record per tick.
  Thirty seconds times every waiting ticket is a table nobody reads, and the stretch is what is asked for.
- Events in `events`.
  A stretch has a start and an end, and summing pairs of events over a week is a query written once per reader.
- Keeping the closed conditions.
  A condition is shared by many tickets and names no cap: it cannot say a ticket waited for a lane.
- Counting parked, held and blocked time here.
  Those are decisions, not limits, and parks.md already reports them.

## 6c. Test threads per job

The problem.
A host's `builds` cap counts yard's own checks.
A builder or fix agent can still run the full `cargo test` from its lane's shell, and nothing counts that.
Rust's test harness starts one thread per core, so one full run of yard's suite holds four or five of the Mac's eleven cores for about ten minutes.
Two such runs beside a capped check put the Mac at load 37, the load behind most test timeouts filed as flakes.

The rule: every model job a worker launches runs with `RUST_TEST_THREADS` set to its host's `test_threads`, so one `cargo test` in a lane uses about that many cores.

| Piece | Rule |
|---|---|
| Where it is set | `worker.toml` `test_threads` for a worker's host, the review worker's included; `[hosts.<name>] test_threads` in `yard.toml` for a host that runs inside `yardd`. Default 4. There is no fleet-wide key: each host is given its own number. A change takes a restart of the worker, or a restart of `yardd` for a host in process |
| 0 | Unset: yard passes nothing, and the job gets what its environment would have given it |
| Which jobs | Every model job: build, fix, questions, review, behaviour review, verify, and the rest. Not a role's activation, which is not a lane's job, and not yard's own check or base run, which start from a cleared environment and keep full parallelism under the build-slot cap |
| An existing value | Yard sets its value last, over the order's environment and the host's own: it is the host's limit, not a default. A value merely present in the worker's or `yardd`'s own environment does not win, since the limit exists to hold on a shared host. An agent that sets the variable on its own command line is out of reach; its brief covers that |
| A `check_env` that names it | The one exception, as for a check (D-383-1, D-446-1): when the repo's `check_env` or the worker's `check_env` names `RUST_TEST_THREADS`, as `RUST_TEST_THREADS=<n>` or as a bare name to inherit, yard does not set its own value for a model job. The entries go with the order (`thread_env`), the repo's then the worker's, and apply as they do for a check: a value sets it, the last one winning; a bare name passes on the runner's own value, and leaves the job's as it is when the runner has none. An activation is not touched either way |
| A Fiber job | Fiber's hub builds every session's environment itself and takes none from the job, but its `start` takes `env`, a list of `NAME=value` pairs it sets in the session's tool environment (aakshintala/fiber#5827, Fiber's `docs/invocation.md`, "A session's environment"). The Fiber driver passes the job's `RUST_TEST_THREADS` there, the value this section gives it, and sends nothing when the job's environment has none (`test_threads` 0, no entry below, nothing inherited). It passes two more the same way: a Fiber job's private `TMPDIR` even when the host has none (harness.md, "One path for every harness"), and `YARD_FIBER_SESSION`, the mark by which a job's end finds what the session started (section 7). The prompt carries no line about it. It also passes the pairs the session's `yard` commands need, never the token's value (harness.md, "One harness refused"). A resumed session skips `start`, and Fiber restores the pairs it started with over a fresh baseline (`docs/invocation.md`, "A session's environment"): `resume` takes no `env`, so a session started before this change keeps none, and a changed `test_threads` or `check_env` reaches only sessions started after it. A hub older than fiber#5827 refuses the `start` as having an unknown argument; the host's Fiber is updated before this yard is deployed |
| Where it is shown | The worker sends its `test_threads` in its `capacity`, and `yard status` prints each host's value beside its ceilings (`test_threads <n>`, or `unknown` for a worker that has not sent it). `yard settings` prints it from the same place once that command exists (settings.md) |

Rejected: 2 threads.
A targeted run barely slows at 4, and a full run still finishes in reasonable time (owner, 2026-12-08).
Rejected: counting an agent's own `cargo test` against the build slots.
Yard does not see a command an agent runs in its shell.

## 6d. A build or fix job tests its own change

Decision P-2795, a light-gate trial (owner, posts 2785 and 2793).

The problem.
The local check does not run the whole test suite, and a CI failure costs a round trip.
So a build or fix job tests its own change before it hands off.

The rule, for every build and fix job in this repo:

1. Before handing off, the job runs the tests for the code it changed (`cargo test <module path or test name>` from `yard/`), and adds or updates tests for any behaviour it adds or changes.
2. In its handoff the job answers two questions: "What changes did you make?"
   and "How do you know it works?"
   The second names each test command it ran and that command's result.
3. A review reads that answer against the diff.
   Missing tests for changed behaviour, or a claim that no command backs, is a finding.
