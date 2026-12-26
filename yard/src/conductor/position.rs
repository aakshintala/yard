//! Where a ticket is, worked out from its event record and one read of its PR.
//! Pure: no clock, no store, no network.
//!
//! Holds: `position` (pure), `Facts`.
//!
//! Edit it for: Where a ticket is.

use super::event::Event;
use super::pipeline::{Brief, NodeType, Pipeline};
use super::rounds::{Limit, Rounds};
use super::step::{ParkReason, ParkReport, Step, Wait};
use crate::config::Limits;
use crate::ports::github::{
    Check, CheckState, Mergeable, PrRead, PrSnapshot, PrState, PrWait, RunAttempt,
};
use crate::store::{Ticket, TicketKind};
use crate::types::{CommitSha, FindingId};

mod facts;
mod fold;

pub use facts::*;

/// Add job input lists as transient fold annotations; they never become
/// stored events. A legacy or missing job keeps the old counting rule.
pub(crate) fn with_verify_inputs(
    store: &crate::store::Store,
    events: Vec<Event>,
) -> Result<Vec<Event>, crate::store::StoreError> {
    let mut annotated = Vec::with_capacity(events.len());
    for event in events {
        if let Event::Verified { job, .. } = &event
            && let Some(sent) = store.job_sent_if_present(*job)?
        {
            annotated.push(Event::VerifyInputs { job: *job, sent });
        }
        annotated.push(event);
    }
    Ok(annotated)
}

/// What the conductor does next with a ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Position {
    /// Run this step now.
    Run(Step),
    /// At this step with nothing to do until something outside changes.
    Wait { step: Step, on: Wait },
    /// Stop the ticket and write this report.
    Park(ParkReport),
    /// Merged and closed: nothing is left.
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    pub position: Position,
    pub rounds: Rounds,
}

/// What of a ticket, beside its record, decides where it is: its kind,
/// whether it is diagnosed first whatever its kind, and the fix rounds it
/// used before it came to yard, which count toward the round alert and limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub kind: TicketKind,
    pub diagnose_first: bool,
    pub rounds_before: u32,
    /// Which labels a `when` gates on the ticket carries.
    pub labels: super::pipeline::Labels,
    /// The pipeline the ticket runs: its repo's for its kind.
    pub pipeline: &'static Pipeline,
    /// The limits in force when the pass began: how many equal events
    /// and merge refusals park the ticket (`docs/design/settings.md`).
    pub limits: Limits,
}

impl Shape {
    /// Whether the ticket gets the diagnose step before its build.
    pub(crate) fn diagnoses(self) -> bool {
        self.kind == TicketKind::Bug || self.diagnose_first
    }

    /// The round the ticket is in: its rounds before yard and its fixes here.
    fn round(self, facts: &Facts) -> u32 {
        self.rounds_before + facts.fixes
    }

    /// The next round, about to start, under the limit of the pipeline's
    /// rounds node.
    pub(crate) fn starting(self, facts: &Facts) -> Rounds {
        let admitted_from = facts
            .acknowledged_fixes
            .map(|fixes| self.rounds_before + fixes + 1);
        self.pipeline
            .rounds_limit()
            .starting_admitted(self.round(facts) + 1, admitted_from)
    }
}

impl From<TicketKind> for Shape {
    fn from(kind: TicketKind) -> Shape {
        Shape {
            kind,
            diagnose_first: false,
            rounds_before: 0,
            labels: super::pipeline::Labels::default(),
            pipeline: Pipeline::default_pipeline(),
            limits: Limits::DEFAULT,
        }
    }
}

impl From<&Ticket> for Shape {
    fn from(ticket: &Ticket) -> Shape {
        Shape {
            kind: ticket.kind,
            diagnose_first: ticket.diagnose_first,
            rounds_before: ticket.rounds_before,
            labels: super::pipeline::Labels::of(&ticket.labels),
            pipeline: Pipeline::default_pipeline(),
            limits: Limits::DEFAULT,
        }
    }
}

impl Shape {
    /// The same ticket on `pipeline`.
    pub fn on(self, pipeline: &'static Pipeline) -> Shape {
        Shape { pipeline, ..self }
    }

    /// The same ticket under `limits`.
    pub fn under(self, limits: Limits) -> Shape {
        Shape { limits, ..self }
    }
}

/// The current position of a ticket: its event record plus a read of its PR.
/// Pass `None` for `pr` while no PR is open.
pub fn position(shape: Shape, events: &[Event], pr: Option<&PrRead>) -> Derived {
    place(shape, &Facts::fold(events), pr)
}

/// [`position`] for a caller that already folded the record.
pub fn place(shape: Shape, facts: &Facts, pr: Option<&PrRead>) -> Derived {
    let mut rounds = Rounds::during(shape.round(facts));
    let state = match pr {
        Some(PrRead::Ready(snapshot)) => Some(snapshot.state),
        _ => None,
    };
    let position = if facts.finished {
        Position::Finished
    } else if let Some((event, count)) = &facts.repeated
        && *count >= shape.limits.no_progress
    {
        let (name, payload) = event
            .to_row()
            .unwrap_or_else(|_| (format!("{event:?}"), serde_json::Value::Null));
        park(
            next_step(shape, facts),
            ParkReason::NoProgress,
            format!(
                "the last {} events are the same: {name} {payload}",
                shape.limits.no_progress
            ),
        )
    } else if let Some((head, count)) = &facts.same_head_checks
        && *count >= shape.limits.no_progress
    {
        park(
            next_step(shape, facts),
            ParkReason::NoProgress,
            format!(
                "the last {} checks ran on {} and nothing else happened between them",
                shape.limits.no_progress, head
            ),
        )
    } else if facts.merged || state == Some(PrState::Merged) || facts.close_reason.is_some() {
        Position::Run(Step::AfterMerge)
    } else if let Some(node) = shape.pipeline.gone(facts) {
        park(
            next_step(shape, facts),
            ParkReason::PipelineChanged,
            format!(
                "the ticket's last node, {node}, is not in pipeline {}: a role puts it at a \
                 node with `yard ticket place`",
                shape.pipeline.name
            ),
        )
    } else if let Some(by) = &facts.stop_pending {
        park(
            next_step(shape, facts),
            ParkReason::Stopped,
            format!("a job was stopped by {by}"),
        )
    } else if let Some(PrRead::Moved { seen, pushed }) = pr {
        head_moved(next_step(shape, facts), seen, pushed)
    } else if facts.merge_repair.is_some() {
        // The merge is in progress in the worktree: wait on or judge its job,
        // whatever the PR shows.
        Position::Run(Step::MergeMain)
    } else if facts.merge_owed && state != Some(PrState::Closed) {
        // A ruling on a `merge_conflict` park: current main is merged first.
        // A PR closed since parks as any closed PR does.
        Position::Run(Step::MergeMain)
    } else if facts.fix_owed == Some(ParkReason::WorkflowEdit) && state != Some(PrState::Closed) {
        // A ruling sent a held workflow change back: its fix runs first,
        // outside the round count (parks.md section 3b).
        Position::Run(Step::Fix)
    } else {
        match next_step(shape, facts) {
            step if state == Some(PrState::Closed) => park(
                step,
                ParkReason::PrClosed,
                "the pull request was closed without merging".to_string(),
            ),
            // A ruling on a `ci_failed` park is a fix to make: it runs, with
            // the failed jobs' logs, while the checks still fail.
            Step::WaitCi | Step::Merge
                if facts.fix_owed == Some(ParkReason::CiFailed) && ci_failing(pr) =>
            {
                rounds = shape.starting(facts);
                let limit = shape.pipeline.rounds_limit();
                if limit.past_max(rounds.round) {
                    park(Step::Fix, limit.reason, limit.past_max_seen(rounds.round))
                } else {
                    Position::Run(Step::Fix)
                }
            }
            Step::WaitCi => judge_ci(facts, pr),
            // Review may run on a read that says "wait" once CI passed on the
            // head. Merge may not: it acts on the PR, so it needs to see it.
            // A PR that began to conflict after CI passed merges main as at
            // the CI wait, with no limit: the reviews and verifies on the
            // head still count.
            // A refused merge is read again: a branch GitHub reports behind
            // its base merges main once per refused head, as a strict ruleset
            // wants; anything else is tried again, up to the cap.
            Step::Merge if facts.merge_refusals >= shape.limits.merge_refusals => park(
                Step::Merge,
                ParkReason::MergeRefused,
                format!(
                    "GitHub refused the merge {} times; last: {}",
                    facts.merge_refusals,
                    facts.refused.as_ref().map_or("", |(_, message)| message)
                ),
            ),
            Step::Merge if conflicting_without_checks(pr) => Position::Run(Step::MergeMain),
            Step::Merge => match trusted(Step::Merge, pr) {
                Ok(snapshot) if snapshot.conflicting() => Position::Run(Step::MergeMain),
                // Checks can go red, or be created, after `wait_ci.done`:
                // the merge judges them again as the CI wait does, before a
                // branch behind main merges it, since a stale `behind` goes
                // on to merge.
                Ok(snapshot) => match judge_checks(Step::Merge, facts, snapshot) {
                    Position::Run(Step::Merge)
                        if snapshot.behind
                            && facts.refused.as_ref().map(|(commit, _)| commit)
                                == facts.pushed.as_ref() =>
                    {
                        Position::Run(Step::MergeMain)
                    }
                    position => position,
                },
                Err(wait) => wait,
            },
            // An answer that sent the ticket back to a node runs it again.
            Step::Questions if facts.questions_asked && !facts.rerunning("questions") => park(
                Step::Questions,
                ParkReason::Questions,
                format!("questions no doc answers: {}", facts.questions.join(" | ")),
            ),
            // A bug builds only on a confirmed cause: a role gives one, runs
            // the diagnosis again, or closes the ticket.
            Step::Diagnose
                if !facts.rerunning("diagnose")
                    && let Some(ruled_out) = facts.cause_not_found() =>
            {
                park(
                    Step::Diagnose,
                    ParkReason::CauseNotFound,
                    format!("no cause found; ruled out: {}", ruled_out.join(" | ")),
                )
            }
            // A bug that shows only where the local check does not run
            // builds once a CI job can prove its fix there, or a role
            // waives the proof.
            Step::Diagnose if facts.no_ci_job() && !facts.rerunning("diagnose") => park(
                Step::Diagnose,
                ParkReason::NoCiJob,
                match &facts.host_refused {
                    Some(refused) => {
                        format!("reproduces only where the local check does not run; {refused}")
                    }
                    None => "reproduces only where the local check does not run; \
                             no CI job runs there"
                        .to_string(),
                },
            ),
            // A CI failure that stood after wait_ci's own rerun starts a
            // `fix_ci` round at once, under its node's limit: every round
            // counts, a suspected flake's too. A ruling on its park buys one
            // round past it (ci-throughput.md, section 3).
            Step::Fix
                if let Some(node) = shape.pipeline.job_due(shape, facts, Step::Fix)
                    && node.kind == NodeType::Job(Brief::FixCi) =>
            {
                let limit = node.limit.unwrap_or(Limit::FIX_CI);
                // A suspected flake's owed rerun finishes a round already
                // counted: no new round starts, so no limit parks or alerts.
                rounds = match facts.flake_owed {
                    Some(_) => Rounds::during(facts.fix_ci_rounds),
                    None => limit.starting(facts.fix_ci_rounds + 1, facts.acknowledged),
                };
                rounds.stop &= facts.fix_owed.is_none() && facts.flake_owed.is_none();
                let failing = facts
                    .ci_failure
                    .as_ref()
                    .map(|failure| failure.checks.join(", "))
                    .unwrap_or_default();
                if rounds.stop {
                    park(
                        Step::Fix,
                        limit.reason,
                        format!(
                            "fix_ci round {} would start and no role has acknowledged; \
                             failing: {failing}",
                            rounds.round
                        ),
                    )
                } else {
                    Position::Run(Step::Fix)
                }
            }
            // A group's failed check with no finding open is a check-only
            // fix: no round, so no limit and no acknowledgement hold it.
            Step::Fix
                if facts.open_findings.is_empty()
                    && facts.fix_owed != Some(ParkReason::CiFailed)
                    && shape.pipeline.group_failure(facts).is_some() =>
            {
                Position::Run(Step::Fix)
            }
            // A finding the host or a tool caused is no fix either: it waits
            // on the tooling role's repair, then on the verify run again. It
            // parks first: that verify decides whether a spec gap still
            // stands, so the gap's taker is not asked about a broken host.
            Step::Fix if !facts.environment_findings().is_empty() => park(
                Step::Fix,
                ParkReason::Environment,
                environment_seen(facts, None, |_| None),
            ),
            // An unsettled question is no fix: it waits on a ruling before
            // any fix job starts, and is no round.
            Step::Fix if !facts.spec_gaps().is_empty() => park(
                Step::Fix,
                ParkReason::SpecGap,
                spec_gap_seen(facts, None, |_| None),
            ),
            // A stuck finding wins over a surveyor hold and the round limit.
            // The round alert is the one the fix would have raised. A ruling
            // since the park buys one fix round past both brakes.
            Step::Fix if !facts.stuck().is_empty() && facts.fix_owed.is_none() => {
                rounds = shape.starting(facts);
                park(
                    Step::Verify,
                    ParkReason::FindingStuck,
                    stuck_seen(shape, facts, |_| None),
                )
            }
            Step::Fix
                if !facts.open_findings.is_empty()
                    && facts
                        .open_findings
                        .iter()
                        .all(|id| facts.surveyor.contains(id)) =>
            {
                park(
                    Step::Fix,
                    ParkReason::Surveyor,
                    format!(
                        "UNDECIDED findings whose doc line changes what a user sees wait on surveyor: {}",
                        ids(&facts.surveyor)
                    ),
                )
            }
            Step::Fix => {
                rounds = shape.starting(facts);
                let limit = shape.pipeline.rounds_limit();
                // A ruling's owed round starts past an unacknowledged
                // limit, never past `max_round` (D-1199-1).
                let past_max = limit.past_max(rounds.round);
                rounds.stop &= facts.fix_owed.is_none() || past_max;
                if rounds.stop && past_max {
                    park(
                        Step::Fix,
                        limit.reason,
                        format!(
                            "{}; open findings: {}",
                            limit.past_max_seen(rounds.round),
                            ids(&facts.open_findings)
                        ),
                    )
                } else if rounds.stop {
                    park(
                        Step::Fix,
                        limit.reason,
                        format!(
                            "round {} would start and no role has acknowledged; open findings: {}",
                            rounds.round,
                            ids(&facts.open_findings)
                        ),
                    )
                } else {
                    Position::Run(Step::Fix)
                }
            }
            // A `park` node parks the ticket with its reason.
            Step::Park => match shape.pipeline.park_due(shape, facts) {
                Some(node) => {
                    let reason = node.reason.unwrap_or(ParkReason::JobFailed);
                    let mut seen = format!(
                        "the {} node of pipeline {} parks the ticket; an unpark continues it",
                        node.name, shape.pipeline.name
                    );
                    if reason == ParkReason::PlanReview {
                        seen.push_str(&plan_review_seen(facts));
                    }
                    park(Step::Park, reason, seen)
                }
                None => Position::Run(Step::Park),
            },
            // A node's own `limit` parks the ticket when its work has run
            // as often as it allows, and no role has acknowledged.
            step => match shape.pipeline.limit_hit(shape, facts, step) {
                Some((reason, seen)) => park(step, reason, seen),
                None => Position::Run(step),
            },
        }
    };
    Derived { position, rounds }
}

/// What a `plan_review` park adds to its `seen`: the plan as posted and
/// `plan_verify`'s last result (t-1260).
fn plan_review_seen(facts: &Facts) -> String {
    let verify = match facts.plan_verdicts.last() {
        None => "no plan_verify ran".to_string(),
        Some(true) => "plan_verify passed".to_string(),
        Some(false) => format!("plan_verify found: {}", facts.plan_findings.join("; ")),
    };
    let plan = facts.plan.as_deref().unwrap_or("(no plan on record)");
    format!("\n\n{verify}\n\nThe plan:\n{plan}")
}

/// The first step the record does not show as done: the walk of the default
/// pipeline. Check, push and wait-CI are keyed on the head commit, so each
/// new commit goes through them again.
pub(super) fn next_step(shape: Shape, facts: &Facts) -> Step {
    shape.pipeline.walk(shape, facts)
}

/// The PR as read, or the wait at `step` when the read is absent or says
/// "wait"; a moved head parks.
fn trusted(step: Step, pr: Option<&PrRead>) -> Result<&PrSnapshot, Position> {
    let on = match pr {
        Some(PrRead::Ready(snapshot)) => return Ok(snapshot),
        Some(PrRead::Moved { seen, pushed }) => return Err(head_moved(step, seen, pushed)),
        Some(PrRead::Wait(reason)) => Wait::Pr(reason.clone()),
        None => Wait::PrNotRead,
    };
    Err(Position::Wait { step, on })
}

/// A PR with no checks that GitHub knows conflicts with its base: GitHub
/// starts no run on it, so a wait for checks would run out into a
/// `ci_missing` park. It merges main instead. `Unknown` stays a wait, read
/// again next pass, as GitHub computes it lazily.
fn conflicting_without_checks(pr: Option<&PrRead>) -> bool {
    matches!(
        pr,
        Some(PrRead::Wait(PrWait::NoChecks {
            mergeable: Mergeable::Conflicting
        }))
    )
}

/// Conflicting with main: merge main, every time; a conflict goes to a
/// repair.
/// Green: record it. Failed: the rerun step first merges main when it moved;
/// only when it had not does it rerun the failed jobs, once per pushed
/// commit, or park when they failed again. Otherwise wait.
///
/// GitHub can go on showing a rerun run's failed first attempt for a while,
/// so a failure goes to the rerun step after a rerun only when its attempt is
/// at least the one asked for. A failed check that is not an Actions job
/// cannot be rerun: the rerun step parks on it once main is in the branch.
fn judge_ci(facts: &Facts, pr: Option<&PrRead>) -> Position {
    if conflicting_without_checks(pr) {
        return Position::Run(Step::MergeMain);
    }
    match trusted(Step::WaitCi, pr) {
        Ok(snapshot) if snapshot.conflicting() => Position::Run(Step::MergeMain),
        Ok(snapshot) => match judge_checks(Step::WaitCi, facts, snapshot) {
            Position::Run(Step::WaitCi) => proven(facts, snapshot),
            position => position,
        },
        Err(wait) => wait,
    }
}

/// A green read at the CI wait, when the fix needs a CI job's proof: the
/// named check must have ended `success` on the head. `skipped` and
/// `neutral` count as not failed, but prove nothing; nor does a check the
/// read lacks, as for a job that runs only after merge. Either parks with
/// `no_ci_job` (review-rounds.md, section 2c).
fn proven(facts: &Facts, snapshot: &PrSnapshot) -> Position {
    let Some(job) = facts.proof_job() else {
        return Position::Run(Step::WaitCi);
    };
    // Check runs only: a status has no conclusion. Several may carry the name,
    // and one `success` among them proves the fix whatever order GitHub gives.
    let named = || {
        snapshot
            .checks
            .iter()
            .filter(|check| check.name == job)
            .filter_map(|check| check.conclusion.as_deref())
    };
    let conclusion = named().find(|&c| c == "success").or_else(|| named().next());
    if conclusion == Some("success") {
        return Position::Run(Step::WaitCi);
    }
    let head = facts.pushed.as_ref().unwrap_or(&snapshot.head);
    let sha: String = head.0.chars().take(7).collect();
    park(
        Step::WaitCi,
        ParkReason::NoCiJob,
        format!(
            "the fix's proof, CI job {job}, did not succeed on {sha} ({})",
            conclusion.unwrap_or("absent")
        ),
    )
}

/// The read shows a failed check.
fn ci_failing(pr: Option<&PrRead>) -> bool {
    matches!(pr, Some(PrRead::Ready(snapshot))
        if snapshot.checks.iter().any(|check| check.state == CheckState::Failed))
}

/// The checks of a read at `step`: a failure goes to the rerun step, a rerun's
/// old attempt or a pending check waits, and all green runs `step`.
fn judge_checks(step: Step, facts: &Facts, snapshot: &PrSnapshot) -> Position {
    let wait = |on| Position::Wait { step, on };
    let (cannot, fresh, stale) = failed_checks(facts, &snapshot.checks);
    let pending = snapshot
        .checks
        .iter()
        .any(|check| check.state == CheckState::Pending);
    if cannot.is_some() || fresh {
        Position::Run(Step::RerunCi)
    } else if stale {
        wait(Wait::Rerun)
    } else if pending {
        wait(Wait::ChecksPending)
    } else {
        Position::Run(step)
    }
}

/// The failed checks on the pushed head, sorted by what a rerun can do: the
/// `seen` of a `ci_failed` park when some cannot be rerun (not an Actions job,
/// or failed again on the attempt a rerun asked for), whether any has not
/// been rerun, and whether any is a rerun's old attempt still showing or a
/// run cancelled for a red main's fix. The
/// rerun step merges main before it parks or reruns on this.
pub(super) fn failed_checks(facts: &Facts, checks: &[Check]) -> (Option<String>, bool, bool) {
    let rerun: &[RunAttempt] = match &facts.rerun {
        Some(commit) if facts.pushed.as_ref() == Some(commit) => &facts.rerun_runs,
        _ => &[],
    };
    let mut cannot = Vec::new();
    let mut again = Vec::new();
    let mut fresh = false;
    let mut stale = false;
    for check in checks
        .iter()
        .filter(|check| check.state == CheckState::Failed)
    {
        let Check {
            name,
            run,
            conclusion,
            ..
        } = check;
        let Some(run) = run else {
            cannot.push(name.as_str());
            continue;
        };
        // A run cancelled for a red main's fix is no failure: it waits for
        // its requeue, as a rerun's old attempt does. GitHub cancels whichever
        // attempt is current, so a later attempt ended `cancelled` is that
        // cancel too; one that failed is judged.
        if facts
            .cancelled_runs
            .iter()
            .any(|cancelled| cancelled.hides(*run, conclusion.as_deref()))
        {
            stale = true;
            continue;
        }
        match rerun.iter().find(|asked| asked.run == run.run) {
            Some(asked) if run.attempt >= asked.attempt => again.push(name.as_str()),
            Some(_) => stale = true,
            None => fresh = true,
        }
    }
    let seen = if !cannot.is_empty() {
        Some(format!(
            "failed checks that are not GitHub Actions jobs and cannot be rerun: {}",
            cannot.join(", ")
        ))
    } else if !again.is_empty() {
        Some(format!("failed checks after a rerun: {}", again.join(", ")))
    } else {
        None
    };
    (seen, fresh, stale)
}

/// The `seen` of a `finding_stuck` park: one line per stuck finding, its id
/// and then the first line of its text when `first_line` gives one, and a
/// line saying so when the round limit is reached too. The conductor places
/// the park with no text and adds each finding's from the store.
pub fn stuck_seen(
    shape: Shape,
    facts: &Facts,
    first_line: impl Fn(FindingId) -> Option<String>,
) -> String {
    let mut seen = format!("findings {STUCK} verifies in a row left open:");
    for id in facts.stuck() {
        seen.push_str(&format!("\n{id}"));
        if let Some(line) = first_line(id) {
            seen.push_str(&format!(" {line}"));
        }
    }
    let rounds = shape.starting(facts);
    if rounds.stop {
        seen.push_str(&format!(
            "\nthe round limit is reached too: round {} would start and no role has acknowledged",
            rounds.round
        ));
    }
    seen
}

/// The `seen` of a `spec_gap` park: `spec gap for <role>: [<id>] <first
/// line of text>`, one line per unanswered `spec_gap` finding. The position
/// knows neither the asked role nor the text; the conductor adds both from
/// the store, and compares the bare form to tell the park still holds.
pub fn spec_gap_seen(
    facts: &Facts,
    role: Option<&str>,
    first_line: impl Fn(FindingId) -> Option<String>,
) -> String {
    let lines: Vec<String> = facts
        .spec_gaps()
        .into_iter()
        .map(|id| {
            let mut line = match role {
                Some(role) => format!("spec gap for {role}: [{id}]"),
                None => format!("spec gap: [{id}]"),
            };
            if let Some(text) = first_line(id) {
                line.push_str(&format!(" {text}"));
            }
            if let Some((_, failed)) = facts.verify_failed.iter().find(|(known, _)| *known == id) {
                line.push_str(&format!("\n  failed: {failed}"));
            }
            line
        })
        .collect();
    lines.join("\n")
}

/// The finding lines of an `environment` park a verify's findings raise:
/// `environment for <role>: [<id>] <first line of text>`, one line per open
/// `environment` finding. As with [`spec_gap_seen`], the conductor adds the
/// role and the text from the store, then what yard knows of the verify.
pub fn environment_seen(
    facts: &Facts,
    role: Option<&str>,
    first_line: impl Fn(FindingId) -> Option<String>,
) -> String {
    let lines: Vec<String> = facts
        .environment_findings()
        .into_iter()
        .map(|id| {
            let mut line = match role {
                Some(role) => format!("environment for {role}: [{id}]"),
                None => format!("environment: [{id}]"),
            };
            if let Some(text) = first_line(id) {
                line.push_str(&format!(" {text}"));
            }
            if let Some((_, failed)) = facts.verify_failed.iter().find(|(known, _)| *known == id) {
                line.push_str(&format!("\n  failed: {failed}"));
            }
            line
        })
        .collect();
    lines.join("\n")
}

fn ids(findings: &[FindingId]) -> String {
    let names: Vec<String> = findings.iter().map(FindingId::to_string).collect();
    names.join(", ")
}

/// Someone else pushed: the PR shows `seen`, which the record never pushed and
/// which is not in the history of `pushed`.
fn head_moved(step: Step, seen: &CommitSha, pushed: &CommitSha) -> Position {
    park(
        step,
        ParkReason::HeadMoved,
        format!(
            "GitHub shows head {seen}, a commit the record never pushed and not an ancestor of the pushed {pushed}: someone pushed to the branch"
        ),
    )
}

fn park(step: Step, reason: ParkReason, seen: String) -> Position {
    Position::Park(ParkReport {
        step,
        reason,
        seen,
        logs: Vec::new(),
    })
}

#[cfg(test)]
mod tests;
