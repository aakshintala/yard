//! Pure position labels shared by reports and console reads.
use crate::values::position::members_at;
use crate::values::position::{Facts, Position, Shape, place};
use crate::values::runner::JobKind;
use crate::values::step::{ParkReason, Step};
/// The canonical words for a park reason, shared by ticket reads and facts packs.
pub fn park_reason(reason: ParkReason) -> &'static str {
    match reason {
        ParkReason::JobFailed => "a job failed",
        ParkReason::MergeConflict => "merge conflict with main",
        ParkReason::CiFailed => "CI failed",
        ParkReason::CiMissing => "CI never started",
        ParkReason::PrClosed => "PR closed without merging",
        ParkReason::RoundLimit => "round limit reached",
        ParkReason::Questions => "waiting on answers to its questions",
        ParkReason::Surveyor => "waiting on surveyor",
        ParkReason::HeadMoved => "someone else pushed to the branch",
        ParkReason::PassFailed => "passes kept failing",
        ParkReason::NoProgress => "no progress",
        ParkReason::NothingBuilt => "the build job built nothing",
        ParkReason::BranchMissing => "the ticket's branch is gone from the remote",
        ParkReason::MergeRefused => "GitHub kept refusing the merge",
        ParkReason::FindingStuck => "a finding two verifies left open",
        ParkReason::Stopped => "its job was stopped by hand",
        ParkReason::Imported => "imported: a role says what it waits on",
        ParkReason::Environment => "the machine or a tool failed",
        ParkReason::Denied => "a guard refused a command",
        ParkReason::HostLost => "its host was forgotten",
        ParkReason::ReadyFailed => "GitHub would not mark its draft pull request ready",
        ParkReason::NoIssue => "its PR title or commit format needs an issue it lacks",
        ParkReason::HostFit => "its host can run no model entry of its step",
        ParkReason::WorkflowEdit => "the change edits a workflow file",
        ParkReason::MergeWorkflow => "merge this PR by hand: it changes a workflow file",
        ParkReason::SpecGap => "waiting on a ruling the ticket does not settle",
        ParkReason::CauseNotFound => "the diagnosis found no cause",
        ParkReason::NoCiJob => "no CI job proves the fix where the bug shows",
        ParkReason::Question => "waiting on the answer to a job's question",
        ParkReason::PipelineChanged => "its pipeline changed: a role places it at a node",
        ParkReason::Evicted => "its lane went to the fix of a red main",
        ParkReason::TooBig => "its change is too big: split it or rule it whole",
        ParkReason::PlanReview => "its plan waits on the role's review",
    }
}
pub fn step_in(position: &Position) -> Step {
    match position {
        Position::Run(step) | Position::Wait { step, .. } => *step,
        Position::Park(report) => report.step,
        Position::Finished => Step::AfterMerge,
    }
}
/// The step a record puts its ticket at, with no PR lookup.
pub fn step_of(shape: Shape, facts: &Facts) -> Step {
    step_in(&place(shape, facts, None).position)
}
/// The words for a ticket in flight, using its pipeline, history and running members.
pub fn doing_of(shape: Shape, facts: &Facts, running: &[(JobKind, Option<String>)]) -> String {
    let position = place(shape, facts, None).position;
    if let Position::Park(report) = &position {
        return format!("parking: {}", park_reason(report.reason));
    }
    let step = step_in(&position);
    if let Position::Run(_) = position
        && let Some(members) = members_at(shape, facts, step, running)
    {
        if members.is_empty() {
            return "waiting to start".to_string();
        }
        return members;
    }
    match step {
        Step::Claim => "claiming".to_string(),
        Step::Questions => "question pass".to_string(),
        Step::Diagnose => "diagnosing".to_string(),
        Step::Build => "building".to_string(),
        Step::Check => "checking locally".to_string(),
        Step::Command => "running a command".to_string(),
        Step::Park => "parked by a pipeline node".to_string(),
        Step::Push => "pushing".to_string(),
        Step::OpenPr => "opening the PR".to_string(),
        Step::WaitCi => "waiting on CI".to_string(),
        Step::RerunCi => "rerunning failed CI jobs".to_string(),
        Step::MergeMain => "merging main into the branch".to_string(),
        Step::Review => "in review".to_string(),
        Step::Fix if !facts.open_findings.is_empty() => format!(
            "fixing {}",
            plural(facts.open_findings.len(), "review finding")
        ),
        Step::Fix if facts.ci_failed_on(facts.head.as_ref()) => "fixing failed CI".to_string(),
        Step::Fix => "fixing".to_string(),
        Step::Verify => format!("review round {}", facts.fixes),
        Step::Merge => "merging".to_string(),
        Step::AfterMerge => "closing".to_string(),
        Step::Plan => "planning".to_string(),
        Step::PlanVerify => "verifying the plan".to_string(),
    }
}
pub fn plural(n: usize, noun: &str) -> String {
    match n {
        1 => format!("1 {noun}"),
        n => format!("{n} {noun}s"),
    }
}
