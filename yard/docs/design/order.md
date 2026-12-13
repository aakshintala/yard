# The order tickets start in

Status: proposal, 2026-12-03.

## 1. The problem

The dispatcher starts ready tickets in id order, and nothing can change that. Three things went wrong in the build-out because of it:

- A fix for a test that failed other tickets' checks waited behind older feature tickets while the test parked one ticket three times.
- A fix that unblocked several tickets waited behind tickets nobody was waiting for.
- While main is red nothing starts and nothing merges in that repo, and that includes the ticket that would make main green. A person merges it by hand. Every lane of the repo then stands idle for as long as the fix takes, though only a merge onto a red main does harm.

The repo yard is built to run orders its work by release: the tickets of the current milestone first, then the rest. Yard carries a ticket's milestone (move.md section 2) and does not read it when it picks what to start.

## 2. A ticket has a priority

`priority` is one of `urgent`, `normal` and `low`. A new ticket is `normal`.

| Level | Means |
|---|---|
| `urgent` | It starts before any ticket that is not urgent. For work other tickets are failing on now: a check that fails for a cause outside the diff, a broken reviewer or gate |
| `normal` | The default |
| `low` | It starts only when no `urgent` or `normal` ticket of its repo is ready. For work agreed to be later |

Setting it:

| Who | May set |
|---|---|
| The owner, in the console | Any level on any ticket. A level the owner set is changed only by the owner: a role's change is refused, naming who set it |
| Any role | Any level on any ticket, with `--why` required for `urgent` |
| A lane | Nothing |

`yard ticket new --priority <level> [--why <line>]` and `yard ticket priority <ticket> <level> --by <role> [--why <line>]`. Each change appends `ticket.priority` {`level`, `by`, `why`}. `why` is one line of at most 200 bytes.

Rejected: a numbered rank. The roles that order the work today use a release, a short list of holds and "this one next", and none of them wanted a finer order. Rejected: a separate pin for "this one takes the next free lane". An `urgent` set by the owner does that, and a second mechanism would need its own rule against the first. Rejected: a grant for `urgent`, and refusing a role's `urgent` on a ticket it filed. A queue that fixes itself needs the role that sees the problem to be able to act. What bounds it is the record: the reason is required, and System lists every urgent ticket with who set it and why (section 6).

## 3. The order

The dispatcher takes the ready tickets of each repo in this order (D-451-1, DECISION-C77-2):

1. Effective priority `urgent` first. Among `urgent` tickets, the time `urgent` was set, earliest first. A ticket that inherits `urgent` takes the time of the ticket it inherits from, the earliest when there are several. So two tickets marked one after the other start in the order they were marked, whatever their ids, and whatever their milestones. While a repo's main is red, a ticket marked as its fix (section 4) comes before every other urgent ticket, and two marked tickets come in the order each mark was set.
2. Effective milestone: the rank of the ticket's milestone in the store's `milestones` table, per repo (console-api.md Amendment 25; `yard milestone rank`, `yard milestone list`). A ticket with no milestone comes after every ranked one. A milestone a ticket names for the first time is ranked last. A new rank applies at the next tick and stops no running ticket.
3. Effective priority `normal`, then `low`.
4. Id, lowest first.

No label orders anything. A lane given to a ticket that waits for one (worker.md section 6a) goes in this order too: a `low` ticket in an earlier milestone takes a lane before a `normal` one in a later, except that a `normal` ticket that is started (Amendment 2026-12-10 (2)) or placed and not parked goes before the milestone, as a started one does in the ready list.

The effective priority of a ticket is the highest of its own and that of every open ticket it blocks, through any number of edges. The effective milestone is the earliest-ranked in the same set. Both are computed when the ready list is read and stored nowhere, so closing the urgent ticket, or removing the edge, lowers its blockers at the next tick, and adding the edge again raises them.

Example: t-59 (normal) is ready. t-132 (urgent) waits on t-140 (normal), which is ready. The ready list is t-140, then t-59, because t-140 blocks an urgent ticket. When t-140 closes, t-132 is ready and is first. Had the edge been removed, or t-132 closed, while t-140 was still waiting, t-140 would be `normal` again and sort after t-59.

`yard ticket ready` prints the list in this order, with each ticket's effective priority, and the ticket it inherits from when that differs from its own.

What the order does not touch:

- A running ticket is never stopped or held for another. Once a ticket holds a claim it keeps its lane, its place at a build slot, its model entries and its turn to merge, whatever starts after it.
- Pause holds every ticket. A red main holds the merges of its repo, but the one of section 4; it holds no start.
- A hold (move.md section 3) and a blocker keep a ticket off the ready list. Priority orders the list; it puts nothing on it.
- Placement. A ticket still starts only on a connected host that serves its repo and has a free lane (worker.md section 6). The first ticket in order that can be placed on a host with a free lane takes it; a ticket that cannot be placed does not keep those behind it from starting.

There is no ageing: a `low` ticket, or a `normal` one with no milestone, can wait as long as work ahead of it keeps arriving. System shows it (section 6).

Rejected: ordering build slots, model quota and merges by priority. None of them delayed a ticket in the build-out (builds peaked at two of three; no quota wait was seen), and taking a slot from a ticket one step from done to feed an urgent arrival leaves two tickets unfinished. Rejected: merging narrow branches before a wide one, so that a wide change does not send every open branch through a conflict. It is a real cost; conductor-holes.md section 4 pays it by repairing each conflict, and holding a finished ticket back from merging would need a measure of "wide" nobody has.

## 4. The ticket that fixes a red main

`yard ticket new --fixes-main` and `yard ticket fixes-main <ticket> [--clear] --by <role>` mark a ticket as the fix for its repo's red main. Any role or the owner may set it, with `--why` required; a lane may not.

- While its repo's main is red, a marked ticket merges in spite of the hold. Its own checks must pass as for any ticket.
- Its effective priority is `urgent` while main is red, and it sorts ahead of every other urgent ticket (section 3): nothing else can merge until it does. It may start over a host's lane cap (below). It takes no lane from a running ticket (section 3).
- While main is green the mark adds nothing: the ticket has its own level and whatever it inherits by section 3. The mark is cleared when the ticket closes.
- The mark exempts that ticket's merge only: tickets blocking it gain the priority of section 3 and their merges stay held with the rest of the repo. A fix that needs another ticket merged first marks both.
- Pause still holds it.
- Two marked tickets of a repo merge in the order they were marked: while an earlier-marked ticket is open, the later one's merge is held with the rest.

Each use appends `ticket.fixes_main` {`by`, `set`, `why`}. A merge made under the mark appends `main.hold_passed` {`ticket`, `step`} and sends the owner a `report`: "<ticket> merged while main is red, as its fix (marked by <role>: <why>)". One report is sent per mark, never a second for the same mark. The red-main thread is not written by anything yet (console-api.md); when it is, this line belongs in it.

### Work goes on while main is red

A red main holds merges and nothing else. Tickets start, build, are reviewed and run their checks as on any day; a ticket that reaches its merge waits there, as it does today, and merges when main is green again.

Two things keep a broken main from costing those tickets fix rounds that are not theirs:

- A pushed head whose failed checks all fail, by name, on main's newest red commit is not sent to a fix round. The comparison is with what fails on main now, not with the run that first turned it red: a second break joins the set. Main's failed checks here are those in the repo's `main_checks` (repos.md section 4). A check outside them does not make main red, so main would never turn green for it and the wait would not end: a head that fails only such a check, even one that also fails on main, gets its normal fix round, and the failure on main stays the alert repos.md gives. The ticket waits with `main_red` in `waiting`, and when main is green the conductor merges main into the branch as it does before a merge, and the checks run again. A failed check that passes on main goes to a fix round as today.
- Main counts as red for this wait while GitHub reports it pending if a check of `main_checks` has already failed on it, as the dispatcher's hold does through a pending read; a ticket that waits with `main_red` goes on only when main reads green, not when it reads pending. It holds `main:<repo>` while it waits and lets go the pass it stops waiting on main, even while main stays red.
- A local check that fails while main is red goes to a fix job as today, and that job's brief names main's red commit and its failing checks. A job that finds the failure is main's ends `STATUS: BLOCKED main_red: <what fails>`; the ticket then waits with `main_red`, the round is not counted, and the check runs again after main is green and merged in.

A local check whose failed tests all fail on the base too, while main is red, is main's failure by the same reasoning: the ticket waits with `main_red` with no fix job and no park, and the check runs again after main is green and merged in. A job's retry (its first run never reached a model) is judged as the first run is: a retry that ends `BLOCKED main_red` waits too.

Amendment 2026-12-12 (DECISION-trial-1, t-624): main's known failing tests. The brief of every job that runs the tests (build, diagnose, fix, and the repairs of a failed check and of a conflicting merge) names main's failing tests, each by exact name with the ticket that owns it, read fresh from two records yard keeps when the brief is written: each test an open `Host fails test: <name>` ticket of the repo names (the base run filed it, `host.filed`), with that ticket; and, while main is red, each test main's head's failed CI logs name, read with the repo's `failed_test_pattern`, with the ticket marked `fixes_main`, or "no fix ticket yet". A test leaves the list when its host ticket closes, even if it still fails, or when main's CI stops failing it; with neither record the list is empty and the section is left out, and a repo whose logs name no tests behaves as before. A job whose test run fails only on listed tests, compared by exact name as the base-run rule compares, ends `done`, not blocked, and names them in its `check` lines, and so in the PR body, as main's known failures. Yard's local check then runs as it does today and the rules above decide: a failure the base shares with CI green is a host failure, with no second ticket filed, and a red main is the `main_red` wait. A failure of any other test is the lane's own. There is no new park, status or outcome.

A ticket started while main is red is cut from main's head, as on any day. Cutting it from the last green commit was considered: it spares the local check, and costs a merge with the fix later, in the shared files a fix most often touches.

The fix does not wait for a lane behind the cap. A `fixes_main` ticket may start on a host whose lanes are full by the cap a role set, one such ticket per repo at a time, as long as the host stays at or under the worker's `capacity` (worker.md section 6). On a host already at `capacity` it takes the next lane that frees. Placement counts this: of the hosts that serve the repo, one with a free lane comes first, then one the fix may start on over its cap, then the rest.

A ticket released from a `workflow_edit` park does not wait for a lane behind the cap either. When the unpark finds the held head on the remote and records `push.done` before `unparked`, and no pass has run since, the ticket may start over the cap a role set on a host under its worker's `capacity`, on the same terms as the fix: its next pass opens the PR, and a role that pushed the head by hand has nothing left to do (t-293 waited 70 minutes for a lane to open its PR). Placement ranks such a host as it does one for the fix. An unpark with no `push.done` before it waits for a lane as any unparked ticket does.

Two kinds of ticket should not start on a red main, and yard cannot tell either: one whose files overlap the fix's, and a release. A role puts a hold on such a ticket (move.md section 3) while main is red. The report a red main sends names the fix ticket when one is marked, so a role has what it needs to compare.

When main turns green the waiting merges go as they would have, in the order the conductor reaches them; nothing new orders them (section 3).

Rejected: keeping the hold on starts. It idles every lane for a break that is often one test, and the work it would have stopped is checked again against a green main before it can merge. Rejected: stopping or parking a running ticket to free a lane for the fix; section 3's rule stands, and the fix has a lane over the cap. Rejected: letting every `urgent` ticket merge through a red main. The hold exists so that nothing lands on a base that cannot be checked; one named exception is the way out, and a level many tickets carry would be a bypass.

### Waits at merge

A ticket that reaches its merge waits there, keeping its lane, while any of these applies; when several do, it shows the first as its reason:

1. A merge hold (move.md, section 3, Merge holds). It always wins: a `fixes_main` ticket with one does not merge through a red main or a red release run.
2. A red main, which a `fixes_main` ticket passes as above.
3. A red release run (the amendment below), which a `fixes_main` ticket passes too.

## 5. The import

With move.md's import, a ticket's priority comes from its issue's labels and milestone:

```toml
[repos."<owner>/<name>".import]
low_labels = ["after-0.1.0", "future-candidate"]
fixes_main_labels = ["red-main"]
```

An issue with a `low_labels` label is imported `low`. An issue with a `fixes_main_labels` label is imported with the mark of section 4. Everything else is `normal`. Each is written by its normal event, `ticket.priority` or `ticket.fixes_main`, with `by` = `import` and `why` naming the label, such as `label red-main`; `import` is not a role and holds no authority (D-137-1). Of several matching labels, the first in byte order is named. A `why` is cut to 200 bytes, so a long label name cannot make the store refuse the ticket. The issue poll (move.md section 5) applies the same mapping when it makes a ticket from an issue that arrives after the import. Labels are read once, when the ticket is made: a label added or removed later does not change the ticket, and a role changes priority or the mark from then on. No label imports as `urgent`: a kind label such as `bug` would put a third of the open tickets on the top level. Priority is not published to the issue.

Rejected: importing a later milestone's tickets as `low`. The milestone key of section 3 already starts them after the current release's. A stored `low` would go stale the day that release ships, and would put the next release behind every `normal` ticket with no milestone.

## 6. What the owner sees

- A ticket's row and its detail show `urgent` or `low` when its own or its effective priority is not `normal`, with who set it and why, or the ticket it inherits from.
- The ticket's detail has a priority control with the three levels; `urgent` asks for one line of why.
- System lists the urgent tickets: ticket, title, who set it, why, since when. When any ticket has been ready and not started for more than 14 days it has the line "<n> tickets have waited over 14 days to start", which opens the list of them.
- A ticket marked as fixing main shows "fixes main" on its row and in its detail.

## Contract changes

| Where | Change |
|---|---|
| contracts.md Store | Tickets gain `priority` (`urgent`, `normal`, `low`; default `normal`), `priority_by`, `priority_why`, `fixes_main` |
| contracts.md Store | The ready list is ordered by urgent first and the time `urgent` was set, effective milestone rank, `normal` before `low`, id (D-451-1) |
| contracts.md Service | A red main holds merges and no start; it does not hold the merge of a ticket marked `fixes_main` in that repo. A head whose failed checks all fail on main waits `main_red` and gets no fix round; a fix job may end `BLOCKED main_red`. A `fixes_main` ticket may start over a host's lane cap, under the worker's `capacity` |
| contracts.md Events | New `ticket.priority` {`level`, `by`, `why`}, `ticket.fixes_main` {`by`, `set`, `why`}, `main.hold_passed` {`ticket`, `step`} |
| contracts.md CLI | `yard ticket new --priority`, `--why`, `--fixes-main`; `yard ticket priority`; `yard ticket fixes-main`; `yard ticket ready` prints effective priority |
| contracts.md Configuration | `[repos."<owner>/<name>"] milestones` (D-451-1: read once, to seed the `milestones` table, then no longer read); `[repos."<owner>/<name>".import] low_labels`, `fixes_main_labels` |
| identities.md section 1 | `ticket priority` and `ticket fixes-main` are in every role's shared set; a lane token is refused |
| console-api.md | `priority`, `priority_effective`, `priority_by`, `priority_why`, `priority_from` and `fixes_main` on a ticket; `POST /api/tickets/{id}/priority`; `urgent[]` and `waited_long[]` on `GET /api/system` |

## Tickets

### O1. A ticket has a priority and the ready list is ordered by it

- [ ] A migration adds `priority`, `priority_by` and `priority_why`; every existing ticket is `normal`.
- [ ] `yard ticket new --priority` and `yard ticket priority` set it and append `ticket.priority`. `urgent` without `--why` is refused. A `why` over 200 bytes or of more than one line is refused.
- [ ] Any role sets any level. A lane token is refused for any level; before enforcement is on, a `--by` naming a lane is refused.
- [ ] A level set by `owner` is not changed by a role: the command is refused and names `owner`.
- [ ] The ready list is ordered by effective priority, then among `urgent` tickets by the time `urgent` was set (an inheriting ticket takes its source's time), then id. Effective priority is the highest of the ticket's own and of every open ticket it blocks through any number of edges, computed at read.
- [ ] Tests: an urgent ticket with a higher id starts before a normal one; of two urgent tickets the one marked first starts first though its id is higher; a normal ticket blocking an urgent one starts before an older normal ticket, and after the urgent ticket closes it sorts as normal; a `low` ticket starts only when no other ticket of its repo is ready; a ready ticket that no host can take does not keep the next one from starting; a running ticket is not stopped when an urgent one becomes ready.
- [ ] `yard ticket ready` and `yard ticket show` print the priority, the effective priority, who set it and why, and the ticket it inherits from.
- [ ] contracts.md and identities.md carry the changes above that this ticket builds.

### O2. The milestone orders tickets within a level

Blocked by move.md ticket V1.

- [ ] `[repos."<owner>/<name>"] milestones` is read; a name listed twice fails the config load. (Replaced by D-451-1: the list seeds the `milestones` table once, a name listed twice loads, and `yard doctor` says the key is no longer read.)
- [ ] The milestone key is added to the order where section 3 puts it, after the time `urgent` was set and before id; with no list the key is skipped.
- [ ] Tests: of two normal tickets the one in the earlier milestone starts first whatever the ids; a ticket with no milestone starts after every listed one; a ticket with no milestone that blocks a milestone ticket sorts with that milestone; an urgent ticket with no milestone starts before a normal ticket in the first milestone.

### O3. The ticket that fixes a red main

Blocked by O1.

- [ ] `yard ticket new --fixes-main` and `yard ticket fixes-main [--clear]` set and clear the mark for any role or `owner`, refuse a lane, require `--why` when setting, and append `ticket.fixes_main`.
- [ ] While its repo's main is red a marked ticket is started by the dispatcher and its merge is not held; `main.hold_passed` is appended and one `report` per mark is sent to the owner, at the first start or merge made under the mark, worded for the event: "<ticket> started while main is red, as its fix (marked by <role>: <why>)", or "merged" in place of "started" when the merge came first. No second report is sent for the same mark (O6 drops the start's). Its checks and reviews are required as for any ticket.
- [ ] Its effective priority is `urgent` while main is red, and it sorts ahead of every other urgent ticket; two marked tickets sort by the time each mark was set. While main is green the mark adds nothing, and section 3's inheritance still applies.
- [ ] A ticket blocking a marked ticket is held as any other; a marked ticket is held by a pause.
- [ ] Tests on the fake `GitHub` and clock: with main red, a marked ticket starts and merges and an unmarked urgent one does neither; after main is green the mark changes nothing; the mark is gone after the ticket closes.

### O4. The import sets priority

Blocked by O1, O3 and move.md ticket V2.

- [ ] `low_labels` and `fixes_main_labels` are read; the import sets `low` and the mark as section 5 says, and the dry run prints each ticket's priority and mark.
- [ ] A second run does not change a priority a role or the owner has set since.
- [ ] Priority is not written to the issue.
- [ ] A priority or mark set from a label is written by `ticket.priority` or `ticket.fixes_main` with `by` = `import` and `why` = `label <name>` (D-137-1).
- [ ] The issue poll applies `low_labels` and `fixes_main_labels` the same way when it makes a ticket, reading them once. `import::poll` makes a ticket for each open issue that has none, through the import's own planning and writing, so the mapping is applied at creation and never to a ticket that exists; move.md V5 adds to it its archive, topics and publishing. Tests: an issue that arrives after the import is made `low` and marked by `import` with `ticket.priority` and `ticket.fixes_main` events naming the label; a label added or removed on an existing ticket's issue, or a priority a role set since, is not touched by a later poll.

### O5. The console shows and sets priority

Blocked by O1, O3 and console-api.md ticket 15.

- [ ] A ticket in the console's reads carries `priority`, `priority_effective`, `priority_by`, `priority_why`, `priority_from` (a ticket id or null) and `fixes_main`, and console-api.md's tables and fixtures hold them.
- [ ] `POST /api/tickets/{id}/priority` with `{"level": "...", "why": "..."}` is a session write that sets the level as `owner`; `urgent` without `why` is 400; an unknown ticket is 404.
- [ ] The ticket's detail has the control; `urgent` asks for one line of why before it sends.
- [ ] A row and the detail show `urgent` or `low` when the ticket's own or effective priority is not `normal`, with who set it and why, or the ticket it inherits from; a ticket with `fixes_main` shows "fixes main" in both, with who marked it and why in the detail. A test covers an own level, an inherited one and the mark.
- [ ] `GET /api/system` gains `urgent[]` (`ticket`, `title`, `by`, `why`, `since`) and `waited_long[]` (`ticket`, `title`, `priority`, `since`: tickets ready and not started for over 14 days, whatever their level, oldest first). System lists the urgent tickets, and shows "<n> tickets have waited over 14 days to start" when `waited_long[]` is not empty; the line opens the list, each row opening its ticket.

### O6. A red main holds merges only

Blocked by O3.

- [ ] A red main no longer stops the dispatcher starting tickets in its repo. Merges are held as today, a `fixes_main` ticket's excepted. `main.hold_passed` and its report are written for a merge only.
- [ ] While main is red, a pushed head whose failed checks are all, by name, among the failed checks of main's newest red commit that are in the repo's `main_checks`, gets no fix round and no `ci_failed` park: the ticket waits with `main_red`. A head that fails only a check outside `main_checks` gets a fix round, though that check also fails on main. When main is green the conductor merges main into the branch and waits for the checks again. A head with a failed check that passed on main goes to a fix round as today.
- [ ] While main is red a fix job's brief names main's red commit and failing checks; `STATUS: BLOCKED main_red: <text>` from it makes the ticket wait with `main_red`, counts no round, and the local check runs again after main is green and merged in.
- [ ] While its repo's main is red, one `fixes_main` ticket per repo may start on a host whose lanes are at the cap a role set, when the host is under its worker's `capacity`; at `capacity` it waits for a lane.
- [ ] A ticket unparked from a `workflow_edit` park with `push.done` recorded before the `unparked` may start on a host at the cap a role set, under its worker's `capacity`. Test: with the host's lanes taken, it starts on the next tick and an unpark with no push recorded does not.
- [ ] O3's test that an unmarked urgent ticket does not start on a red main is changed to assert that it starts and its merge waits.
- [ ] `yard status` and the console say that main is red and merges are held, not that work is held; `yardd`'s headline for a main turning red reads "Main is red, so merges are held".
- [ ] contracts.md's Service line on a red main is rewritten to this, and spec.md's where it says launches stop.
- [ ] Tests on the fake `GitHub` and clock: with main red, an unmarked ticket starts, builds and waits at its merge, and merges after main is green; a head failing only the check that fails on main waits and is checked again after green with no fix job started; a second check failing on main later joins the set; a head failing another check gets a fix round; a fix job ending `BLOCKED main_red` counts no round; the marked ticket starts over a full cap, not over `capacity`, and merges while red.

## Amendment 2026-12-09: a red release run holds merges

Section 4's hold reads the checks on main's newest commit. That does not carry a rule some repos have: while the newest nightly release run is red, nothing merges but the fix, until a nightly passes. Three things are missing:

- A scheduled run is a set of checks on the commit it ran on. Once main has moved past that commit, the failure is on no commit yard reads.
- The fix's merge makes a new newest commit with no release run on it. Main then reads green, and every held merge goes before any nightly has passed.
- A repo's `main_checks` (repos.md section 4) are its pull request checks, so a release job's failure does not make main red.

Held by hand on one repo, the pause was missed six times in a week.

### The setting

A repo may name one workflow whose runs hold its merges.

| Key, under `[repos."<owner>/<name>".release_hold]` | Meaning |
|---|---|
| `workflow` | The workflow's file name, such as `release.yml`. Required |
| `events` | The run events that may count. Default `["schedule", "workflow_dispatch"]`. A run of any other event, such as a `push` that makes a stable release, never counts |
| `jobs` | Job names. A run counts only when, for each name, it has a job whose name is that name or begins with it and whose conclusion is not `skipped`. Default empty: every run of a listed event counts |

`jobs` is how a repo leaves out a run that did none of the work the hold is about. A rehearsal that skips the preflight job does not count. A scheduled run that found main unchanged and skipped every later job does not count either, though it ended green: a run that did not do the work again cannot end the pause.

Only a run whose branch is the repo's default branch counts. Config load fails on a `release_hold` with no `workflow`, an empty `events`, or an empty name in `jobs`.

### The rule

| Item | Rule |
|---|---|
| The run that decides | Of the workflow's completed runs that count, the one that started last: runs are ordered by when they were created, never by when they completed. A run still in progress is ignored until it completes, so the newest completed run before it decides meanwhile. A dispatched run can finish before an earlier scheduled one; ordered by completion, the older run's result would then replace the newer one's |
| Red | Its conclusion is `failure`, `timed_out` or `startup_failure`. The repo's merges are held |
| Green | Its conclusion is `success`. Nothing is held |
| Neither | A run that ended `cancelled`, `skipped`, `neutral` or `action_required` does not count, and the run before it decides |
| A rerun | A run is read at its newest attempt. A failed run whose rerun passes is green |
| No run counts yet | Nothing is held |

The hold is section 4's hold, for a second cause:

- It holds merges and nothing else. Tickets start, build, are reviewed and run their checks.
- A ticket marked `fixes_main` merges through it. Section 4's rules for a marked ticket apply as written: its own checks must pass, it is `urgent` while the hold is on, it may start over a lane cap, and marked tickets merge in the order they were marked. More than one fix may merge during one hold; each is marked.
- A fix's merge does not end the hold. Only a later run that counts and passes does.
- Pause still holds everything.

It differs from a red main in one way. A red release run says nothing about a pull request's checks, so a head that fails its checks during the hold gets its fix round as on any day, and no ticket waits `main_red` because of it.

When both causes are on, both must clear before an unmarked ticket merges.

### How yardd reads it

- For each repo with the setting, `yardd` lists the workflow's runs on the default branch every 5 minutes, and reads a run's jobs once, when the run completes or gains an attempt. It reads no logs.
- The state is rebuilt from GitHub and kept in memory. After `yardd` starts, a repo with the setting merges nothing but a marked ticket until the first read succeeds.
- A read that fails changes nothing: the last state read stands, and the failure is the `github` condition's, as for any read.
- Among the runs listed, `yardd` goes back from the newest until one counts, and at most 20 runs. When none of the 20 counts, nothing is held.

### What a role and the owner see

- A ticket held at its merge waits with reason `merge` and cause `release_red`, and holds the condition `release:<repo>`.
- The condition alerts flywheel as `main:<repo>` does (parks.md): at once when the hold starts, with the run, linked, and the names of its failed jobs. Its headline is "The nightly release is red on <repo>, so merges are held". It closes itself with "A release run passed on <repo>. Merges go on."
- `yard status` prints, under the repo, `release: red since <time>, run <id>, <n> merges held`. `GET /api/system` `mains[].note` reads "The release run is red, so merges are held", or names both causes when main is red too.
- A merge made under the mark during this hold appends `main.hold_passed` with `cause: "release"` and sends section 4's report with "while the release run is red".

### Rejected

- Adding the release jobs to `main_checks`. The failure would still vanish with the next commit, and a failing release job would make every ticket's failed check look like main's.
- Ending the hold when the fix merges. It is what yard does for a red main, where the next commit's checks prove the fix. Nothing proves a release fix but the next run.
- Having `yardd` start a release run after a fix merges, to end the hold sooner. A release run publishes; when one runs is the repo's decision.

### Contract changes

| Where | Change |
|---|---|
| contracts.md Configuration | `[repos."<owner>/<name>".release_hold]` `workflow`, `events`, `jobs` |
| contracts.md Service | A red release run holds a repo's merges until a later counting run passes; a `fixes_main` ticket merges through it; the read and its limits |
| contracts.md Store | Waiting cause `release_red` on reason `merge`; condition `release:<repo>` |
| contracts.md Events | `main.hold_passed` gains `cause` (`main` or `release`) |
| console-api.md | `mains[].note` names the release hold |
| The `GitHub` port | Two reads: a workflow's runs on a branch, and a run's jobs with their conclusions |

### O7. A red release run holds merges

Blocked by O6.

- [ ] Config: `release_hold` loads with its defaults, and each bad form fails the load with a message naming the key (tests).
- [ ] The two `GitHub` reads, on the live port and the fake.
- [ ] With the newest counting run red, an unmarked ticket builds, passes its checks and waits at its merge with `merge` and `release_red`; a marked ticket merges; a second marked ticket merges after it; the hold stays on after both (tests on the fake `GitHub` and clock).
- [ ] A later run that counts and passes ends the hold and the held ticket merges; a later green run whose `jobs` were skipped does not end it; an older run that completes after a newer one does not change what the newer one decided; a later run of another event, or on another branch, changes nothing; a cancelled run changes nothing; a rerun that passes ends it (a test for each).
- [ ] A head that fails its own checks during the hold gets a fix round.
- [ ] With main red and the release run red, an unmarked ticket merges only when both have cleared.
- [ ] After a start, a repo with the setting merges no unmarked ticket before the first successful read; a failed read keeps the last state.
- [ ] The alert to flywheel, its closing line, `yard status`, `mains[].note` and the `main.hold_passed` cause read as above.
- [ ] contracts.md carries the table's rows. A repo with no `release_hold` makes neither read and behaves as before (test).

## Amendment 2026-12-10: every bug leaves triage with a milestone, and the console sets no priority

### Why

A ticket with no milestone sorts after every listed milestone (section 3). Bugs filed by the conductor from reviews and flake sightings carried none, so a confirmed bug in shared code waited behind every feature ticket, while those features were built on the code it names. On 12-10, 22 open yard tickets had no milestone. Nine were false findings from reviews of branches behind main, and the other 13 were real bugs with nothing to start them.

### The rule

Every bug in a repo with a `milestones` list is triaged when it is filed, by the repo's triage role. It leaves triage in one of three ways:

| Finding | Outcome |
|---|---|
| Real, and in code every ticket runs through: merging, slots, jobs, workers, the store, the conductor. Every flaky test counts as shared, because it can turn main red for every ticket | The first milestone on the list |
| Real, and in one feature's code | That feature's milestone. It blocks each open ticket that builds on the code it names |
| A duplicate, not reproducible on main, or not worth the change | Closed, with the reason in the close note |

A ticket with no milestone is therefore a ticket nobody has triaged yet, not a decision to leave it for last.

### The console and priority

The console sets no priority. A role sets it with `yard ticket priority`, after the owner raises it with the role, because the role may know why the ticket stands where it does. This replaces section 6's priority control, its "low" and "fixes main" marks and its System list. It also replaces the corresponding items of O5, which now covers only the reads and the "urgent" chip that console-api.md Amendment 23 draws on a Tickets row. Section 2's "The owner, in the console" row becomes "The owner": a level the owner set is still changed only by the owner.

### Tickets

### O8. An untriaged bug reaches the triage role

- [ ] A bug filed by the conductor, from a review finding or a flake, in a repo with a `milestones` list and with no milestone after 24 hours, gets one post to the repo's triage role, naming the ticket and this amendment. Setting a milestone or closing the ticket ends it; the post is not repeated for the same ticket (tests).
- [ ] `yard ticket ready` marks a bug with no milestone as "untriaged" (test).

## Amendment 2026-12-10 (2): a started ticket goes before an unstarted one

### Why

A ticket rejoins the ready list after each step: build, check, review, fix. Its place in the list ignores the work already done, so a started ticket in a later milestone waits behind every fresh ticket in an earlier one. On 12-10, 20 of 34 open PRs were waiting this way, one for 5.8 days. A waiting branch falls behind main, costs more to rebase, and its review reads main's later changes as findings (t-506).

### The rule

A ticket is started once its build has finished: it has a `build.done` event. The ready list sorts by:

1. Effective priority, as now.
2. A fix for red main, as now.
3. When `urgent` was set, as now.
4. Started before unstarted.
5. Effective milestone, as now.
6. Ticket id.

A started `later` ticket therefore goes before an unstarted chat ticket of the same priority. Priority and urgency still beat it. Within the started and the unstarted, milestone order holds.

As D-451-1 reads it (t-451), items 1 to 3 are urgent, then a started ticket of `urgent` or `normal` priority before an unstarted one, then milestone rank, then `normal` before `low`. A started `low` ticket does not lead: it sorts by milestone, and within its milestone after every `normal` ticket, started or not, so a started `low` ticket never goes before an unstarted `normal` one of its own milestone. A started `normal` ticket goes before every unstarted ticket that is not `urgent`, a `low` one of an earlier milestone included: were it held back by a `low` ticket of an earlier milestone, the order would loop (started `normal` of v2 before unstarted `normal` of v1, that before `low` of v1, that before the started one).

### Rejected

Started first only within a milestone. Milestone order stays strict, but a started ticket in a later milestone still waits behind every ticket of the earlier ones, which is the delay this rule removes.

### Tickets

### O9. Started tickets lead the ready list

`ready_ordered` in `yard/src/store/tickets.rs` adds "started" as key 4 above. `yard ticket ready` shows `started` on those rows. Done when:
- [ ] A started ticket of a later milestone sorts before an unstarted ticket of an earlier one at the same priority (test).
- [ ] An urgent unstarted ticket still sorts before a normal started one, and a fix for red main before both (tests).
- [ ] Two started tickets keep milestone order, then id (test).

## Amendment 2026-12-12: the fix of a red main goes first for a build slot and gets one review round

From DECISION-trial-1, ratified by design on 12-12 (t-623). While main was red, a fix for it waited like any other ticket.

### The rule

While a ticket carries `fixes_main` and its repo's main is red (as section 4 reads it for effective priority):

- A build of the ticket (a check, or a lane's `yard slot run`) takes the next free build slot of its host ahead of every waiting build without the mark, on any host it fits. A build without the mark that would fit waits with `build_slot` cause `main_fix` while such a fix waits and would fit too. A fix the host does not fit (its repo's ceiling, memory, disk) holds nobody back. The fix goes ahead of a merge check too, though a merge check otherwise goes ahead of every build (worker.md section 6). Whether a waiting build is a fix is read again while it waits, about once a second: a mark cleared or a green main puts it back in the plain order, and a mark set since takes it to the front. Section 3's rejection of ordering build slots by priority stands for every other ticket.
- It gets one review round: review-rounds.md, Amendment 2026-12-12. Only findings marked `blocks_main` go to a fix; the rest become follow-up tickets.

When main is green or the mark is cleared, the ticket's builds wait in the plain order again and its findings take the normal rounds. The PR still passes the required `check`; nothing here skips CI.

## Amendment 2026-12-12: whether a red main holds merges is the repo's

### Why

Section 4 ties two things to one fact. When a check in `main_checks` fails on main, yard (a) holds every merge but a `fixes_main` ticket's, and (b) lets a head whose failures are main's wait `main_red`, with no fix round. A repo that fixes main forward wants (b) and not (a). Fiber's workflow says a red post-merge run never holds a merge. The only way to get that today is to set `main_checks` to a name no check reports, which turns off (b) too: every ticket that fails on main's own break gets a fix round and spends a builder on a failure it did not cause. Yard's own repo runs that way now for its light-gate trial.

### The rule

`[repos."<owner>/<name>"] red_main_holds_merges`, a bool, default `true`, which is today's behaviour.

With `false`, main is still red by `main_checks` (repos.md section 4), and everything else a red main does is unchanged:
- the `main:<repo>` alert;
- the `main_red` wait, and the fix job's brief naming main's red commit;
- a fix for red main going first in the ready order (section 3).

Only the merge hold is off. A ticket whose head is green merges while main is red.

`release_hold` is separate and unchanged: a repo can hold merges on a red release run and not on a red main.

It is a file key, so it changes with `yard config reload` and no release (settings.md). `yard status` shows a red main as `red, merges not held` when the key is `false`.

### Rejected

A `main_checks` sentinel, which is today's workaround: it loses the `main_red` wait. A key per effect (`red_main_waits`, `red_main_orders`): no repo has asked to turn those off, and each can be added beside this one when one does.

### Tickets

### O10. A repo's red main need not hold merges

Done when:
- [ ] `red_main_holds_merges` loads, default `true`, and reloads.
- [ ] With `false` and main red: a green head of an unmarked ticket merges; a head whose failed checks all fail on main waits `main_red` with no fix round; a fix for red main still sorts first; the alert still fires (tests on the fake GitHub and clock).
- [ ] With `true`, every existing red-main test passes unchanged.
- [ ] `yard status` shows `red, merges not held`. repos.md section 4 and contracts.md Service name the key.


## Amendment 2026-12-12 (2): upkeep has its own milestone

### Why

The 12-10 amendment sends every flaky test and every real bug in shared code to the first milestone. Yard files those on itself faster than they merge: in the two days to 12-12, 54 tickets entered yard's first milestone and about 25 merged from it. Its count stopped saying how much is left, and the tickets that slow every lane waited among tickets that slow none.

### The rule

The first row of the 12-10 amendment's table becomes two rows. The other rows stand.

| Finding | Outcome |
|---|---|
| Real, in shared code or a flaky test, and it costs lanes now: it has cost a ticket a review or fix round, failed a ticket's check, or held a lane | The first milestone, `normal` |
| Real, in shared code or a flaky test, and it has cost no ticket yet | The repo's upkeep milestone, `low` |

Yard's upkeep milestone is `upkeep`. A repo with no upkeep milestone keeps the 12-10 row.

A ticket in the upkeep milestone moves to the first milestone, at `normal`, the first time it costs a ticket a round, fails a ticket's check or holds a lane. A flake's second sighting counts. The role that sees it moves it, with `yard ticket milestone` and `yard ticket priority`.

The upkeep milestone ranks after the milestones of feature work and before any milestone of deferred work (`yard milestone rank`). Section 3 sorts milestone before level, so a `low` ticket in an earlier milestone starts before a `normal` one in a later: an upkeep milestone ranked earlier would hold every later feature ticket behind work that never ends.

Bugs are still filed every time. The upkeep milestone's open count, and whether it grows, is the measure of whether upkeep keeps up.

### Not built: goals and streams

Two larger designs were weighed and left until the data asks for them:

- Goals scoped by blocker edges: a goal is a target ticket, its scope every open ticket that blocks it, and its longest chain starts first. Revisit when a goal's blocker chains are too long to order by reading its list.
- Streams with capacity shares: each stream (a path, upkeep, a feature track, a repo) takes a configured share of lane starts, and a share it cannot use goes to the others. Revisit when a milestone gets no lane for a week while it has ready tickets.

### Rejected

Ranking the upkeep milestone second, after the first milestone: its work never ends, so with milestone sorting before level it would take every lane the first milestone leaves. Filing a bug only once it has cost a ticket a round: a sighting not filed is lost, and the second sighting is what moves a ticket up.

### Tickets

### O11. The triage post names the upkeep milestone

- [ ] O8's post to the triage role names both amendments, "Amendment 2026-12-10: every bug leaves triage with a milestone" and "Amendment 2026-12-12 (2): upkeep has its own milestone", and lists the outcomes as this amendment's table gives them (test on the post text).
