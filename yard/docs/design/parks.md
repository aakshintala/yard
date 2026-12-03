# Parks: who takes each one

Status: proposal, 2026-12-03. Changes spec 4.4 ("Any other park gets a lane agent") and the lines listed in "Contract changes". Items marked UNVERIFIED are claims nobody has checked.

## The problem

A park is how the conductor leaves the common path: it stops, writes a `parked` record and waits for `unparked`. Three documents say who acts on it, and they disagree:

| Source | Who takes a park | State |
|---|---|---|
| spec 4.4 | A lane agent, "a model session started to handle a parked ticket", for every park that does not wait on an edge | Not built, not designed |
| roles.md section 1 | The role whose `parks` list holds the reason, through an activation (R5) | Designed, not built; a reason on no list goes to nobody |
| In practice | The build coordinator, who reads `yard status` or the console and unparks by hand | How every park so far was cleared |

A park is a record on the ticket and nothing else: no post, and `yard status` does not list parked tickets (issue #182). A stopped factory looks the same as an idle one.

Yard is sized for a project that merges about 30 tickets a day. At that volume a park nobody hears about is a lane held for hours, and a condition that parks every waiting ticket at once (a GitHub outage, a host that drops off the network) stops the factory until someone unparks each one by hand.

## What this design sets

1. A condition that clears by itself is a wait, never a park (section 1).
2. Every park has one taker, a role, recorded on the park and asked on the board (section 2).
3. There is no lane agent. The taker is a role, and a role sends a lane back to work with `yard unpark --note` (section 3).
4. A park nobody acts on reaches the owner once, after a set time (section 4).

## 1. Waits and parks

The rule for the conductor and for every new failure it learns to see:

| The condition | Is |
|---|---|
| Clears with no change to the ticket, its branch or a decision: a GitHub outage, a rate limit, a host whose worker is not connected, CI still running, a red main | A wait. It holds no build slot, is retried on the dispatcher's tick, and does not count toward `pass_failed` |
| Needs someone to change the ticket, its branch, a document or a decision | A park |

Built or filed: a GitHub 5xx or transport error waits (#189); a refused merge waits up to its cap (#189); a host with no connected worker waits (#175); a main whose CI is still running is not red (#164, #171).

A wait has no end, so one that lasts needs a voice. `yardd` keeps one record per condition, not per ticket: `github`, `host:<name>`, `main:<repo>` and `ci:<repo>`. The first three open when the first pass waits on them. `ci:<repo>` opens when a ticket of the repo has waited on one head's checks for `[waits] ci_minutes` (default 60), since CI running for less than that is the common path; it closes when no ticket of the repo is past that time.

| Rule | Detail |
|---|---|
| Opened | When the first pass waits on the condition |
| Alert | One `alert` post to the condition's role once it has been open `[waits] alert_after_minutes` (default 30; `ci:<repo>` alerts when it opens): switchyard for `github`, `host:<name>` and `ci:<repo>`, flywheel for `main:<repo>`. The post lists how many tickets wait on it. It is not repeated |
| Closed | When a pass that waited on it gets past it. A condition that closes before its alert posts nothing. One that closes after it writes a `note` from `yardd` to the same role, with `reply_to` the alert, saying it cleared and after how long. An `alert` is not a topic, so nothing is left open and the board's rules do not change |
| Shown | `yard status` and `GET /api/status` list open conditions with their age and ticket count |

Rejected: a park after a wait has lasted too long. It turns one outage into one park per waiting ticket, each needing an unpark, which is the failure this section removes.

## 2. Every park has one taker

The `parked` event gains `for`: who takes it, a role in every case but the one the table marks. The conductor does not choose it; the store call that appends `parked` fills it from the table below, so every park, whoever writes it, has one.

| Reason | Taker | Why that role |
|---|---|---|
| `questions` | The role that filed the ticket; surveyor when no role did | The filer knows what was meant |
| `spec_gap` (review-rounds.md) | The role that filed the ticket; surveyor when no role did | The same |
| `surveyor` (records from before review-rounds.md) | surveyor | |
| `no_ci_job` (review-rounds.md) | surveyor | Waiving a proof is a judgement about the ticket |
| `pr_closed` | surveyor | Whether the ticket still stands |
| `nothing_built` (#124) | surveyor | The ticket is done already, or says too little to build |
| `job_failed` | flywheel | A lane that cannot go on |
| `finding_stuck` (review-rounds.md, #141) | flywheel | A finding two verifies left open: the lane cannot go on |
| `ci_failed` | flywheel | The same |
| `merge_conflict` | flywheel | The lane already tried once (contracts.md, Conductor) |
| `merge_refused` | flywheel | |
| `head_moved` | flywheel | Someone pushed to the lane's branch |
| `round_limit` | flywheel | A brake |
| `no_progress` | flywheel | A brake |
| `spend.stopped` | flywheel | A brake. The record is `spend.stopped`, not `parked`; it gets a taker and a topic the same way |
| `ci_missing` | switchyard | CI did not start: tooling |
| `pass_failed` | switchyard | The conductor itself failed three times: a defect in yard or its host |
| `workflow_edit` (identities.md) | The first role in config order that holds the `workflows` grant; `owner` when none does | Only a holder can push the change; with no holder, only the owner can |

The table is the default. A role's `parks` list in config (roles.md section 1) moves a reason to that role; when two roles list one reason, config load fails naming both. So a reason is never on no list and never on two.

When `parked` is appended, in the same transaction, `yardd` opens a topic to the taker:

| Field | Value |
|---|---|
| Kind | `park`, a new post kind, from `yardd` to the taker |
| Body | The ticket and its title, the reason, the step, `seen`, the log paths, how many times this ticket has parked with this reason, and the commands that end it (`yard unpark`, `yard answer`, `yard settle`, `yard close`) |
| Owes | The taker, until the ticket is unparked or closed |
| Closed | By `yardd`, in the transaction that appends `unparked` or `close.requested`, with a `closed` post naming who did it |

So the board's "who owes" answers "what is stuck and on whom" with no new view, and a role's activation on a park (roles.md R5) has a topic as its subject from the start. Before R5 is built, the topic reaches a long role session through `yard wait`, like any post.

`yard status` lists parked tickets with reason, taker and age (#182). `GET /api/status` gains `parked[]` with the same fields.

Rejected: an `alert` to flywheel for every park (the first form of #182). Flywheel would forward most of them, and the board would not show who owes. Rejected: the conductor choosing the taker. The routing would then be code in each step, and a new park reason could ship with none.

## 3. No lane agent

Spec 4.4 gave every park that does not wait on an edge to a lane agent: a model session that "repairs the situation and reruns the conductor, or escalates to the roles". It is removed, with its glossary line.

Why:
- A repair that recurs and is mechanical belongs in the conductor (spec 4.4's own rule), and the ones seen so far went there: a merge conflict goes back to the lane once, a failed check merges main before a rerun, a job that never reached a model is started again.
- What is left after those is judgement: is the ticket still wanted, is the finding right, is the tool broken. That is a role's work, and a role already has the ticket's history, its decisions and its lessons in its brief. A lane agent would start with none of them.
- A session whose task is "repair whatever is wrong" has no done-when and no check, which is the kind of job that runs long (review-rounds.md, Evidence).

What a role does with a park, all of it existing commands:

| Move | Command |
|---|---|
| Send the lane back with guidance | `yard unpark <ticket> --note <text>` (#109): the note reaches the next job's brief and the PR body |
| Settle a question or a finding | `yard answer`, `yard settle`, `yard unpark --ruling` |
| Lift a brake | `yard ack` then `yard unpark` for `round_limit` (the acknowledgement alone leaves the ticket stopped); `yard unpark` for `spend.stopped` and `no_progress` |
| Give up | `yard close` |
| Hand it to another role | `yard park move <ticket> --to <role> --why <text>`: appends `park.moved`, closes the park's topic with a `closed` post from `yardd` that names the new taker and the reason, and opens a new `park` topic to that role whose body adds the old topic's id. A topic stays between two names, as the board requires |

A park that needs code no lane can write, such as a fix to yard itself, becomes a ticket the role files, with the parked ticket blocked on it.

UNVERIFIED: that a role activation clears a `job_failed` or `ci_failed` park as often as a session in the worktree would. The measure is in section 5.

## 4. A park nobody acts on

| Rule | Detail |
|---|---|
| Stale | A park whose topic has no post from its taker for `[parks] stale_hours` (default 4) |
| What happens | One `alert` post to `owner`, naming the ticket, the reason, the taker and the age. Not repeated for that park |
| With activations (R5) | An activation on a park that ends unsettled twice already alerts the owner (roles.md section 3); the stale rule covers a taker that never started |
| A parked ticket and its lane | A parked ticket does not take a lane (#131), so a stale park costs a ticket's time and no capacity |

## 5. What to measure

`GET /api/rounds` (review-rounds.md) gains, over its window:

| Field | Meaning |
|---|---|
| `parks[]` | Per reason: count, median and 90th percentile time from `parked` to `unparked` or close, and the share that parked again with the same reason |
| `waits[]` | Per condition: times opened, total time open, most tickets held at once |
| `unassisted` | Tickets merged with no `parked` and no `spend.stopped` record, and no write by a person or role between claim and merge, of all merged |

`unassisted` is the number the project exists to raise. It is reported on the System tab beside the rounds table.

## Contract changes

| Where | Change |
|---|---|
| spec.md glossary | Remove "lane agent" |
| spec.md 4.4, "Leaving the common path" | Replace "Any other park gets a lane agent ..." with: every park has one taker, a role (this document); a condition that clears by itself is a wait |
| contracts.md Events, `parked` | Adds `for` |
| contracts.md Events | New `park.moved` (`from`, `to`, `by`) |
| contracts.md Board | New post kind `park`, written only by `yardd`, from `yardd` to the taker, and a topic root beside `question` and `note`. `yardd`, its author, closes the topic on `unparked`, `close.requested` or `park.moved`. The two-party rules are unchanged |
| contracts.md Service | Wait conditions, their alert and clearing note, `[waits] alert_after_minutes` and `ci_minutes`; `[parks] stale_hours` |
| roles.md section 1, `parks` | A reason on no role's list takes the default of section 2; two roles listing one reason fail config load |

## Tickets

Each is filed by the coordinator. #182 is replaced by P1 and P2; #131 and #175 stand as filed.

### P1. A park has a taker and a topic

Done when:
- [ ] The store call that appends `parked` or `spend.stopped` sets `for` from section 2's table and the roles' `parks` lists, and opens a `park` topic to that role in the same transaction; `unparked` and `close.requested` close it.
- [ ] Config load fails when two roles list one reason, naming both.
- [ ] `yard park move <ticket> --to <role> --why <text>` appends `park.moved`, closes the topic and opens a new one to the new taker; refused for a ticket that is not parked.
- [ ] `yard status` and `GET /api/status` list parked tickets with reason, taker and age.
- [ ] `contracts.md` and `spec.md` carry the lines above; the glossary's "lane agent" is gone.
- [ ] Tests: each reason in the table, `finding_stuck` included, parks to its default taker; `workflow_edit` goes to the first grant holder in config order of two, and to `owner` with none; a reason on a role's list goes to that role; a ticket filed by flywheel with a `questions` park goes to flywheel; unpark closes the topic.

### P2. Wait conditions and their one alert

Depends on: #175.

Done when:
- [ ] `yardd` keeps a record per condition (`github`, `host:<name>`, `main:<repo>`, `ci:<repo>`), opened and closed as in section 1.
- [ ] One `alert` to the condition's role after `[waits] alert_after_minutes`, with the count of tickets waiting; a condition that closes after its alert writes the clearing `note`, and one that closes before it writes nothing.
- [ ] `yard status` and `GET /api/status` list open conditions.
- [ ] Tests on the fake clock and fake `GitHub`: twenty tickets waiting on an outage for an hour give one alert and no park, and its end one note; an outage of ten minutes gives no post; a ticket waiting 61 minutes on one head's checks opens `ci:<repo>` with its alert.

### P3. A stale park reaches the owner

Depends on: P1.

Done when:
- [ ] A park with no post from its taker for `[parks] stale_hours` posts one `alert` to `owner`; a `park.moved` restarts the clock.
- [ ] Test on the fake clock: one alert at 4 hours, none at 8; none when the taker posted at 3.

### P4. Parks, waits and unassisted merges in the rounds report

Depends on: P1, P2, review-rounds.md RR6.

Done when:
- [ ] `GET /api/rounds` returns `parks[]`, `waits[]` and `unassisted` as in section 5, and the System tab shows them.
- [ ] Test: a store with three merged tickets, one parked once and one unparked by a role's note, gives `unassisted` 1 of 3; a fourth, stopped by `spend.stopped` and unparked, is not counted as unassisted.
