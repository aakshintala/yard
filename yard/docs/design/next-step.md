# One function decides a ticket's next step

Status: a proposal for t-3205.
Nothing here is built, and nothing changes until the owner has read it.
Source read: `4af867212`.
Functions named under "Today" exist at that commit; `decide`, `assign`, `Known`, `Next` and the names inside them are proposed.

## 1. The problem and the answer

What a ticket does next is decided by the conductor, the service and the dispatcher together.
Of recent changes to them, 52%, 48% and 47% were bug fixes, against 42% across yard (the ticket's figures).

Yard already has a pure core.
`place(shape, facts, pr)` in `values/src/values/position.rs` turns the kept record and one pull request read into a `Position`: run a step, wait, park or finished.
The trouble is what surrounds it.
`Conductor::drive` changes its answer in about fifteen places.
Each step's own code decides again, after reading the store, the clock, git or GitHub.
The dispatcher decides separately whether the ticket may run at all.
No test can ask "given all this, what happens?"
without running those parts.

The design:

1. **`decide(&Known) -> Next`** answers for one ticket.
   It absorbs `place` and every later change to its answer.
   It is not a second reading of the record beside `place`.
2. **`assign(&Yard) -> Vec<Grant>`** stands beside it and answers across tickets: who goes first, and on which machine (section 5).
3. The conductor, dispatcher and service become the hands: they gather facts, carry out the answer and record what happened.
4. The checks made at the moment of writing stay (section 6).

**For the owner to settle** when reading this: the two functions (section 5), the first interface (section 7), and the agreement needed to switch (section 8.3).

## 2. Where it is decided today

Paths are under `yard/src/` unless they start with `values/`.
"Drive" is `conductor/drive/`.
The last column says where the decision goes: **D** `decide`, **A** `assign`, **G** a guard that stays, **H** the hands (a fact is gathered or an answer carried out).

### 2.1 Steps

| File | Functions | What they decide | To |
|---|---|---|---|
| `values/src/values/position.rs` | `place`, `next_step`, `judge_ci`, `judge_checks`, `head_moved` | The step, wait or park the record and pull request give, in a fixed order of precedence | D |
| `values/src/values/pipeline_history.rs`, `values/src/values/pipeline.rs` | `walk` | The first pipeline node not shown as done | D |
| `values/src/values/position/group_parks.rs` | the module | Parks of a group's members | D |
| `conductor/drive.rs` | `run`, `drive` | One pass per ticket; the changes around `place`: access only, claim, stale head, missing checks, merge hold, moving head, cancelled run, blockers, lane taken back; which port errors are waits | D, H |
| Drive `dispatch.rs` | `step_as`, `placed_park`, `job_node`, `step_job` | Each step's last checks, which may answer with another step, a wait or a park | D, H |
| Drive `steps.rs`, `steps/build.rs`, `steps/check.rs`, `steps/fix.rs`, `steps/review.rs` | `build_step`, `diagnose_step`, `check_step`, `rerun_ci_step`, `merge_main_step`, `ci_failed`, `ci_ended_on_red_main`, `fix_step`, `verify_step`, `review_step`, `placed_review`, `recover_placed_merge`, `defer_for_red_main` | What a step's result leads to | D, H |
| Drive `questions.rs`, `plan_steps.rs` | `questions_step` and the plan steps | Whether questions or a plan stop the ticket | D, H |
| Drive `group_run.rs`, `group_check.rs` | `step_or_group`, `run_group`, `group_park`, `group_check_failed`, `judged_without_fix` | Which members of a group run, and what a member's failure does | D, H |
| Drive `pr.rs`, `move_head.rs` | `relocate`, `unparked_head`, `unrecorded_head`, `due`, `move_head`, `move_head_first` | Whether the branch head must be adopted or moved before the step | D, H |
| Drive `verify_resume.rs`, `pick.rs`, `model_pin.rs` | `verify_plan`, `lane_plan`, `needs_yardd`, `pick`, `fill_pick` | Fresh, new or resumed session; which model; whether `yardd` must run it | D; the model stays in `pick` (section 3.4) |

### 2.2 Continuous integration, local checks and red main

| File | Functions | What they decide | To |
|---|---|---|---|
| Drive `wait_ci.rs`, `ci_verdict.rs` | `wait_ci_step`, `with_verdict`, `decide` | Whether CI is pending, passed or failed once yard's own verdict is laid over it | D |
| Drive `ci_fix.rs`, `fix_ci.rs`, `ci_repeat.rs`, `cancelled_run.rs` | `ci_fix_or_park`, `fix_ci_step`, `flake_rerun`, `request_rerun`, `fix_first`, `repeated`, `rerun_cancelled` | Fix, rerun or park on a CI failure | D, H |
| Drive `fix_cancel.rs` | `cancel_for_fix`, `requeue_for_fix` | Cancelling runs a fix has made useless, and asking for them again | D, H |
| Drive `checks.rs`, `check_repeat.rs` | `local_fix_first`, `rerun_pass_failed`, `rerun_pass_parks`, `check_ended`, `check_failed`, `unchanged_park`, `mains_failure`, `no_merge_fixes`, `unnamed_too_often` | What a failed local check leads to | D |
| Drive `repair.rs` | `repair`, `repair_merge`, `red_main`, `check_main_red`, `main_red_wait`, `placed_after` | Whether to repair, or wait for main | D |
| Drive `host_checks.rs`, `quarantine.rs` | `host_checks`, `host_check_completed`, `host_check_failed`, `quarantine_gate` | A host check's part in the CI wait and the merge | D, H |
| `dispatcher/main_read.rs`, `dispatcher/main_fix.rs`, `dispatcher/release.rs` | `keep_main`, `file_main_fix`, `decide` | Whether main or a release run is red, and the ticket that fixes it | H; the result is an input |

### 2.3 Retries and limits

| File | Functions | What they decide | To |
|---|---|---|---|
| Drive `run_job.rs` | `run_job_read`, `start_job`, `ended_job`, `retry_chain`, `retried`, `hit_limit`, `by_handoff`, `wait_failed`, `end_lost`, `check_superseded`, `stopped_unstarted`, `finish_stopped`, `start_or_park_stopped`, `start_or_resume`, `start_fresh` | What a job's end means: accept, retry, resume, wait or park | D, H |
| Drive `gave_up.rs`, `context_full.rs`, `lost_hub.rs` | `gave_up_entry`, `gave_up_move`, `park_by_handoff`, `context_retry`, `wait_for_hub`, `park_hub_down` | The retries with rules of their own | D |
| Drive `slot_wait.rs`, `dispatch_stop.rs` | `continue_slot_wait`, `end_slot_wait`, `blocked_on_slots`, `dispatch_failed`, `dispatch_went_on` | Whether a lack of build slots or a failing dispatch is a wait, and when it ends | D |
| Drive `mac_only.rs` | `to_mac` | Moving a job that can only run on the Mac | D says the need, A the machine |
| `dispatcher/passes.rs` | `pass`, `count_error`, `unread_failed`, `out_of_quota`, `stands_down` | When a failed pass runs again, and the error that parks it as `pass_failed` | D |
| `values/src/values/limits.rs` | `Limits` | The limits' values | input |
| `store/dispatch_stops.rs`, `store/overrides.rs` | `dispatch_failed`, `dispatch_stopped`, `resume_dispatch`, `spent_retry`, `refused_twice` | Counted stops and spent retries | input |

### 2.4 Review rounds

| File | Functions | What they decide | To |
|---|---|---|---|
| `values/src/values/rounds.rs`, `values/src/values/supersede.rs` | `starting`, `starting_admitted`, `past_max`, `during`, `supersede` | Round alerts, the last round, which review replaces which | D |
| `store/round_alerts.rs` | the module | The alert after an append | H |
| Drive `conditions.rs` | `gated`, `asked_again` | Whether trust in reviews changed during a step | G |
| Drive `pr.rs` | `check_second_review`, `tier` | Whether a second review is still owed | D |
| `conductor/review_gate.rs`, `store/review_trust.rs` | `shared`, `alone`, `trust_on`, `review_trusted`, `review_epoch`, `order_review`, `record_receipt`, `record_review_post` | Whether a review may count | G; the epoch is an input |

### 2.5 Parks and unparks

| File | Functions | What they decide | To |
|---|---|---|---|
| Drive `conditions.rs` | `append_park`, `park_ci_missing`, `track_conditions`, `track_quota` | Writes a park only if the record still supports it; when missing CI is a park | D, G, H |
| Drive `run_job.rs`, `amend.rs`, `filing.rs` | `park_blocked`, `answered_park`, `ci_missing_cause`, `tools_halt`, `branch_missing`, `unusable` | Parks from a job's own end, and their wording | D, H |
| `dispatcher/passes.rs` | `park_here`, `park`, `park_failed`, `park_stopped`, `brake`, `brake_noting`, `sweep_conflict` | Parks made outside the conductor: errors, spend, conflicts | D |
| `dispatcher/fit.rs` | `end_harness_waits`, `end_fit_parks`, `fit_of`, `stop_target`, `stop_again` | Parks and stops for want of a machine that fits, and their end | D for the park, A for the fit |
| `cli/park.rs` | `unpark_command`, `settle_command`, `unpark_override`, `diagnose_again_refusal`, `check_unpark_flags` | A role's unpark, and what it allows next | H; its record is an input |
| `store/park_until.rs`, `store/stale_parks.rs`, `store/park_offers.rs` | `check_until`, `meet_until`, `meet_job_ended`, `settle_untils`, `alert_stale_parks`, `park_offer` | Parks that end on a condition; parks nobody acts on | D for the end, H for alerts |
| `values/src/values/admission_history.rs`, `store/admission.rs`, `values/src/values/admission.rs` | `stopped`, `placed`, `forgotten`, `saved_given_up`, `standing` | Stopped, waiting, released or taking a lane: a second reading of the same events | D |
| `conductor/adopt.rs`, `service/live_lanes.rs` | `adopt`, `pass_through`, `pass_on` | Continuing from a role's commit or decision | H; its record is an input |

### 2.6 Holds, blockers, claims and closing

| File | Functions | What they decide | To |
|---|---|---|---|
| Drive `conditions.rs` | `blocked_start`, `hold_claim`, `recorded_facts` | Whether blockers stop the next job; whether this pass holds the ticket | D, G |
| `store/claims.rs` | `blocker_stops`, `blocker_allows_pass`, `job_under_way`, `claim`, `claim_for_close`, `renew_claim_for_work`, `stopped_by_owner`, `while_held` | The same questions, asked again in the write | G |
| `store/tickets/holds.rs`, `store/tickets/order.rs` | `hold`, `clear_hold`, `is_held`, `block`, `unblock`, `open_blockers` | A hold or blocker set or ended | H; input |
| `store/merge_holds.rs`, `service/hold.rs`, Drive `pr.rs` | `set_merge_hold`, `merge_hold`, `merge_through`, `marked`, `refuse_held`, `check_merge_hold` | Whether merges wait: for this ticket, or for the repo while main or a release is red | D, G |
| `store/tickets/close.rs`, Drive `close.rs` and `dispatch.rs`, `dispatcher/gone_close.rs` | `request_close`, `close_requested`, `closed_on_main_while_waiting`, `close_if_on_main`, `after_merge`, `close_without_repos` | A close, which goes past most waits | D, H |
| `cli/stop.rs`, `service/server/commands.rs` | `stop_jobs`, `record_lane_stop`, `stop_lane`, `resume_command`, `move_command` | A role's stop, resume or move | H; input |
| `dispatcher/upkeep.rs`, `dispatcher/host_label.rs` | `clear_access_only`, `mark_asked` | Repo access and a mark for a host | H; input |

### 2.7 Merge

| File | Functions | What they decide | To |
|---|---|---|---|
| Drive `merging.rs` | `merge_lock`, `ci_covers_merge`, `merge_main_before_rerun`, `merge_main_recording`, `merge_check`, `start_merge_repair`, `append_merge_resolved`, `read_pr`, `judge_stale` | Whether the head may merge, or main goes in first | D, G, H |
| Drive `overlap.rs` | `overlap_gate`, `overlap_holds`, `settle_overlap` | Whether a ticket ahead changes the same files | D, over a fact from A |
| Drive `close.rs`, `store/merge_holds.rs` | `begin_merge`, `placed_since` | The last check before the call | G |
| Drive `merge_readback.rs` | `send_merge`, `merge_result`, `read_back_merge` | What an unclear answer from GitHub means | D, H |
| `dispatcher/merge_stall.rs`, `dispatcher/passes.rs` | `merge_ready`, `gate_pending`, `merge_turn`, `merge_wait_stands`, `end_merge_waits` | When a ticket waiting to merge runs again, and whose turn it is | D, A for the turn |

### 2.8 Waiting for a machine, and order

| File | Functions | What they decide | To |
|---|---|---|---|
| `dispatcher/launch.rs` | `launch` | Which tickets get a pass this tick | A |
| `dispatcher/admits.rs` | `admission`, `admit` | About twenty refusals in order, from deploying to job cap | D for those about the ticket, A for those about room |
| `dispatcher/hosts.rs`, `dispatcher/placement_pressure.rs` | `caps`, `serves`, `mark_bars`, `pinned`, `place_ready`, `placement`, `choose` | Which hosts may take it, and which does | A |
| `dispatcher/moves.rs`, `dispatcher/fix_first.rs` | `move_for_own_work`, `move_waited`, `move_slot_waited`, `move_target`, `evict_for_fixes`, `end_evictions` | Moving a ticket, or taking its lane for a fix | A |
| `dispatcher/urgent.rs`, `dispatcher/reserve.rs`, `dispatcher/wip.rs`, `dispatcher/share.rs`, `dispatcher/waits.rs`, `dispatcher/own_work.rs` | `may_go`, `keep_slot`, `held_from`, `lane_wanted`, `held`, `exempt`, `next`, `order` | Reserved lanes, work in progress, fair shares, the order of waiters | A |
| `store/tickets/order.rs` | `effective_priorities`, `ready_ordered`, `ready_list` | Priority through blockers | input to A |
| `dispatcher/watch.rs` | `next_step`, `next_needs_build_slot`, `stall`, `churn` | A guess at the next step, to see what it needs | D |
| `dispatcher/passes.rs` | `take_lane_back`, `admitted_row`, `write_wait`, `record_wait` | A lane given up during a wait, taken back | A, H |
| `service/gate/slots.rs`, `service/gate/gated.rs`, `service/gate.rs` | `take_job`, `past_a_limit`, `claim`, `launch_pause`, `still_held`, `start_within`, `launch`, `job_ask_of`, `fixes_red_main` | Whether a build or job slot is free at the start | G; the ask comes from D |

### 2.9 Restarts

| File | Functions | What they decide | To |
|---|---|---|---|
| `service/pass.rs` | `reserve_at_start`, `reserve_unfinished`, `restore_run_holds`, `end_lost`, `dequeue_stopped` | Which jobs under way keep their slot, and which are lost | H; the result is an input |
| `service/daemon.rs`, `service/dead_holds.rs` | `drop_if_unlisted`, `restart_workers`, `beat` | Slots kept for jobs whose worker has gone | H |
| `service/gate/starts.rs`, `service/stop_placed.rs` | `start`, `stop` | A stop never falls between a job's record and its start | G |
| Drive `run_job.rs`, Drive `merge_readback.rs` | `start_job`, `read_back_merge` | A job or merge left by an earlier pass is picked up, not repeated | D, H |
| `dispatcher/hosts.rs` | `restore_slot_places` | Places in the queue after a restart | H |

### 2.10 What the list shows

- **The same question is asked in several places.**
  Blockers are judged in `admission`, in `blocked_start` and in the job's reservation.
  A merge hold is judged in `drive`, `step_as`, `begin_merge` and the service.
  The first two of each can disagree with the third only by mistake.
- **One error has several meanings.**
  `drive` turns the same port errors into waits in several separate blocks.
- **Standing is a second reading of the record.**
  `admission_history` scans events for what `place` also knows.
- **Backoff is outside the record.**
  The time a ticket may be tried again (`not_before`) lives only in the dispatcher's memory, so a restart forgets it.
  The error count is kept twice: in memory, and as stored runs that `stored_errors` counts; `count_error` takes the larger.

## 3. The inputs

`Known` is one plain value about one ticket.
The function reads no store, clock, file or network, and draws no random number.

### 3.1 Every fact says how it is known

```rust
pub enum Fact<T> {
    /// Nobody has looked in this pass.
    NotRead,
    /// Read at `at`, about `of` (a head commit, a base commit, a job).
    Read { value: T, of: Subject, at: Timestamp },
    /// Looked, and could not learn it.
    Failed { why: ReadError, at: Timestamp },
}
```

Three rules cover every outside fact:

1. **Missing is never good news.**
   `NotRead` never counts as "no failure" or "no hold".
   If the answer depends on it, the answer is `Next::Read(which)`.
2. **Stale is `NotRead`.**
   A fact about another head, base or job than the record's is treated as not read.
   So is one older than its limit, measured against `now`.
3. **Failed is a wait.**
   The error's kind sets the wait: a rate limit gives the time asked for, a host that is down gives `HostDown`, no answer to a write gives a read back.
   Only the counted error limit makes it a park.
   This one table replaces the separate copies in `drive`.

### 3.2 The list

| Input | Plain value | Supplied by | Missing | Stale |
|---|---|---|---|---|
| Kept state | `Facts` and the park continuation, with the last event's number (`ticket-state.md`, section 1) | `Store::kept` | The strict read refuses; no decision, the ticket shows as unreadable as today | Cannot be used: the strict read refuses a state behind its events. A later event is caught by the guard (section 6) |
| The ticket | Kind, tier, labels, milestone, pipeline, text version | Store, same database snapshot | No decision: a broken record | As above |
| Claim | Holder, its generation, expiry | Store, same snapshot | "Not claimed": `Claim` once there is room (section 4.1) | Expired against `now` is not claimed |
| Holds, blockers, merge hold, close and stop requests | Lists, each with who and why | Store, same snapshot | An empty list is a real answer; a failed read is no decision | Read again in the write |
| Review trust | The current epoch and the head it trusts | `Store::review_epoch`, same snapshot | Nothing is trusted: no approval, no merge | Read again under the review gate |
| Jobs | Each open or newly ended job: key, kind, node, commit, session, end and its form | Store, and the runner through the service | An open job whose runner has not answered is `NotRead`: read it, never start another | A result for another commit is set aside |
| Settings | Limits, pipeline, repo rules and review rules as resolved values, with the reload they came from | `config`, once per pass | Cannot be: a load without them fails | A pass keeps what it began with, as today; the next uses the new ones |
| Time | `now`, one value for the whole decision | The caller's clock | Cannot be: required | A decision is used at once or made again. If the clock goes backwards, a wait ends no earlier than recorded |
| Pull request | `Fact<PrRead>`: state, head, base, mergeable, checks | The code host, through `read_pr` | `Read(Pr)` when a pull request exists | Head differs from the pushed commit: `Read(Ancestry)`, then adopt, wait or park |
| Branch and worktree | `Fact` each: local head, remote head, ancestry, changed files, workflow edits, size | Git, on the ticket's host | `Read(...)`, or `Wait(HostDown)` | Tied to a head; a new head makes it `NotRead` |
| Merge check, overlap | `Fact`, about a head and base pair | Git; the tickets ahead come from the store | `Read(...)`, only at the merge or a conflict | Either commit has moved: `NotRead` |
| Main and release | Green, red, running or unknown, with the commit and the fixing ticket | `keep_main` and `release.rs` in the dispatcher | A failed read leaves the last state read standing, as today (`dispatcher/main_read.rs`; `order.md` for a release). With no state read yet it is unknown: not called red, but no merge the repo's rule holds goes through | No age limit, as today: the last state stands, and `at` shows its age |
| Host checks, quarantine, CI verdict | `Fact`, about a head | The conductor's gatherers | `Read(...)` | Another head: `NotRead` |
| Models | For the job kind: the first usable model, or `NoModel`, or quota until a time | `pick` (section 3.4) | `Read(Model)` before a model job | Past the quota's reset time: `NotRead` |
| Room | `NotAsked`, `Granted { host, holds }`, `Refused(why)` or `Leave { to }` | `assign` | `NotAsked`: the answer is `Ask(need)` | A grant names its tick and claim; a later claim or a host no longer connected makes it `NotAsked` |
| Yard's own state | Deploying, paused, repo paused, access only | The service | Required | Read again by the start gate |

### 3.3 Two facts that must first be kept

The function has no memory, so what it needs must be in the record or a table:

- **The next try after a failed pass.**
  `not_before` moves from the dispatcher's memory to a small row per ticket, so a restart no longer tries the ticket early.
  This is the one behaviour the design would change; it ships in its own ticket and shows as an expected difference until then.
  The error count already survives a restart when the pass left a stored run; `decide` is given that count.
  An error before any run starts (`unread_failed`) is counted only in memory, so the row holds that count too.
- **What a rule was spent on.**
  The kept state must hold every retry's rule, job kind and commit.
  Where a helper scans events for that today, the fact joins the projection (section 9).

### 3.4 What stays outside as a function of its own

`pick` keeps choosing the model: it depends on quotas shared by all tickets, and `models.md` owns its rules.
`decide` says which kind of job is wanted and whether the session is fresh, new or resumed; `pick`'s answer comes back as an input.
The words of a park or brief are also written outside: `decide` returns the reason and the facts it rests on, and the hands render them.

## 4. The results

A closed list.
A new result is a new variant, so the compiler shows every place that must handle it.

```rust
pub struct Decision {
    pub next: Next,
    /// The rule that gave the answer: a closed enum, for tests and records.
    pub because: Rule,
    /// What the answer rests on (section 6).
    pub given: Given,
}

pub enum Next {
    /// Learn one fact, then ask again.
    Read(FactKind),
    /// Ask `assign` for room, then ask again.
    Ask(Need),
    /// One act on the ticket.
    Do(Act),
    /// Nothing to do until `until`, or until a named fact changes.
    Wait { step: Step, on: Wait, until: Option<Timestamp>, lane: Keep },
    /// Someone must act.
    Park(ParkReport),
    /// An open park's condition is met.
    Unpark(Release),
    Finished,
}
```

| `Act` | Replaces |
|---|---|
| `Claim`, `GiveUpClaim` | `Step::Claim`; the claim changes in `drive` |
| `StartJob { kind, node, session, round }` | The starts for questions, diagnose, plan, plan verify, build, check, command, review, fix, verify and merge repair |
| `TakeUpJob { job }` | Continuing a job an earlier pass left |
| `AcceptResult { job }` | Recording a finished job's result |
| `StopJobs { which, why }` | Stops for a close, a park, a merge or a replaced check |
| `AdoptHead { head }`, `MoveHead { to }` | `relocate`, `judge_stale`, `move_head` |
| `MergeMain` | `Step::MergeMain`, and the merges before a push or rerun |
| `Push`, `OpenPr`, `MarkReady` | The same steps |
| `RerunCi { runs }`, `CancelCi { runs }` | `Step::RerunCi`, `rerun_cancelled`, `cancel_for_fix` |
| `Approve { head }` | The review status posted before a merge |
| `Merge { head, base }`, `ReadBackMerge` | `Step::Merge` and its recovery |
| `Close` | `Step::AfterMerge` |

Notes on the list:

- `Wait` and `ParkReason` are today's enums in `values/src/values/step.rs`, unchanged.
  Pages, alerts and briefs keep their words.
- `Step` stays the pipeline's vocabulary, and a wait still names its step.
  `WaitCi` and a `park` node become a `Wait` and a `Park`.
- `Need` says what a start requires: a lane, a job slot, a build slot, any host rule (a label, the Mac only, the host holding the worktree), and whether it is a fix of a red main.
  It never names a chosen machine.
- `Keep` says whether the lane is held or given up during the wait, which `admission` infers today from the wait's text.
- One act at a time.
  A group's independent members are the exception: `StartJob` may name several nodes, in pipeline order.

### 4.1 Order of the rules

Today's precedence is spread over `drive`, `place` and `admission`.
In `decide` it is one list, in four stages.
Each stage is a pure function of its own, and `decide` only calls them in turn.
The first rule that applies answers.

**Standing**: may this ticket act at all?
It needs nothing from outside yard's own state.

1. Finished, or access only.
2. Yard or the repo is paused, a deploy is unconfirmed, another holder has the claim, or a stopped job has not ended: `Wait`.
   A close waits for these too.
3. **A close in force** goes on to the work stage, past rules 4 to 6.
4. An open stop or park: `Unpark` if its condition is met, otherwise it stands.
   The error limit parks here.
5. A hold, a mark that roles work the ticket by hand, or an open blocker on a ticket with no pushed head and no job under way.
6. The time of the next try has not come.
7. The spend limit.
   It binds a close too, as today.

**Work**: what is the next act?
It proposes; it carries nothing out.

8. A merge sent with no answer: `ReadBackMerge`.
9. A close in force, or a pull request already merged: stop jobs, then `Close`.
10. A job under way or newly ended: take it up, read it, accept it, retry it, or park.
11. No progress.
12. A head that moved, or a pipeline that changed.
13. The step from `place`, with CI, local checks, red main, repairs and rounds worked in.
    At the merge step this includes the merge hold, the second review, host checks and overlap.

**Permit**: may the proposed act go now?

14. An open blocker: no new job without a pushed head, and no merge.

**Supply**: does it have what it needs?

15. Model, then room, then the claim.
    A close needs a claim and its host, but passes the lane caps, reserved lanes, the open pull request limit, the work in progress limit and the host's guards.
16. The act.

**A close in force** is what `close_requested` (`store/tickets/close.rs`) returns today, and pipeline.md and parks.md (t-895) own the rule.
A park from before the request, or a later park from ordinary work, does not end it: rule 3 comes before rule 4, so a parked ticket that is asked to close closes.
These do end or suspend it, and then rule 4 applies:

| After the request | Effect |
|---|---|
| The close's own park, at `after_merge` | Ends the request, even once unparked; a new request is needed |
| The same with reason `workflow_edit` | Suspends it while the park is open; its unpark lets the close go on |
| The owner's Stop | Ends the request, even once unparked |
| The ticket is reopened | Ends the request of the earlier run |

`Known` carries the request as one value, `Close::None`, `InForce` or `Suspended`, so no rule works it out again.
Ticket 1 has a test for each row, and for a park before the request.

The replay (section 8.1) tests this order.
Where today's code has another order for a real ticket, today's order wins, unless a ticket is filed to change it.

## 5. Choosing a machine and the order between tickets: a second function

**Settled: a second pure function beside the first.**
`assign(&Yard) -> Vec<Grant>`.

| | `decide` | `assign` |
|---|---|---|
| About | One ticket | Every ticket that wants room, and every host |
| Input grows with | That ticket's own state | Open tickets times hosts |
| Runs | At each point of a ticket's pass | Once a tick, or when room frees |
| Right answer means | Follows the rules | Follows the rules, and is fair over time |
| Typical bug | A wrong step or an endless wait | A starved ticket, an idle host |

Why not one function: whether ticket A gets the last lane depends on B's priority, the repo's share and the lanes kept back for urgent work.
One function would need every ticket's facts to answer for one, and each step rule's test would need a yard around it.
A change of B would also make A's decision out of date, so guards would refuse good work all day.

Why not leave it in the dispatcher: 47% of its changes were fixes too, and its rules are as hard to test.
`share.rs` is already pure.

How they meet:

1. `decide` answers `Ask(need)`.
   The need is kept with the ticket's wait.
2. `assign` takes all needs, the order's inputs (`order.md`), hosts with their caps, room in use, marks, connection and pressure, and `now`.
   It returns, for each ticket, `Granted`, `Refused(why)` or `Leave { to }`.
3. That comes back to `decide` as `room`.
   A refusal becomes `Wait` with today's reason.
   `Leave` becomes stopping, saving and moving, by the ticket's own rules: `decide` may answer that a merge under way finishes first.

So one function still says what every ticket does, including "waits for a machine", and `assign` never changes a ticket.

`admission`'s refusals divide by one test: *would the answer change if this were the only ticket in yard?*
If not, it is `decide`'s: paused, claimed, stopped, held, blocked, spend.
If so, it is `assign`'s: lane cap, reserved lanes, repo lanes, open pull requests, work in progress, job cap.
Host facts such as a full disk are `assign`'s, since they are about a machine.

`assign` handles missing facts by the same rules.
A host whose worker has not reported is not a candidate.
An unread memory or disk guard refuses new work there, as `Unread` does today.
If no candidate is left, the refusal names the host condition.

## 6. Guards at the moment of writing

A decision is advice until it is written.
Between the two, a role may park the ticket, a reviewer may lose trust, or main may move.
These guards stay:

| Write | Guard that stays | Refuses when |
|---|---|---|
| Any write in a pass | `while_held` (`store/claims.rs`) | The claim is lost or a stop has been asked for |
| A park or an event that depends on the record | `append_held_if` (`store/events.rs`), as `append_park` uses it | The record no longer supports it |
| **A job start** | `append_held_at_start`, `reserve_job`, `reserve_review_job` (`store/runs.rs`), then `Starts` (`service/gate/starts.rs`) and the slot gate | Ticket text changed; a blocker appeared; a job is already open; the ticket was placed since; a stop crossed the start; no slot |
| **An approval** | `ReviewGate` shared around the post, `gated`, `record_post`, which reads the review epoch again as it records the post | Trust was withdrawn, the epoch moved, or the head is not the one reviewed |
| **A merge** | The merge lock; `begin_merge` (`store/merge_holds.rs`); main read again under the lock; GitHub's own check that the head is unchanged | Another merge holds the lock; a hold, blocker or placement appeared; the review epoch moved; main moved; the head moved |
| Push | The expected remote head | Someone else pushed |

### How a decision on old facts is refused

Each decision carries `given`: the last event's number, the claim's generation, the review epoch, the ticket's text version, and the head and base it used.

In the write transaction, the guard reads those again.

- **All the same:** also read holds, blockers and stops, which may change without an event.
  If they are the same, write.
- **Something differs:** build `Known` again from the rows in this transaction, keep the outside facts, and run `decide` again.
  If the answer has the same `next`, write it.
  If not, write nothing, return `Refused(old, new)`, and the pass starts again from a fresh read.

A comment or label therefore does not throw work away, and a hold or park always does.
The function is pure and needs no input beyond the rows, so it can run inside the transaction.
That is not possible with today's code.

Limits of this:

- An outside fact cannot be read again inside a transaction.
  The guards at the outside system stay for that: the head pinned in the merge call, the expected head in the push.
- An outside act is recorded before it is sent (`MergeSent`), so a crash leaves a question to read back, not a second act.
  `open-findings.md` lists the known gaps; this design closes none of them.
- Three refusals in a row for one ticket give a wait until the next tick, and a count that is reported.
  It never spins.
- A guard checks the decision; it does not choose another.
  A guard that would pick a different step belongs in `decide`.

## 7. Two interfaces compared

**A.
A question over everything known.**
`decide(&Known) -> Decision`.
It keeps nothing.
If a needed fact is `NotRead`, it answers `Read(fact)`.
The caller loops: gather, ask, act, record.

**B.
A machine that is fed events.**
`step(State, Input) -> (State, Vec<Effect>)`.
It holds its own state.
Each thing that happens (job ended, pull request read, timer fired) goes in once, and effects come out for the hands to run.

The same case in both, a CI failure while main is red:

```text
A  decide(record at wait_ci, pr NotRead)            -> Read(Pr)
   decide(..., pr: failed x, main NotRead)          -> Read(Main)
   decide(..., main: red, same test, fixed by T)    -> Wait(MainRed), lane given up

B  step(WaitingCi, PrRead(failed x))    -> (JudgingFailure{x}, [ReadMain])
   step(JudgingFailure{x}, MainRed(T))  -> (WaitingMain{T}, [GiveUpLane, SetTimer])
```

| | A. Question | B. Machine |
|---|---|---|
| State | The event record and its kept projection, which exist | A new stored state per ticket, with a version and a migration |
| After a restart | Ask again | Load the state, then find which effects ran |
| A missed or repeated input | Harmless: the next question sees the current facts | A wrong state, unless every input is numbered and applied once |
| A fact that changes back | Seen at the next question | Needs an input for every change, including roles' edits |
| Test | One value in, one value out | A sequence for each path |
| Replay of past tickets | The record at any point is a complete input, except outside facts | Needs all past inputs in order; many were never recorded |
| Beside the old code | Ask at the same points and compare answers | Its state drifts from the old code's after the first difference |
| Moving running tickets | Nothing to convert | Each needs a state worked out for it |
| Reaction to one event | Looks at everything each time | Cheapest: looks only at the event |
| Two acts at once | Awkward: one act, or a named set | Natural: a list of effects |

**Chosen: A.**
Yard's record is already the state, and `place` already has this form.
B's gains, cheap reactions and many effects at once, matter little for a ticket that takes a step every few minutes.
B would add a second source of truth, the kind of mistake `ticket-state.md` has just removed.

A form of A that demanded every fact up front was also rejected: each tick would then read GitHub and git for every ticket.
`Read` keeps the reads as few as today.
It cannot loop for ever, because each answer in one pass must name a fact not yet read.
A test asserts that, and a second `Read` of the same fact is an error.

## 8. Moving over

### 8.1 First, replay past tickets

A test-only program takes a copy of the store.
For each closed ticket it rebuilds the state at each event, asks `decide`, and compares the answer with what the record shows happened next.

What replay can prove is limited.
The record keeps what yard did, not everything it saw: a pull request read that changed nothing, free lanes and quotas were not kept.
So each point falls in one of three classes:

| Class | Example | Compared |
|---|---|---|
| The record is enough | After a build with a clean check; after findings; a retry | Every field the record holds (section 8.2); a wait's deadline and lane are not in it, and are counted as not compared |
| A fact can be rebuilt from a later event | CI failed, as the next event names the run | The answer, with that fact marked as rebuilt |
| It cannot be known | Why a ticket waited 40 minutes for a lane | Not compared; counted and reported |

The third count is printed with every result, so a high score cannot hide a small share compared.
The store's copy stays on the box and is never a fixture: this repo is public.
Cases worth keeping become hand-written tests with invented values.

Old tickets ran under older rules.
Replay uses the pipeline and limits recorded for the ticket where they exist, and starts with tickets begun after the newest change to a rule.
A difference explained by a dated rule change is listed as such, with the change.

### 8.2 Second, run silently beside the old code

At each point where the old code settles on a step, wait, park or refusal, the pass also asks `decide` with the facts already gathered.

- The old answer is carried out.
  The new one is never acted on.
- The shadow makes no outside read.
  If `decide` answers `Read(fact)` for a fact the old code did not read, that is recorded as its own kind of difference.
- Each stage of section 4.1 is compared with its own old counterpart, on the same facts and the live answer of the stage before.
  A stage the old code did not reach is counted as *not reached*, never as agreement.
- The whole answers are compared too, where the facts for it were read.
  If every stage agrees and the whole does not, the stages are joined in the wrong order: that is a difference of its own, `order`, and it blocks every slice.
- Old and new answers are put in one form, and every field that changes what yard does is compared:

| Answer | Compared |
|---|---|
| `Read` | The fact asked for |
| `Ask` | Every field of the need |
| `StartJob` | Kind, nodes in order, **session** (fresh, new, or which one is resumed), **round** |
| Any other `Act` | The act and all its fields: job, head, base, runs, which jobs are stopped and why |
| `Wait` | Step, the reason with its values, **the deadline** (or that there is none), **whether the lane is kept** |
| `Park` | Step and reason |
| `Unpark` | What released it, and the step it goes on at |
| Room (`assign`) | For each ticket: **the host**, the lane and slots granted, whether over the cap; or **the refusal** with its limit and host; or the host to leave for |

- Only wording is ignored: a park's `seen` and `logs`, and the text inside a wait.
  `because` and `given` are recorded, not compared.
- The old deadline and lane are read from what the old code does: the time its wait gives, and whether the ticket still counts as holding its lane after the pass.
  Both sides use the same `now`, so deadlines must be equal.
- A field that cannot be had from the old side counts as a difference, not as agreement.
  The comparison names every field of `Next` with no catch-all, so a new field does not compile until someone decides how it is compared.
- A difference is one row in a table of its own, **never a ticket event**, since an event would change the very state being compared.
  The row holds the ticket, event number, stage, slice, the fields that differ, both answers, the `because` rule and a digest of the facts.
  The same difference at the same event number raises a count.
- Agreements are only counted, by slice and rule.
- A panic or error in the shadow is caught and recorded, and never fails the pass.

Every difference gets one of four labels from the ticket that owns the slice: *new is wrong* (fix it), *old is wrong* (file it; the new code copies the old until that is decided), *facts differ* (fix the gathering), *expected* (named here, such as section 3.3).

### 8.3 The agreement needed to switch a slice

Proposed; the owner may set other numbers.
All must hold for the slice:

| Measure | Needed |
|---|---|
| Replay, over the comparable points of the last 60 days | No unlabelled difference, and none labelled *new is wrong* |
| Shadow | 7 days in a row, on the same code of the slice, with no unlabelled difference and none labelled *new is wrong* |
| Enough seen | At least 1,000 compared decisions, and each rule of the slice seen 5 times live or covered by a named test |
| Dangerous differences in those 7 days | None of any label, where new would merge, approve, push or start a job and old would not; resume another session; or keep a lane that old gives up |
| Guards | Every refusal in section 6 has a test that makes the facts old between decision and write |

A percentage alone is not used: 99.9% agreement can hide the one wrong merge.
Whether a slice reaches 1,000 decisions in 7 days is UNVERIFIED; the shadow's first week gives the rate, and a rare slice waits longer or relies on named tests.

### 8.4 The slices

A slice is a **stage** of section 4.1, and the work stage is divided again by the step that `place` gives.
The step alone could not divide them: a held build and a build waiting for a lane are both at the build step.

| Stage | Slice |
|---|---|
| Standing, permit | 4 |
| Work, at a job's step | 1 |
| Work, from the push to CI | 2 |
| Work, at the merge or `after_merge` | 3 |
| Supply | 5 |

Every `Rule` belongs to one stage, by a `match` with no catch-all.
The work stage calls `place` first, before its other rules, and both versions use the same `place`, so they agree on the slice.
A merge sent with no answer is at the merge step, and a close in force is at `after_merge`: both are slice 3.
For example:

| Ticket | Standing | Work | Permit | Supply |
|---|---|---|---|---|
| A held build | `Wait(Held)`: **slice 4 answers** | Not reached | Not reached | Not reached |
| A build with no lane free | Goes on | Proposes `StartJob`: slice 1 | Goes on | `Wait` for a lane: **slice 5 answers** |
| A merge with an open blocker | Goes on | Proposes `Merge`: slice 3 | `Wait`: **slice 4 answers** | Not reached |
| A parked ticket asked to close | Goes on (rule 3) | Proposes `Close`: slice 3 | Goes on | A claim: slice 5 |

**How the versions work together.**
A stage hands the next one a plain value: go on, a proposed `Next`, or a final one.
The old code of a stage is wrapped to give the same value, so either version can stand in each place.
Until slice 5 is done, the pass calls the live version of each stage itself; after that, only `decide` does.

- The old code asks some of slice 4's and slice 5's questions in `admission`, before a pass, and again inside it.
  Those checks stay where they are until their own slice switches.
  With slice 1 new and 4 and 5 old, `admission` lets the pass start, the new work stage proposes, and the old checks inside the pass may still stop the proposal.
- This gives the same answer as `decide` because a proposal has no effect: nothing is done until every stage has let it through.
  The first stage that stops it gives the reason, and standing comes first in both.
- When slice 4 is new and 5 is old, `admission` calls the new standing and permit stages, then its old room half.
  That room answer enters supply as `room`.
- Slices switch in the order below, so the live versions are always new up to one slice and old after it.
  The setting refuses any other mix.
  Shadowing has no such limit, since each stage is compared on the live answer of the one before.

| Order | Slice | Old code deleted with it |
|---|---|---|
| 1 | Jobs: questions, diagnose, plan, build, check, command, review, fix, verify, with their retries, rounds and parks | The deciding parts of `run_job.rs`, `steps/`, `gave_up.rs`, `context_full.rs`, `checks.rs`, `check_repeat.rs`, `questions.rs` |
| 2 | Push to CI: push, open, wait, rerun, fix CI, merge main, red main | The deciding parts of `wait_ci.rs`, `ci_fix.rs`, `ci_repeat.rs`, `fix_ci.rs`, `repair.rs`, `cancelled_run.rs` |
| 3 | Merge and close | The deciding parts of `step_as`'s merge arm, `overlap.rs`, `merge_readback.rs`, `close.rs` |
| 4 | Standing and permit: a claim held elsewhere, pauses, close in force, holds, blockers, stops, unparks, backoff, spend | `drive`'s changes around `place`; the ticket half of `admission`; `standing`; `count_error` |
| 5 | Supply: the waits for a model, room (`assign`), taking the claim | The waits `drive` makes of `pick`'s answer; the room half of `admission`; the choosing in `launch.rs`, `hosts.rs`, `moves.rs`, `reserve.rs`, `urgent.rs`, `wip.rs`, `fix_first.rs` |

Jobs go first: the record covers them best, and a wrong start costs a job, not a merge.
Each slice's old code is deleted in a pull request of its own, after 7 days on the new code with no switch back.
The next slice does not switch until that is merged, so at most one slice has two live versions.

### 8.5 The cost of running both

| Cost | Expected | How it is known |
|---|---|---|
| Processor | `decide` works in memory on a state already loaded; small beside the pass's git and GitHub calls | UNVERIFIED. The shadow records its own time. Over 5 ms at the 99th percentile, or 1% of a tick, stops the rollout |
| Store reads | One kept-state read per decision if not shared; none if the pass passes its own | `yard/src/testing/history_cost.rs` gets a case: no read grows with history |
| GitHub, git, models | None | A test uses fakes that fail on any call |
| Disk | One row per distinct difference, dropped 30 days after its slice's old code is deleted | The table's row count, on the daily report |
| Work | The largest cost: a change to a step's rules must be made in both versions while its slice is in shadow | Kept short by the slices. A rule change to a slice in shadow restarts its 7 days |

### 8.6 Switching back

One setting per slice, `next_step.<slice>`, holds `old`, `shadow` or `new`.
A pass reads it once, at its start.

- **Forward** to `new` is admin's, in the kept file with a reload: it changes what stands between a change and main.
- **Back** to `shadow` or `old` is open to any role with `yard set`, with no release.
  This follows the limits that a role may only make stricter (`settings.md`).
- Yard goes back by itself, and alerts the chief, if `decide` panics, reads one fact twice, or is refused by guards three times in a row on five tickets within an hour.
- Once the old code is deleted, going back is a revert and a release.
  That is why deletion waits 7 days.

Both versions write the same events with the same words, so the record does not show which one ran, and either can continue from the other.
A new event needed by a slice ships first, understood by both.

### 8.7 Running tickets

- Nothing is converted.
  A ticket has no stored "engine": the next pass asks whichever version the setting names.
- A pass under way finishes on the version it began with.
- A job under way is left alone.
  Its key and record are the same for both versions; the next pass takes it up.
  No job is stopped or restarted by a switch.
- An open park or wait stays, with its reason and taker.
  Rows written by the old code are read as today.
- A merge sent and not answered is read back by either version from `MergeSent`.
- Backoff is lost once, at the release that starts keeping it, as at any restart today.

## 9. How this fits t-2659

By this ticket's words, t-2659 moves the same readers to the kept state.
No document in this repo names it, and its text was not available here, so matching it to steps 4 and 5 of `ticket-state.md` is UNVERIFIED.
Whoever triages this should compare the two lists.

The two do not compete.
t-2659 changes **where a fact comes from**; this changes **who decides with it**.
Moving a reader is worth doing if the reader survives, or if its fact is one `Known` needs.

| Work | When |
|---|---|
| Stops, commands, briefs and other named-event readers (step 4) | **t-2659, now.** These are not deciders and survive |
| Putting facts that deciders scan events for into the kept state: retry rule and commit, open stop, last placement, saved work given up, a slot wait's start, head and base of the last merge check | **t-2659, now, and first.** `Known` cannot be built without them. This is the most useful part |
| `append_held_at_start` and `append_held_if` reading current state in place of event rows (step 5) | **Built (t-3391).** Section 6 builds on it |
| Review, merge trust and graph-member lookups (step 5) | **t-2659, now**, as typed reads beside the state |
| Rewriting each deciding helper in Drive and `dispatcher/` to read the kept state in its present shape | **Waits, and mostly falls away.** The slice deletes the helper. Exception: one with a measured cost in `history_cost.rs` moves now |
| `admission_history.rs` and `store/admission.rs` | **Waits** for slice 4, which deletes them |
| Closing the history boundary (step 6) | **Waits** until the last slice's old code is deleted; the old deciders still read events until then |

If t-2659 is already under way in the helpers, it need not stop: a helper that reads the kept state is easier to compare.
It should not start new ones.

## 10. What an agent loop could share

An agent loop also asks "given what is known, what next?": call a tool, ask, wait, or finish.
This section says what could be shared.
It asks for no framework, and nothing in sections 2 to 9 waits for one.

**Could share, as a pattern now and as code only if a second user appears:**

- The form: a value of everything known in, one result from a closed list out, and the hands outside.
- `Fact<T>`: not read, read about something at a time, or failed.
  An agent acting on an old file read has the same trouble as a merge on an old head.
- `given` and the guard: an action names what it rests on and is refused if that has changed.
- Rules around the choice: retry limits, no progress, spend, waiting with a time, stopping for a person.
  These are plain rules in both.
- The way of moving: replay a record, run silently beside, record differences, switch in slices.

**Could not share:**

- **The choice.**
  Yard's is a rule: the same facts give the same step.
  An agent's is a model's judgement, which differs between runs.
  It cannot be replayed for equality or judged by "no differences"; it needs scoring.
- **The closed list.**
  An agent's tools and their arguments are open.
  A loop can close the *kinds* of result (call, ask, wait, finish), not the content.
- **The input.**
  A ticket's state is small and typed.
  An agent's is a long text that must be cut to fit, and what to cut is itself a judgement.
- **The rules in the middle**: pipeline, CI, reviews, merge.
  They are about landing software.
- **The guards' content.**
  Claims, review trust and the merge lock are yard's.

The split that works for both: rules decide what is *allowed* and when to *stop*, and the model picks among what is allowed.
Yard already has this split, as the job is the agent and `decide` is the rules around it.
So the function is written for tickets, with ticket names, and is not made general.

## 11. Where it lives

| Part | Place | Layer |
|---|---|---|
| `decide`, `Known`, `Fact`, `Next`, `Act`, `Given` | Crate `yard-values`, `values/src/values/next_step.rs` and `next_step/` | Lowest: depends on nothing of yard's |
| `assign`, `Yard`, `Need`, `Grant` | Crate `yard-values`, `values/src/values/assign.rs` | The same |
| Building `Known` | `yard/src/conductor/`, a new `known.rs`; store rows through one `Store` read | Engine |
| Building `Yard` | `yard/src/dispatcher/` | Engine |
| Carrying out an `Act` | `yard/src/conductor/drive/`, one function per act | Engine |
| Guards | `yard/src/store/`, `conductor/review_gate.rs`, `service/gate/` | Where they are |
| Replay | A test-only program in `yard/` | Tests |

`yard-values` already holds `place`, `Step`, `Wait`, `ParkReason`, `Limits` and the kept-state fold, and cannot depend on the store, the ports or `tokio`.
So "reads nothing" is enforced by the crate, except for the standard library's clock, files and network.
A check in the module's tests refuses `std::fs`, `std::net`, `SystemTime` and `Instant` in these two modules.
The crate has a `clock` module of its own, which they may not use either.

No new crate: `crates.md` found that splitting further does not pay by itself.
A change to `yard-values` rebuilds everything above it, so rules move into the slowest place to rebuild.
Their tests, though, run in that small crate alone.

Today's `next_step(shape, facts)` in `position.rs` becomes `walk_step` when the module is added, so one name does not mean two things.

## 12. The follow-up tickets

Sizes are changed lines, tests included, and are estimates.
Titles are what the tickets would be filed with.
"Blocked by" uses the numbers here.
All are blocked by the owner's reading of this document.

| # | Title | Scope | Blocked by | Done when | Lines |
|---|---|---|---|---|---|
| 1 | A ticket's next step can be asked of one pure function | `Known`, `Fact`, `Next`, `Act`, `Given`, `Rule` and `decide` over `place`, for facts in the record only, in the four stages of section 4.1. No caller | none | Every current `place` test passes through `decide`; each `Rule` has a test and one stage; a close goes past an earlier park, and each exception in section 4.1 is tested; the no-clock, no-file check runs; nothing calls it | 1,100 |
| 2 | Past tickets can be replayed through the next-step function | The replay program, its three classes, the report | 1 | It runs on a store copy; prints compared, rebuilt and unknowable counts by step; writes no ticket data into the repo | 700 |
| 3 | A failed pass's next try survives a restart | A row per ticket for the next try and for errors that left no stored run; the dispatcher reads it | none | After a restart the ticket is not tried before its time; errors with no run still count; `pass_failed` parks at the same limit; the migration is tested both ways | 300 |
| 4 | Job results, retries and review rounds are decided by the function | Slice 1's rules moved into `decide` | 1, 2, and the retry facts from t-2659 | Replay has no unlabelled difference for slice 1; every retry rule and round limit has a test | 1,300 |
| 5 | Yard records where the new function disagrees with the old code | `known.rs`, the old code of each stage wrapped to give a comparable value, the shadow call, the differences table, the per-slice setting with `old` and `shadow` | 1 | A made difference in each field of section 8.2's table gives one row and no ticket event; a held build is compared under slice 4, not 1; the shadow makes no outside call; a panic in it leaves the pass unharmed; its time is recorded | 1,300 |
| 6 | A decision made on old facts is refused when it is written | `given` checked in the job-start and park transactions, by deciding again; review and merge guards take `given` | 1, 5, and the write callbacks from t-2659 | For each guard in section 6, a test changes the facts between decision and write and sees nothing written; a label alone does not refuse | 800 |
| 7 | Jobs follow the new function, and the old code goes | Slice 1 to `new`, going back by itself; then a second pull request deletes the old deciders | 4, 5, 6 | Section 8.3 holds and its figures are in the pull request; a switch back is tried on a running ticket; 7 days later the old code is gone | 1,200 |
| 8 | CI failures, repairs and red main follow the new function | Slice 2: rules, shadow, switch, delete | 7 | As 7, for slice 2; port errors are mapped to waits in one place | 1,600 |
| 9 | Merging and closing follow the new function | Slice 3: rules, shadow, switch, delete | 8 | As 7, for slice 3; an unanswered merge is read back by both versions; every merge guard still refuses alone | 1,400 |
| 10 | Holds, blockers, stops and unparks follow the new function | Slice 4 (standing and permit), and the ticket half of `admission` | 3, 9 | As 7, for slice 4; `standing` and `admission_history.rs` are deleted; blockers are judged in `decide` and the write guard only | 1,300 |
| 11 | One pure function shares out machines between tickets | `assign`, its input, and the shadow over `launch`; no switch | 5 | Each rule of `order.md` section 3 has a test on plain values; a different host, refusal or grant is recorded; shadow reads nothing new | 1,500 |
| 12 | Tickets get machines from the new function, and the old code goes | Slice 5 (supply): model waits, room and the claim; switch, delete; the console's "waiting for" text reads the same answer | 10, 11 | As 7, for slice 5; no ticket waits longer than its order allows in the shadow week; the `next_step.*` settings and the differences table are removed | 1,300 |

About 13,800 changed lines, of which a large part is deletion and tests.
Tickets 7 to 10 and 12 are each two pull requests or more, so triage may split them at the switch.
Tickets 1, 3 and t-2659's facts can start together.

## 13. Open points

- OPEN: the numbers in section 8.3 (60 days, 7 days, 1,000 decisions).
  The owner's.
- OPEN: whether going back by itself (section 8.6) should cover slice 3.
  A flap between versions during a merge is safe by the guards, but hard to follow afterwards.
- UNVERIFIED: t-2659's exact scope (section 9), the shadow's cost (section 8.5), and the rate of decisions per slice.
- UNVERIFIED: that section 2 is complete.
  It was made by reading and searching the source.
  The shadow is the real test: a missed decider shows as a difference with no rule behind it.
