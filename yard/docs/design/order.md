# The order tickets start in

Status: proposal, 2026-12-03.

## 1. The problem

The dispatcher orders work by priority and milestone, while letting a fix of red main start ahead of other tickets.

## 2. A ticket has a priority

`priority` is one of `urgent`, `normal` and `low`.
A new ticket is `normal`.

| Level | Means |
|---|---|
| `urgent` | It starts before any ticket that is not urgent. For work other tickets are failing on now: a check that fails for a cause outside the diff, a broken reviewer or gate |
| `normal` | The default |
| `low` | For work agreed to be later; within a milestone it follows `normal`, but it can precede `normal` work in a later milestone (section 3) |

Setting it:

| Who | May set |
|---|---|
| The owner | Sets any level in the console; `urgent` needs a reason. A level recorded as the owner's is changed only by the owner: a role's change is refused, naming who set it |
| Any role | Any level on any ticket, with `--why` required for `urgent` |
| A lane | Nothing |

`yard ticket new --priority <level> [--why <line>]` and `yard ticket priority <ticket> <level> --by <role> [--why <line>]`.
Each change appends `ticket.priority` {`level`, `by`, `why`}.
`why` is one line of at most 200 bytes: a longer `why`, or one of more than one line, is refused.
A lane token is refused for any level; before enforcement is on, a `--by` naming a lane is refused.

`yard ticket ready` and `yard ticket show` print the priority, the effective priority, who set it and why, and the ticket it inherits from.

## 3. The order

The dispatcher takes the ready tickets of each repo in this order:

1. While a repo's main is red, a ticket marked as its fix (section 4) first, before every other ticket, urgent ones included; two marked tickets come in the order each mark was set.
   This is a plain rule with no setting (DECISION-t-863-1; it replaces the `main_fix_first` key t-658 proposed).
2. Effective priority `urgent`.
   Among `urgent` tickets, the time `urgent` was set, earliest first.
   A ticket that inherits `urgent` takes the time of the ticket it inherits from, the earliest when there are several.
   So two tickets marked one after the other start in the order they were marked, whatever their ids, and whatever their milestones.
3. Started before unstarted.
   A ticket is started once its build has finished: it has a `build.done` event.
   A started ticket of effective priority `urgent` or `normal` goes before an unstarted one.
4. Effective milestone: the rank of the ticket's milestone in the store's `milestones` table, per repo (console-api.md (Milestones); `yard milestone rank`, `yard milestone list`).
   A ticket with no milestone comes after every ranked one.
   `yard ticket new --milestone <name>` names the milestone in the same write that files the ticket: a name the repo has (a milestone of its `milestones` table, finished or not) is set; any other is refused, filing nothing, and the error lists the repo's unfinished milestones.
   Filed without `--milestone` in a repo that has milestones, the ticket is still filed, and the command's output adds a line saying it has no milestone, sorts after every ranked ticket, and that `yard ticket milestone <t> <name>` sets one; `--json` carries the same fact as `milestone_missing: true`.
   A repo with no milestones prints no such line.
   A milestone a ticket names for the first time is ranked last.
   A new rank applies at the next tick and stops no running ticket.
5. Effective priority `normal`, then `low`.
6. Id, lowest first.

A started `normal` ticket therefore goes before an unstarted ticket of the same priority in an earlier milestone.
Priority and urgency still beat it.
Within the started and the unstarted, milestone order holds.

A started `low` ticket does not lead: it sorts by milestone, and within its milestone after every `normal` ticket, started or not, so a started `low` ticket never goes before an unstarted `normal` one of its own milestone.
A started `normal` ticket goes before every unstarted ticket that is not `urgent`, a `low` one of an earlier milestone included.
Were it held back by a `low` ticket of an earlier milestone, the order would loop: started `normal` of v2 before unstarted `normal` of v1, that before `low` of v1, that before the started one.

`yard ticket ready` shows `started` on the rows of started tickets.

`[repos."<owner>/<name>"] milestones` is read once, to seed the `milestones` table, and not read after that.
A name listed twice loads.
`yard doctor` says the key is no longer read.

No label orders anything.
A lane given to a ticket that waits for one (worker.md section 6a) goes in this order too: a `low` ticket in an earlier milestone takes a lane before a `normal` one in a later, except that a `normal` ticket that is started or placed and not parked goes before the milestone, as a started one does in the ready list.

The effective priority of a ticket is the highest of its own and that of every open ticket it blocks, through any number of edges.
The effective milestone is the earliest-ranked in the same set.
Both are computed when the ready list is read from one store snapshot and stored nowhere, so closing the urgent ticket, or removing the edge, lowers its blockers at the next tick, and adding the edge again raises them.
Filing a dependent during the read cannot add an edge without its ticket.

Example: t-59 (normal) is ready.
t-132 (urgent) waits on t-140 (normal), which is ready.
The ready list is t-140, then t-59, because t-140 blocks an urgent ticket.
When t-140 closes, t-132 is ready and is first.
Had the edge been removed, or t-132 closed, while t-140 was still waiting, t-140 would be `normal` again and sort after t-59.

`yard ticket ready` prints the list in this order, with each ticket's effective priority, and the ticket it inherits from when that differs from its own.

What the order does not touch:

- A running ticket is never stopped or held for another.
  Once a ticket holds a claim it keeps its lane (but while it waits for a build slot, at its merge on a merge hold or an overlapping ticket (worker.md section 6a), or on GitHub's checks, next), its place at a build slot, its model entries and its turn to merge, whatever starts after it.
- A ticket whose job ended because it could get no build slot gives up its lane until a slot is its to use (parks.md section 1).
  An `urgent` one, or one with an active slot wait at least two hours old, then goes on over the cap if need be (section 4).
  A red main's fix goes first, then urgent work, then eligible long waiters by their first unserved slot ask; the build-slot order itself is unchanged.
- A ticket waiting on GitHub's checks with no job running gives up its lane, up to the host's `ci_released` (worker.md section 6a), so new work can start meanwhile.
  When its checks end it goes on at once, over the cap if need be, and no new work starts on the host until the lanes in use are back under the cap: it is ahead of every ready ticket.
- One exception, for a ticket that is not running (ci-throughput.md section 6).
  When a red main's fix cannot start because no host that can run it has a free lane, yardd parks one ticket on such a host with reason `evicted` to free a lane: a ticket in `wait_ci` with no job running that holds a lane, the last of them in this order, never another `fixes_main` ticket.
  It keeps its claim, takes no lane while parked, and is unparked when a lane frees on that host or when the fix merges or closes.
  The park records `ticket.evicted` {`by`, `for`}.
  A running ticket is never evicted.
- Pause holds every ticket.
  A red main holds the merges of its repo, but the one of section 4, unless the repo sets `red_main_holds_merges = false`; it holds no start.
- A hold (move.md section 3) keeps a ticket off the ready list.
  A blocker keeps a ticket without a pushed head off it, unless it has an unread non-helper job: that ticket is admitted to collect the job, not to start another.
  A ticket with a pushed head continues its passes; its merge waits until every blocker closes (DECISION-t-1318-1).
  After a ticket reopens, only a head pushed or adopted in the current run counts.
  Priority orders the list; it puts nothing on it.
- Placement.
  A ticket still starts only on a connected host that serves its repo and has a free lane (worker.md section 6).
  The first ticket in order that can be placed on a host with a free lane takes it; a ticket that cannot be placed does not keep those behind it from starting.
- Model quota, CI runners and merges are not ordered by priority.
  Build slots go first to a red main's fix, then effective-urgent tickets, then merge checks and then other builds (worker.md section 6, Slot order).
  Among equals they go by first wait; a started ticket's build has no rank there, so the started rule is for job slots only.

There is no ageing: a `low` ticket, or a `normal` one with no milestone, can wait as long as work ahead of it keeps arriving.

### Sharing free lanes between repos

Milestone ranks compare tickets only within their own repo.
For tickets that are not a red main's fix, urgent, leading as started or placed, or marked for a host, the dispatcher takes the next ticket from the repo using the fewest lanes across all hosts.
The count uses the lane cap's definition, including lanes admitted earlier in this tick; a ticket refused a lane is passed over without adding to the count.
On a tie the repo whose next ticket has the lowest id goes first.
The repo's own milestone and priority order, including its milestone share, chooses its ticket.
Protected tickets keep their existing places, and reserved lanes still apply at admission.
A running ticket is never displaced.
With only one repo, its order is unchanged.

The count is across hosts rather than per host because an unplaced ticket has no host until admission.
It balances overall lane use without predicting a placement; a ticket that cannot run on a host does not hold its lane empty.
`yard ticket ready` remains a host-independent per-repo ordering, not a promise of cross-repo admission order.

### A ticket marked for a host goes first there

A host that takes unmarked work (`only_marked = false`) serves its marked tickets first (DECISION-1102-1, t-1102).
A ticket marked `host:<name>` can run nowhere else, while unmarked work can.

- When host H gives its next lane, job slot or build slot (host checks included), a ticket marked for H goes before every unmarked ticket of its effective priority.
  It does not go before a higher priority, a red main's fix or an `urgent` ticket: those may be what the marked work waits on.
  In the lane order it moves ahead of every unmarked ticket of its level that sorts before it, whatever their milestone, started or placed state and whatever tickets of other levels or marked for other hosts lie between; a fix and an urgent ticket keep their place.
  A host check is ordered like any build: an unmarked check waits for a marked build of its level or below too, and an unmarked check's kept slot does not hold a marked build back.
- No slot is kept free for marked work.
  While a marked ticket waits for a slot on H that it fits, H starts no new unmarked work of its level or below needing that kind of slot, so the next one that frees goes to the marked ticket.
  Running work is never stopped.
- With no marked ticket waiting, unmarked work fills H as before.
- A ticket passed over for this waits `outranked` with key `marked` for a lane or job slot, and a build waits `build_slot` with cause `marked` (worker.md section 6b).

### Ordinary work on a host with work of its own

On a host named by any repo's `host_checks`, or whose kind any repo's `host_for_label` names, an ordinary ticket is one neither marked for that host nor labelled for its kind.
While the host has work of its own of at least the ordinary ticket's effective priority, do not place the ordinary ticket there or move it there after a lane, job or build-slot wait.
An effective-urgent ticket and a red main's fix are exempt.
A ticket already placed there moves off before its next job or check once that work waits (parks.md section 3, Moved for a host's own work).

Work of its own means a ticket marked or labelled for it that is ready, waiting for a lane, job slot or build slot there, or running a job or check there; or a host check running there or waiting for a build slot there.
A parked, held, blocked, CI-waiting or merge-waiting ticket does not count.
A ticket kept off the host with no other host free says so in its wait detail.
With no such work, ordinary tickets use its lanes and build slots as before; no build slot is kept empty by this rule.
Other hosts are unchanged.

### A share of lanes for some milestones

Milestone rank alone would leave every other milestone waiting while the top ones have ready tickets.
So a repo can name a set of milestones and a share of its lanes for them, and neither side can stop the other.
Two operating settings, changed with `yard set` by the role that owns the repo (or admin or the owner) and read at the next tick, with no release or restart (settings.md): `repos.<name>.share_milestones`, the names (for yard, `app` and `upkeep`), and `repos.<name>.share_percent`, 0 to 90 (for yard, 25).
With no name, or 0, the order is as above.

- The lanes a repo's tickets hold are counted as the lane cap counts them (so a ticket on checks without a lane is not), over every host, plus those let in earlier in the same tick.
  Every ticket counts, urgent and started ones too.
- It is the set's turn while set lanes x 100 is less than the percentage x the repo's lanes.
  With no lane held it is not.
- The share orders only tickets that are no red main's fix, not `urgent`, and not leading as started.
  A ticket marked for a host keeps its place too.
- On the set's turn its tickets go first, then the others; else the others first, then the set.
  Inside the set, bugs go before other tickets, then the order above.
  A ticket's milestone is its effective one; a ticket with none is one of the others.
- The turn is worked out again after each ticket let in.
  A ticket refused a lane is passed over as ever, so no lane stands empty for the share, and no running ticket is stopped.
- The share swaps tickets only within their own repo; the cross-repo lane rule chooses the repo.
- A ticket passed over for one the share put ahead of it waits as `outranked` by `share` (worker.md section 6b).

`yard ticket ready` lists this order by the same function the dispatcher uses: from the lanes held now, each ticket listed takes a lane and none ends, and the turn is worked out each time, so at 25% about one set ticket in four is near the top.
Active two-hour build-slot waiters keep their promoted places ahead of newer ordinary work and cannot be moved by a milestone share.
It reads no hosts: a ticket no free host can take is passed over when the time comes.
With `yardd` down, `yard --direct ticket ready` counts lanes from the claims in the store, as `yardd` does when it starts, and uses the persisted active wait's age.
`yard milestone list` shows, for each repo with a share, the names, the percentage, the lanes the set and the repo hold, and any name that is no milestone of the repo.

### Open pull requests limit new starts

No unstarted ticket of a repo starts while the repo's open ticket pull requests number at least its effective limit.
The limit is the lower of its optional `open_pr_limit` and its lane count; unset, it is the lane count.
The setting must be at least 1 and a live change takes effect at the next tick.
Lowering it below the current count stops nothing running; new starts wait until the count falls below the limit.
The lane count is the sum of the lane caps of the connected hosts that serve the repo, read at each tick, so a drained, disconnected or cut host lowers it at once.
An open ticket pull request is an open pull request of an open ticket of the repo, from yard's own record of the ticket's PR; a pull request no ticket owns (a docs PR, one opened by hand) does not count.
A pull request yard has seen closed without merging (the ticket's latest park or unpark is a `pr_closed` park) does not count until an unpark says it was reopened.
Yardd also refreshes the GitHub state at startup and once a minute; a PR reported closed does not count, and a reopened one counts again (pipeline.md, "The watch").

A parked ticket gives up its lane and keeps its pull request open, so the lane caps alone do not bound open pull requests.
This limit does.
It counts the pull request of a ticket on GitHub's checks without a lane too, and it is capped by the lane count: `ci_released` does not raise it.
So a lane given up on GitHub's checks goes to an unstarted ticket only while the repo's open pull requests number fewer than its effective limit; at that number it goes to a started ticket or another repo's.

- Started tickets are not held: they already have their pull request, and finishing them is what lowers the count.
- While its repo's main is red, a ticket marked `fixes_main` (section 4) is not held.
  A red release run does not make main red: it lifts no limit (section 4 lets it past a lane cap only).
- A held ticket waits with `open_prs` (worker.md section 6b), its `detail` the count and the limit.
  It keeps its place in the order.
- `yard status` shows `open PRs: <n> of <limit>` for each repo.

### Work in progress limits new starts

The open pull request limit does not see a ticket that is being written or checked and has no pull request yet.
The optional `started_limit` (settings.md), one for the whole of yard and not per repo, bounds all of them: the most tickets in progress at once.
It is at least 1; unset, there is no limit.
A live change takes effect at the next tick.

A ticket is in progress when it is open, its first job has started, and it has not merged or closed, on any host, with or without a lane or a pull request.
A parked ticket is not; one that comes back counts again at once.
No unstarted ticket starts while the count is at or over the limit.
A ticket let into a pass counts from that moment, so free lanes in one tick never pass the limit; if its pass ends with no job started, its place is free again.
Which ticket starts next follows the order and the milestone shares above, and a start must pass the open pull request limit too.

Each repo has a minimum: what the hosts' lane reserves for it add up to (`[hosts.<name>] reserve`, or `yard caps --reserve`).
While a repo has a ticket ready to start and is in fewer places than its minimum, another repo's unstarted ticket does not take the places it is still owed.
With nothing ready, its places are free.
Two points keep this simple:

- When the free places are too few for every repo under its minimum, they go to the repo furthest below its own: a repo is kept off them only by what another ready repo is short beyond its own shortfall (a repo at or over its minimum is short nothing).
  Repos equally short take them in the order.
  So the repo furthest below is never held this way, and minimums that add up to more than the limit stall nothing.
- Which repos have a ticket ready is read once a tick, so a repo whose last ready ticket has just started keeps its owed places until the next tick.

- Started tickets are never held, and lowering the limit stops nothing running.
- An effective-`urgent` ticket, and a `fixes_main` ticket while its repo's main is red, start anyway, and count.
  A red release run lifts no limit.
- A held ticket keeps its place in the order and waits with `started_limit` (worker.md section 6b), its `detail` the count, the limit and any places owed to other repos.
- `yard status` shows one total and the limit, with the count per repo.

## 4. The ticket that fixes a red main

`yard ticket new --fixes-main` and `yard ticket fixes-main <ticket> [--clear] --by <role>` mark a ticket as the fix for its repo's red main.
Any role or the owner may set it, with `--why` required; a lane may not.

- While its repo's main is red, a marked ticket merges in spite of the hold.
  Its own checks and reviews must pass as for any ticket.
- Its effective priority is `urgent` while main is red, and it sorts ahead of every other urgent ticket (section 3): nothing else can merge until it does.
  It may start over a host's lane cap (below).
  It takes no lane from a running ticket (section 3).
- While main is green the mark adds nothing: the ticket has its own level and whatever it inherits by section 3.
  The mark is cleared when the ticket closes.
- The mark exempts that ticket's merge only: tickets blocking it gain the priority of section 3 and their merges stay held with the rest of the repo.
  A fix that needs another ticket merged first marks both.
- Pause still holds it.
- Two marked tickets of a repo merge in the order they were marked: while an earlier-marked ticket is open, the later one's merge is held with the rest.

Each use appends `ticket.fixes_main` {`by`, `set`, `why`}.
A merge made under the mark appends `main.hold_passed` {`ticket`, `step`, `cause`, `by`, `why`}, which the ticket's Activity shows as "<ticket> merged while main is red, as its fix (marked by <role>: <why>)"; no post is sent (console-api.md, What `yardd` posts; t-697).
One is recorded per mark, never a second for the same mark.
The red-main thread is not written by anything yet (console-api.md); when it is, this line belongs in it.

### Which run decides main

For a verdict or local-test comparison, each read still lists main's commits, so a new head is seen immediately.
Run lists are shared in memory per repo and commit for 60 seconds, including the decided commit and unfinished or empty lists.
An older commit whose push runs all finished and include a cancellation is kept for ten minutes; after that it is listed again, so a rerun started on GitHub is seen.
A rerun yard asks for invalidates its commit immediately.
Failed reads are not cached.
The merge verdict uses the same reading, so its decided commit's run list is at most one minute old.

Main's state is read on the head of the base branch: its checks once every push workflow run on that commit has finished.
While one is queued, waiting or running, main is pending and keeps what it had, as with a check still running (repos.md section 4).
Under yard's own light-gate trial a push to main waits for the run before it, and its jobs, and so their checks, do not exist until then; the head lists only the other workflows' checks, which may all have passed.
So main's state is decided by the push run of the head commit once it has run, and not by checks of a workflow that finished while the run of the suite waited (t-717).
A red read holds merges, so the head stays the same until a fix lands, and the run on it decides.

With `red_main_holds_merges = false` merges go on, so a new commit often arrives before the head's runs finish and main seldom reads red.
There a local check's comparison, its wait, and the "main's known failing tests" list read instead the newest finished, non-cancelled push run of each workflow, as the outside-main alert below does, counting the failed checks in `main_checks`.
A newer unfinished run changes nothing.
The conductor uses what the dispatcher last read and asks GitHub for nothing more; until a first read, the head decides.
The wait is for the tests the local check failed: it ends when the newest finished runs' logs fail none of them, whatever the head's runs are doing and whatever else main fails.
If those logs already named other tests when the wait began, the wait instead holds until a newer finished result arrives, main's tip changes, or main turns green; an unchanged result cannot release the same head back into the same failing check (t-2935).
A check that failed them when the wait began, and now fails with no test named, keeps the wait.
A finished run's failed logs are read once.
The colour of main, its alerts and the merge hold are read from the head as above (t-2532).

Outside `main_checks`, the separate daily alert reads the newest finished push run for each workflow on the base branch among the most recent 10 pages, even behind a waiting head.
Page 1 is read each minute; older pages, up to page 10 and stopping at a short page, are read at yardd's start and once an hour.
Between those scans the newest finished run per workflow stays in memory; its failed checks are kept by run id and attempt, so a new completed attempt is read again.
Cancelled runs give no result and are skipped; the alert names its commit and run.
Failures with no known Actions run are also read on the head once no push run there is unfinished, including a head with no Actions runs; these alerts name the commit without a run.
Each repo's main is read at most once a minute, measured from the start of the previous read: one head, then its push runs, then its checks, shared by colour, failure details and alerts.
Each read runs on its own thread.
The dispatcher starts first reads together and waits for them before launching or merging; a failed first read leaves the previous colour and lets the tick proceed.
Later ticks take completed answers without waiting and use the last colour while a read is in flight.
A merge already running beside a read can therefore see a colour older by up to that read's duration, in addition to the interval between reads.
A read that runs longer than a minute delays only that repo's next read.
A removed repo's answer is dropped; a changed base branch discards the old answer and starts a new read.
Shutdown does not wait for reads.
The outside-main read does not decide main's colour or hold merges (repos.md section 4).
It reads push runs only, so a failed timed run, such as yard's `yard-macos`, reaches the role by the repo's `alert_workflows` instead (below, t-2337).

### Steady GitHub request budget (t-2080)

This is a code-based forecast, not an after-deploy measurement.
The ticket's busy hour had two polled repos and 17 open PRs.
For those same repos and PRs, with completed, unchanged CI and warm in-memory caches:

| Cut | Requests saved per hour against the ticket's counts |
|---|---|
| PR refresh | 17 × 60 × 3 = 3,060 PR/check/status reads become 2 × 60 = 120 list reads: **2,940 saved**, before job/run lookups. A missing PR still costs its state read; a full list costs another page |
| Immutable job metadata | The 2,304 job lookups become at most one per distinct successful job id not already cached; **2,304 minus cache misses saved**. The PR list also removes many of these lookups; they are credited here only, not twice. Errors and 404s still cost requests |
| Finished-run history | 2 × 60 × 10 = 1,200 pages become 2 × (60 + 9) = 138: **1,062 saved**. Selected run failures cost check/status reads once per new run/attempt, not every minute |
| Shared main snapshot | About 420 head reads become 120 (**300 saved**); about 370 check/status pairs become 120 (**500 saved**, including selected-run reuse above). The roughly 255 head-push-run pages left after history become 120 (**135 saved**). Total **935 saved**, with no change to colour rules |

The four cuts leave 120 PR-list + 120 head + 120 head-push-run + 240 head-check/status + 138 history requests = **738/hour**.
Retaining even the busy hour's remaining 107 pull + 107 check + 107 status reads and its 396 other-route reads gives 1,455, plus an assumed four agents token renewals per calm hour = **1,459**, 28 below 1,487.
This assumes no new jobs, reruns, restarts, missing PRs or extra list pages in that hour, and no unfinished Actions jobs needing live run-conclusion reads.
The busy hour's 765 such run reads and 131 token creations are not a calm baseline; unfinished run conclusions deliberately remain live.
Each additional comparable repo adds about 369/hour before its other traffic; this is not a claim that an arbitrary number of repos stays under one allowance.
Yard/chief must check the live calm hour after deployment; the lane does not read allowance counts.

The t-2396 follow-up found that forecast omitted per-ticket verdict reads of main's run lists.
For the local two-PR fixture with two cancelled newer commits, the newest commit's list was requested five times before and once after the change.
If that exact workload repeats once per minute with one page per list, this one commit saves 240 list requests per hour; an older cancelled commit, once warm, is listed six rather than 60 times per hour.
This is not a production-hour measurement: caller-level counts, the number of waiting PRs, pagination and the distribution of cancelled commits are unknown.
The merge and main-colour reads still need current checks, statuses and unfinished-run conclusions; those routes save zero from this change.
The verdict still lists each PR head's runs and main's commit history, and those requests are not included in the saving.
A calm-hour total and the amount above or below 1,487 remain unmeasured until a role reads `yard status` after deployment.

GitHub requests keep the part of yard that asked when a caller is named (t-2855); requests with no named caller remain unnamed.
The context follows nested requests and retries across routes, including token acquisition.
A bare name such as `fetch_pr` is an adapter operation; `module::function` names the higher-level caller.
`yard status` retains route counts and shows last-hour callers and tickets across apps and routes, with non-304 answers, 304s and unanswered requests separately.
Non-304 answers are a conservative proxy for charges, not a reconstruction of the allowance.
Token handouts are excluded.
Roles can inspect the safe `github_call_log` view with `yard query --schema` and `yard query "SELECT * FROM github_call_log ORDER BY at DESC LIMIT 100"`.
The view exposes request metadata and route templates, never tokens or bodies; it excludes token handout rows and denies direct reads of the underlying table.

A role runs `gh` as `yard gh --repo <owner/name> -- <gh args>`.
It starts `gh` with `GH_DEBUG=1`, whatever the session set: that trace names each request's URL and prints no header or body.
Yard drops the trace's three kinds of line from stderr, passes every other line on as it comes, and reports the path of each request to `api.github.com`, without its query, as its line is read, while `gh` still runs.
Requests to other hosts are neither reported nor shown.
An error message of `gh`'s own that copies a `* Request to` line could add one row; it exposes nothing.
A row's method is `gh` and it has no status, rate figures or ticket.
Its caller is `gh <actor> A-<activation>` (no `A-` for a session that is no activation), its route keeps only known path words (`{x}` for the rest), and its allowance comes from the path: `/graphql`, `/search/...`, none for `/rate_limit`, else core.
`yard status` counts it as a non-304 response, not as unanswered.
A report that fails leaves `gh`'s result alone, and that run reports no later request, so a `yardd` that does not answer costs one wait.
A `gh` run another way leaves no row; a `yard gh` killed part way keeps the rows already reported.
`yardd` stamps a row when the report arrives, which is about when `gh` sends the request.

`yard status` gives, for each app and owner account's core reset window that is open or ended within the hour, the allowance no row accounts for: the fall from the highest to the lowest `remaining` among its rows, less the non-304 rows after the highest.
Only yard's own rows carry `remaining`.
A row with no figure (a `gh` row, no answer, or no rate headers) may have been charged, so one between a window's first and last rows lowers its count; where two of an account's counters overlap it lowers both, so the count is a floor.
Windows with different reset times are never added or compared.
It cannot see use before a window's first row or after its last.
Accounts are told apart, so two that reset at the same second do not mix; a row with no account counts for none.
A role reads a session's requests with:

```sql
SELECT at, caller, method, route, status, remaining, rate_reset
FROM github_call_log WHERE caller LIKE 'gh %' ORDER BY at DESC LIMIT 100;
```

A pass that waits on checks reads its pull request once: what keeps the `ci:<repo>` conditions reuses the pass's own read, where it read the pull request and its checks a second time.
Every pass still reads before it decides a merge, so a waiting ticket is still read once every `wait_secs`.

The pass was found to be the largest caller on 28 December, from one hour of the records of every ticket and commitment, those that closed or merged in that hour included, since the running yard named no caller yet.
`yard status` counted 1,811 such reads.
The once-a-minute refresh reads again only a pull request recorded as closed on an open ticket, and no ticket had one in the hour.
The waits for CI to end that were open at any time in the hour add up to about 200 reads.
Opening, merging and merging main happened some tens of times.
The rest, about 1,500, are the conductor's passes.
This is worked out from the records, not counted per caller.

### Conditional REST reads (t-2799)

Repeated REST GETs still reach GitHub on every read, including the reads before a merge.
A process-shared cache sends the previous 200 answer's ETag as `If-None-Match`; a 304 returns its saved body and last-page link metadata.
The call log keeps the wire status (304) and that response's allowance headers.
The key is the token plus the full URL and query.
Renewal or dropping a token also drops its answers; the token's 50-minute life is unchanged.

The LRU holds at most 16 MiB of answer bodies, validators, keys and entry accounting, small against yardd's memory limit; an oversized answer is not kept.
The limit is 16 MiB because one repo's page of 100 runs is about 1.3 MB: at 2 MiB, two repos' run pages evicted each other every minute, so no answer survived to its next read.
Only 200s with ETags qualify.
Writes, GraphQL, tokens, job logs and artifacts are not conditional.
Answers containing null `mergeable` are not kept: it is UNVERIFIED whether GitHub changes their ETag when its background calculation finishes.
A 304 without a saved answer fails rather than exposing an empty answer.
There is no time-based reuse.
The saved-request forecasts above are distinct from the charged-read saving here, which is unmeasured until deployment.

After deployment, this read-only query counts hourly conditional confirmations, charged installation REST reads (non-304 responses), and requests without an answer separately.
Non-304 counts are a conservative proxy for charges, not a reconstruction of GitHub's allowance accounting:

```sql
SELECT (at / 3600000) * 3600000 AS hour_ms,
       sum(status = 304) AS unchanged_304,
       sum(status IS NOT NULL AND status <> 304) AS charged_reads,
       sum(status IS NULL) AS no_answer
FROM github_call_log
WHERE at >= (unixepoch('now') - 86400) * 1000
  AND method = 'GET' AND installation_token = 1
GROUP BY hour_ms ORDER BY hour_ms;
```

### Whether a red main holds merges

`[repos."<owner>/<name>"] red_main_holds_merges` is a bool, default `true`.
With `true`, a red main holds every merge of its repo but a `fixes_main` ticket's.

With `false`, main is still red by `main_checks` (repos.md section 4), and everything else a red main does is unchanged:

- the `main:<repo>` alert;
- the `main_red` wait, and the fix job's brief naming main's red commit;
- a fix for red main going first in the ready order (section 3).

Only the merge hold is off, and the local check reads main by its finished runs ("Which run decides main").
A ticket whose head is green merges while main is red.
This serves a repo that fixes main forward: it keeps the `main_red` wait, so no ticket spends a fix round on main's own break, and holds no merge.

`release_hold` is separate: a repo can hold merges on a red release run and not on a red main.

It is a file key, so it changes with `yard config reload` and no release (settings.md).
`yard status` shows a red main as `red, merges not held` when the key is `false`.

yard's own repo sets `ci_verdict` and `red_main_holds_merges = false` (ci-throughput.md section 1): its PRs' CI is yardd's `yard/ci` verdict, which forgives a test only when main fails it now, so a red main holds no merge there, and the `main_red` wait of a pushed head does not apply to it.
The wait of a failed local check does, read from main's finished runs.
Main is still red by `main_checks`, with its alert and its fix first in the order.

### Work goes on while main is red

A red main holds merges and nothing else.
Tickets start, build, are reviewed and run their checks as on any day; a ticket that reaches its merge waits there, and merges when main is green again.
With `red_main_holds_merges = false` it merges when its own head is green.

`yard status` and the console say that main is red and merges are held, not that work is held.
With `red_main_holds_merges = false` both say only that main is red.
The `yardd` alert headline is `Wait main:<repo>: main is red` in either case.

Two things keep a broken main from costing those tickets fix rounds that are not theirs:

- A pushed head whose failed checks all fail, by name, on main's newest red commit is not sent to a fix round and gets no `ci_failed` park.
  The comparison is with what fails on main now, not with the run that first turned it red: a second break joins the set.
  Main's failed checks here are those in the repo's `main_checks` (repos.md section 4).
  A check outside them does not make main red, so main would never turn green for it and the wait would not end: a head that fails only such a check, even one that also fails on main, gets its normal fix round, and the failure on main stays the alert repos.md gives.
  The ticket waits with `main_red` in `waiting`, and when main is green the conductor merges main into the branch as it does before a merge, and the checks run again.
  A failed check that passes on main goes to a fix round.
- Main counts as red for this wait while GitHub reports it pending if a check of `main_checks` has already failed on it, as the dispatcher's hold does through a pending read; a ticket that waits with `main_red` goes on only when main reads green, not when it reads pending.
  It holds `main:<repo>` while it waits and lets go the pass it stops waiting on main, even while main stays red.
- A local check that fails while main is red goes to a fix job, and that job's brief names main's red commit and its failing checks.
  A job that finds the failure is main's ends `STATUS: BLOCKED main_red: <what fails>`; the ticket then waits with `main_red`, the round is not counted, and the check runs again after main is green and merged in.

A local check whose failed tests all fail on the base too, while main is red, is main's failure by the same reasoning: the ticket waits with `main_red` with no fix job and no park, and the check runs again after main is green and merged in.
A job's retry (its first run never reached a model) is judged as the first run is: a retry that ends `BLOCKED main_red` waits too.
A repair adopted while running that ends `BLOCKED main_red` records `check.main_red` and waits whatever main reads now: its brief came from the earlier pass.
A repair started in this pass without being told main is red still parks as `job_failed` when main is not red.

A later change (t-2675) cuts the ticket passes' own reads; its saving is not measured.
A job's brief asks GitHub for main's state and the ticket's PR only when the job is about to start, once for that job, so a pass that waits for a job slot or a build slot, or adopts a running job, reads nothing for a brief.
Passes that need main's state share one reading per repo and base branch for up to 60 s (contracts.md, Adapters); the merge step still reads fresh.

#### Main's known failing tests

The brief of every job that runs the tests (build, diagnose, fix, and the repairs of a failed check and of a conflicting merge) names main's failing tests, each by exact name with the ticket that owns it.
They are read when a job is about to start, once for that job, never by a pass that starts none; main's state in them is a reading at most 60 s old, shared between passes (t-2675).
They come from two records:

- each test an open `Host fails test: <name>` ticket of the repo names (the base run filed it, `host.filed`), with that ticket;
- while main is red, each test main's head's failed CI logs name, read with the repo's `failed_test_pattern`, with the ticket marked `fixes_main`, or "no fix ticket yet".

A test leaves the list when its host ticket closes, even if it still fails, or when main's CI stops failing it.
With neither record the list is empty and the section is left out, and a repo whose logs name no tests gets no list.

A job whose test run fails only on listed tests, compared by exact name as the base-run rule compares, ends `done`, not blocked, and names them in its `check` lines, and so in the PR body, as main's known failures.
Yard's local check then runs and the rules above decide: a failure the base shares with CI green is a host failure, with no second ticket filed, and a red main is the `main_red` wait.
A failure of any other test is the lane's own.
There is no park, status or outcome for this.

#### Starts while main is red

A ticket started while main is red is cut from main's head, as on any day.
Cutting it from the last green commit would spare the local check, and cost a merge with the fix later, in the shared files a fix most often touches.

The fix does not wait for a lane behind the cap.
A `fixes_main` ticket may start on a host whose lanes are full by the cap a role set, one such ticket per repo at a time, as long as the host stays at or under the worker's `capacity` (worker.md section 6).
On a host already at `capacity` it takes the next lane that frees.
Placement counts this: of the hosts that serve the repo, one with a free lane comes first, then one the fix may start on over its cap, then the rest.

A connected worker that has sent `capacity` without `lanes` sets no worker lane ceiling for these over-cap allowances.
A worker that has not sent `capacity` admits nothing; an in-process host keeps its configured lane ceiling (worker.md section 6).

A ticket released from a `workflow_edit` park does not wait for a lane behind the cap either.
When the unpark finds the held head on the remote and records `push.done` before `unparked`, and no pass has run since, the ticket may start over the cap a role set on a host under its worker's `capacity`, on the same terms as the fix: its next pass opens the PR, and a role that pushed the head by hand has nothing left to do.
Placement ranks such a host as it does one for the fix.
An unpark with no `push.done` before it waits for a lane as any unparked ticket does.

Nor does an `urgent` ticket (section 3, an inherited urgency too) whose job gave up its lane for a build slot (parks.md section 1), once the build slot order gives it a free slot on its host.
It may take a lane over the cap a role set while the host's lanes in use are under its worker's `capacity`; at `capacity` it takes the next lane that frees, and no slot is kept for it meanwhile.
For the rule that a slot is kept only for a ticket with a lane, it counts as having one.
One such ticket a host is over the cap at a time, and a red main's fix keeps its own allowance and goes first.
It passes the lanes held for other repos and is not counted against that check.
The repo's `lanes` ceiling, the job cap, pause, holds, blockers, disk and memory guards and sweeps still apply.
No running ticket is stopped, and no new work starts on the host until its lanes in use are back under the cap.
Which ticket is over is kept in the record (`lane.over_cap`), so a restart of `yardd` lets no second one by.
A ticket that is neither urgent nor in an active slot wait of at least two hours, an urgent ticket's first start and the return from any other wait take a lane as any ticket does.

If writing the `lane.over_cap` record for a start fails, admission fails without leaving the ticket marked running or keeping its build slot, including a slot on the review worker.
No pass starts; a later dispatcher pass or `yard run` can try admission again.
The record is still required before a successful start.

The same allowance is shared by a ticket whose active build-slot wait is at least two hours old (t-2716): its age starts at the first unserved ask in its current run of waits, across restarted jobs and repeated timeouts.
If a yardd restart lost that in-memory place, the active wait's `since_ms` is used instead.
A red main's fix goes first, then an urgent ticket, then the longest waiting eligible ticket.
These waiters share the one-per-host over-cap limit with urgent slot waiters; all the same ceilings and guards still apply.
The slot order is not changed, so the ticket goes on only when that order gives it a free slot.
It therefore does not shorten a queue behind one busy host: an unmarked ticket with such a wait instead moves to a host with a shorter build-slot queue per slot when there is one, keeping the wait's age (parks.md section 3, Moved after a lane wait; t-2804).

Nor will a ticket whose merge the owner has just approved (repo-policy.md section 4; **not built**): it gave its lane up to wait for the yes, and its next pass is the merge.
A pass that turns out to need a model job takes a lane like any other.

Two kinds of ticket should not start on a red main, and yard cannot tell either: one whose files overlap the fix's, and a release.
A role puts a hold on such a ticket (move.md section 3) while main is red.
The report a red main sends names the fix ticket when one is marked, so a role has what it needs to compare.

When main turns green the waiting merges go as they would have, in the order the conductor reaches them; nothing new orders them (section 3).

### The fix of a red main goes first for a build slot

While a ticket carries `fixes_main` and its repo's main is red (as this section reads it for effective priority):

- A build of the ticket (a check, or a lane's `yard slot run`) takes the next free build slot of its host ahead of every waiting build without the mark, merge checks included, on any host it fits.
  A build without the mark that would fit waits with `build_slot` cause `main_fix` while such a fix waits and would fit too.
  A fix the host does not fit (its repo's ceiling, memory, disk) holds nobody back.
  The fix goes ahead of a waiting merge check too; effective-urgent builds follow fixes and go ahead of merge checks and other builds (worker.md section 6, Slot order).
  Whether a waiting build is a fix or urgent is read again while it waits, about once a second: a mark, main reading or effective priority change moves it to its new rank.
- It gets one review round: review-rounds.md section 1d (One review round for the fix of a red main).
  Only findings marked `blocks_main` go to a fix; the rest become follow-up tickets.

- Its CI goes ahead of other PRs' runs (ci-throughput.md section 6).
  When one of its required checks has been queued for a runner for more than `[repos.<name>] fix_cancel_after_secs` (default 60) on its head, yard cancels other tickets' runs to free runners, least finished first, as many as the fix's queued checks need.
  It never cancels a run past `fix_cancel_max_fraction` (default 0.5) of its workflow's median, a run whose workflow has no median yet, a run of another `fixes_main` ticket, or a run that is no ticket's (main's own included).
  Each cancel records `ci.cancelled_for_fix` {`run`, `attempt`, `for`} on the ticket whose run it was.
  A cancelled run gives no verdict: no fix round, no rerun count, no `ci_failed`; the ticket waits on it as on a rerun's old attempt.
  That ticket's own pass asks GitHub to run it again once the fix's queued checks have all started, or the fix closes or stops being one, and records `ci.requeued` {`run`, `attempt`, `for`}.

When main is green or the mark is cleared, the ticket's builds wait in the plain order again and its findings take the normal rounds.
The PR still passes the required `check`; nothing here skips CI.

### A red release run holds merges

A repo may name one workflow whose runs hold its merges: while the newest nightly release run is red, nothing merges but the fix, until a nightly passes.
The red main hold cannot carry this rule, for three reasons:

- A scheduled run is a set of checks on the commit it ran on.
  Once main has moved past that commit, the failure is on no commit yard reads.
- The fix's merge makes a new newest commit with no release run on it.
  Main then reads green, and every held merge would go before any nightly has passed.
- A repo's `main_checks` (repos.md section 4) are its pull request checks, so a release job's failure does not make main red.

#### The setting

| Key, under `[repos."<owner>/<name>".release_hold]` | Meaning |
|---|---|
| `workflow` | The workflow's file name, such as `release.yml`. Required |
| `events` | The run events that may count. Default `["schedule", "workflow_dispatch"]`. A run of any other event, such as a `push` that makes a stable release, never counts |
| `jobs` | Job names. A run counts only when, for each name, it has a job whose name is that name or begins with it and whose conclusion is not `skipped`. Default empty: every run of a listed event counts |

`jobs` is how a repo leaves out a run that did none of the work the hold is about.
A rehearsal that skips the preflight job does not count.
A scheduled run that found main unchanged and skipped every later job does not count either, though it ended green: a run that did not do the work again cannot end the pause.

Only a run whose branch is the repo's default branch counts.
Config load fails on a `release_hold` with no `workflow`, an empty `events`, or an empty name in `jobs`, with a message naming the key.
A repo with no `release_hold` holds nothing, and one that also has no `alert_workflows` (the next subsection) makes neither read below.

#### The rule

| Item | Rule |
|---|---|
| The run that decides | Of the workflow's completed runs that count, the one that started last: runs are ordered by when they were created, never by when they completed. A run still in progress is ignored until it completes, so the newest completed run before it decides meanwhile. A dispatched run can finish before an earlier scheduled one; ordered by completion, the older run's result would then replace the newer one's |
| Red | Its conclusion is `failure`, `timed_out` or `startup_failure`. The repo's merges are held |
| Green | Its conclusion is `success`. Nothing is held |
| Neither | A run that ended `cancelled`, `skipped`, `neutral` or `action_required` does not count, and the run before it decides |
| A rerun | A run is read at its newest attempt. A failed run whose rerun passes is green |
| No run counts yet | Nothing is held |

The hold is the red main hold, for a second cause:

- It holds merges and nothing else.
  Tickets start, build, are reviewed and run their checks.
- A ticket marked `fixes_main` merges through it.
  The rules for a marked ticket apply as written: its own checks must pass, it is `urgent` while the hold is on, it may start over a lane cap, and marked tickets merge in the order they were marked.
  More than one fix may merge during one hold; each is marked.
- A fix's merge does not end the hold.
  Only a later run that counts and passes does, because nothing but the next run proves a release fix.
- `yardd` never starts a release run to end the hold sooner: a release run publishes, and when one runs is the repo's decision.
- Pause still holds everything.

It differs from a red main in one way.
A red release run says nothing about a pull request's checks, so a head that fails its checks during the hold gets its fix round as on any day, and no ticket waits `main_red` because of it.

When both causes are on, both must clear before an unmarked ticket merges.

#### How yardd reads it

- For each repo with the setting, `yardd` lists the workflow's runs on the default branch every 5 minutes, and reads a run's jobs once, when the run completes or gains an attempt.
  It reads no logs.
- The state is rebuilt from GitHub and kept in memory.
  After `yardd` starts, a repo with the setting merges nothing but a marked ticket until the first read succeeds.
- A read that fails changes nothing: the last state read stands, and the failure is the `github` condition's, as for any read.
  A read that answers closes `github` and `github:<repo>`, whoever opened them, as a pass past an outage does; what is open is read from the store, so a restart of `yardd` between the failure and the answer does not leave them open (t-904).
  The idle-holder sweep also releases a ticket's hold on `github` or `github:<repo>` once its open wait is not on GitHub, so the last such ticket's pass ending another way closes them (t-904).
  A read of main that answers closes any of the two that no ticket holds, for a repo whose workflow runs are not read, one with neither `release_hold` nor `alert_workflows` (one with either has its run read keep them; `github` stays while any repo has one) (t-904).
- Among the runs listed, `yardd` goes back from the newest until one counts, and at most 20 runs.
  When none of the 20 counts, nothing is held.

#### What a role and the owner see

- A ticket held at its merge waits with reason `merge` and cause `release_red`, and holds the condition `release:<repo>`.
- The condition alerts the repo's role (`[alerts] release`) as `main:<repo>` does (parks.md): at once when the hold starts, with the run, linked, and the names of its failed jobs.
  Its headline is "The nightly release is red on <repo>, so merges are held".
  It closes itself with "A release run passed on <repo>.
  Merges go on."
- `yard status` prints, under the repo, `release: red since <time>, run <id>, <n> merges held`.
  `GET /api/system` `mains[].note` reads "The release run is red, so merges are held", or names both causes when main is red too.
- A merge made under the mark during this hold appends `main.hold_passed` with `cause: "release"`, which Activity shows as above with "while the release run is red".

### A failed listed workflow starts the repo's role

A repo may name workflows whose failed runs matter, such as its nightlies.
When one fails, `yardd` starts a session for the repo's role at once, naming the run and the jobs that failed.
It holds no merge; a workflow whose failures should hold merges is `release_hold`'s.
The owner, 2026-12-24: "Failed nightlies should spin up a session instantly, not wait 12 hours."
(t-1721, D-1721-1)

#### The setting

One `[[repos."<owner>/<name>".alert_workflows]]` table for each workflow:

| Key | Meaning |
|---|---|
| `workflow` | The workflow's file name, such as `mutants-scheduled.yml`. Required |
| `events` | The run events that may count. Default `["schedule", "workflow_dispatch"]`, as for `release_hold` |
| `jobs` | Job names, matched as `release_hold`'s are. They are asked of a green run only: one that lacks or skipped a named job closes nothing. A failed run always alerts, whatever it skipped, since an early failure skips the later jobs. Default empty |

Config load fails on a table with a blank `workflow` or one holding `:`, an empty `events`, an empty name in `events` or `jobs`, a workflow listed twice, or the workflow `release_hold` names, with a message naming the keys.

#### The rule

- The runs are read, and the one that decides picked, as for `release_hold` above: the default branch, the newest created of the completed runs that count, at its newest attempt, at most 20 back, every 5 minutes.
  A failed read is the `github` condition's and changes nothing.
- When that run is red (`failure`, `timed_out` or `startup_failure`), that run and attempt alerts once.
  What has alerted is kept in the store, so a restart repeats nothing.
  A failed rerun or a newer failed run alerts again.
- The first read is no different: of several old failures only the deciding run alerts, and a green deciding run alerts nothing.
- While the newest run is being run again it is in progress, so the run before it decides, and alerts if it is red and never has.
- A green deciding run closes every open alert of that workflow for a run created no later than it, with "A later run of <workflow> passed on <repo>."
- A workflow taken off the list has its open alerts closed at the next read, since nothing would read the run that closes them.

#### The alert

- Each run and attempt is its own condition, `workflow:<repo>:<workflow>:<run>.<attempt>`, with no holders.
  Its headline is "<workflow> failed on <repo>", with the run, linked, and the names of its failed jobs.
- It goes to the role `[alerts] workflow_failed` names, a name or a list; unset, the repo's role (console-api.md, Alerts a role acts on).
- It is not batched into an alert sweep (roles.md, Alert sweeps): it queues its own activation as it is written.
  The `release:<repo>` alert does the same.

### Waits at merge

A ticket that reaches its merge waits there while any of these applies; when several do, it shows the first as its reason.
It keeps its lane, except on a merge hold (worker.md section 6a, A ticket held at its merge):

1. A merge hold (move.md, section 3, Merge holds).
   It always wins: a `fixes_main` ticket with one does not merge through a red main or a red release run.
2. A red main, which a `fixes_main` ticket passes as above.
3. A red release run (A red release run holds merges, above), which a `fixes_main` ticket passes too.

## 5. The import

With move.md's import, a ticket's priority comes from its issue's labels and milestone:

```toml
[repos."<owner>/<name>".import]
low_labels = ["after-0.1.0", "future-candidate"]
fixes_main_labels = ["red-main"]
```

An issue with a `low_labels` label is imported `low`.
An issue with a `fixes_main_labels` label is imported with the mark of section 4.
Everything else is `normal`.
Each is written by its normal event, `ticket.priority` or `ticket.fixes_main`, with `by` = `import` and `why` naming the label, such as `label red-main`; `import` is not a role and holds no authority.
Of several matching labels, the first in byte order is named.
A `why` is cut to 200 bytes, so a long label name cannot make the store refuse the ticket.
The issue poll (move.md section 5) applies the same mapping when it makes a ticket from an issue that arrives after the import: it makes a ticket for each open issue that has none, through the import's own planning (`import::polled_ticket`), so the mapping is applied at creation and never to a ticket that exists.
Labels are read once, when the ticket is made: a label added or removed later does not change the ticket, and a role changes priority or the mark from then on.
A second import run does not change a priority a role or the owner has set since.
The dry run prints each ticket's priority and mark.
No label imports as `urgent`: a kind label such as `bug` would put a third of the open tickets on the top level.
Priority is not published to the issue.

A later milestone's tickets are not imported as `low`: the milestone key of section 3 already starts them after the current release's, and a stored `low` would go stale the day that release ships.

## 6. What the owner sees

- The owner sets priority through the console's session write, under the same limits as a role; an owner-set level is changed only by the owner.
- A ticket in the console's reads carries `priority`, `priority_effective`, `priority_by`, `priority_why`, `priority_from` (a ticket id or null) and `fixes_main`.
- A Tickets row shows the "urgent" chip while its effective priority is `urgent` (console-api.md (The Tickets place)).

## 7. Every bug leaves triage with a milestone

A ticket with no milestone sorts after every ranked milestone (section 3), so a confirmed bug in shared code with none would wait behind every feature ticket built on the code it names.

Every bug in a repo with a `milestones` list is triaged when it is filed, by the repo's triage role: `[repos.<name>.import] triage` when set, otherwise `[repos.<name>] role`.
It leaves triage in one of these ways:

| Finding | Outcome |
|---|---|
| Real, in shared code or a flaky test, and it costs lanes now: it has cost a ticket a review or fix round, failed a ticket's check, or held a lane | The first milestone, `normal` |
| Real, in shared code or a flaky test, and it has cost no ticket yet | The repo's upkeep milestone, `low` |
| Real, and in one feature's code | That feature's milestone. It blocks each open ticket that builds on the code it names |
| A duplicate, not reproducible on main, or not worth the change | Closed, with the reason in the close note |

Shared code is code every ticket runs through: merging, slots, jobs, workers, the store, the conductor.
Every flaky test counts as shared, because it can turn main red for every ticket.

A repo with no upkeep milestone sends every real bug in shared code, and every flaky test, to the first milestone.
Yard's upkeep milestone is `upkeep`.

A ticket in the upkeep milestone moves to the first milestone, at `normal`, the first time it costs a ticket a round, fails a ticket's check or holds a lane.
A flake's second sighting counts.
The role that sees it moves it, with `yard ticket milestone` and `yard ticket priority`.

The upkeep milestone ranks after the milestones of feature work and before any milestone of deferred work (`yard milestone rank`).
Section 3 sorts milestone before level, so a `low` ticket in an earlier milestone starts before a `normal` one in a later: an upkeep milestone ranked earlier would hold every later feature ticket behind work that never ends.

Bugs are still filed every time: a sighting not filed is lost, and the second sighting is what moves a ticket up.
The upkeep milestone's open count, and whether it grows, is the measure of whether upkeep keeps up.

A ticket with no milestone is therefore a ticket nobody has triaged yet, not a decision to leave it for last:

- A bug filed by the conductor, from a review finding or a flake, in a repo with a `milestones` list and with no milestone after 24 hours, gets one post to the repo's triage role, naming the ticket and this section.
  Setting a milestone or closing the ticket ends it; the post is not repeated for the same ticket.
- `yard ticket ready` marks a bug with no milestone as "untriaged".

### Not built: goals and streams

Two larger designs were weighed and left until the data asks for them:

- Goals scoped by blocker edges: a goal is a target ticket, its scope every open ticket that blocks it, and its longest chain starts first.
  Revisit when a goal's blocker chains are too long to order by reading its list.

## Contract changes

| Where | Change |
|---|---|
| contracts.md Store | Tickets gain `priority` (`urgent`, `normal`, `low`; default `normal`), `priority_by`, `priority_why`, `fixes_main` |
| contracts.md Store | The ready list is ordered by urgent first and the time `urgent` was set, started before unstarted, effective milestone rank, `normal` before `low`, id |
| contracts.md Store | Waiting cause `release_red` on reason `merge`; condition `release:<repo>` |
| contracts.md Service | A red main holds merges and no start, unless the repo's `red_main_holds_merges` is `false`; it does not hold the merge of a ticket marked `fixes_main` in that repo. A head whose failed checks all fail on main waits `main_red` and gets no fix round; a fix job may end `BLOCKED main_red`. A `fixes_main` ticket may start over a host's lane cap, under the worker's `capacity` |
| contracts.md Service | A red release run holds a repo's merges until a later counting run passes; a `fixes_main` ticket merges through it; the read and its limits |
| `src/conductor/event.rs` | New `ticket.priority` {`level`, `by`, `why`}, `ticket.fixes_main` {`by`, `set`, `why`}, `main.hold_passed` {`ticket`, `step`, `cause`, `by`, `why`}; `cause` is `main` or `release` |
| contracts.md CLI | `yard ticket new --priority`, `--why`, `--fixes-main`; `yard ticket priority`; `yard ticket fixes-main`; `yard ticket ready` prints effective priority |
| contracts.md Configuration | `[repos."<owner>/<name>"] milestones` (read once, to seed the `milestones` table); `[repos."<owner>/<name>"] red_main_holds_merges`; `[repos."<owner>/<name>".import] low_labels`, `fixes_main_labels`; `[repos."<owner>/<name>".release_hold]` `workflow`, `events`, `jobs` |
| identities.md section 1 | `ticket priority` and `ticket fixes-main` are in every role's shared set; a lane token is refused |
| console-api.md | `priority`, `priority_effective`, `priority_by`, `priority_why`, `priority_from` and `fixes_main` on a ticket; `mains[].note` names the release hold |
| The `GitHub` port | Two reads: a workflow's runs on a branch, and a run's jobs with their conclusions |

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-09: a red release run holds merges | Section 4, A red release run holds merges; section 4, Waits at merge; Contract changes |
| Amendment 2026-12-10: every bug leaves triage with a milestone (the later console priority write replaces the original restriction) | Section 7; section 6; section 2 (the owner's row) |
| Amendment 2026-12-10 (2): a started ticket goes before an unstarted one | Section 3, key 2 and the paragraphs after the list |
| Amendment 2026-12-12 (main's known failing tests, inline in section 4) | Section 4, Main's known failing tests |
| Amendment 2026-12-12: the fix of a red main goes first for a build slot and gets one review round | Section 4, The fix of a red main goes first for a build slot |
| Amendment 2026-12-12: whether a red main holds merges is the repo's | Section 4, Whether a red main holds merges |
| Amendment 2026-12-15: a started ticket's build goes ahead of an unstarted one's at a build slot (withdrawn 2026-12-23, D-1509-1: the rule is for job slots only) | Section 3, What the order does not touch |
| Amendment 2026-12-16: open pull requests limit new starts | Section 3, Open pull requests limit new starts |
| Amendment 2026-12-12 (2): upkeep has its own milestone | Section 7 |
