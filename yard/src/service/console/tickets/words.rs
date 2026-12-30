//! Ticket step, event and park wording for console reads and status notes.
//! Edit this module when changing how those states and events are described.

use super::{Group, Read};
use crate::conductor::{Event, ParkReason, Position, Step, place};
#[cfg(test)]
use crate::conductor::{Facts, Shape};
use crate::dispatcher::SPEND_STOPPED;
use serde_json::json;

/// A park's reason in words, as the ticket read's `park.reason` gives it.
pub(super) fn park_words(reason: &str) -> String {
    if reason == SPEND_STOPPED {
        return "Stopped by the spend brake".to_string();
    }
    match serde_json::from_value::<ParkReason>(json!(reason)) {
        Ok(reason) => capitalised(park_reason(reason)),
        Err(_) => capitalised(reason),
    }
}

/// The last park or spend stop, when it is the last record.
pub(super) fn stop(read: &Read) -> Option<&Event> {
    match read.group {
        Some(Group::Parked) => read
            .rows
            .iter()
            .rposition(|row| !crate::store::is_annotation(&row.name))
            .and_then(|at| read.events.get(at)),
        _ => None,
    }
}

pub(in crate::service::console) use crate::values::position_labels::park_reason;

/// An edge wait: the ticket waits on a role or the owner, not on a repair.
fn edge(reason: ParkReason) -> bool {
    matches!(
        reason,
        ParkReason::Questions
            | ParkReason::Surveyor
            | ParkReason::WorkflowEdit
            | ParkReason::SpecGap
            | ParkReason::CauseNotFound
            | ParkReason::NoCiJob
            | ParkReason::Question
            | ParkReason::PipelineChanged
            | ParkReason::PlanReview
    )
}

pub(super) fn position(read: &Read) -> (String, &'static str) {
    match read.group {
        None if read.blockers.is_empty() => ("held".to_string(), "normal"),
        None => {
            let by: Vec<String> = read.blockers.iter().map(ToString::to_string).collect();
            (format!("blocked by {}", by.join(", ")), "normal")
        }
        Some(Group::Done) => {
            let text = match (&read.facts.close_reason, merged_pr(&read.events)) {
                (_, Some(pr)) => format!("merged, PR #{pr}"),
                (Some(reason), None) => format!("closed: {reason}"),
                (None, None) => "closed".to_string(),
            };
            (text, "good")
        }
        Some(Group::Ready) => ("ready".to_string(), "normal"),
        Some(Group::Parked) => match stop(read) {
            Some(Event::Parked(report)) => {
                let tone = if edge(report.reason) { "warn" } else { "bad" };
                (format!("parked: {}", park_reason(report.reason)), tone)
            }
            _ => ("parked: spend brake".to_string(), "bad"),
        },
        Some(Group::Flight) => match &read.harness_wait {
            Some(host) => (
                format!(
                    "waits for a harness on {host}",
                    host = crate::config::shown_host(host)
                ),
                "warn",
            ),
            None => (doing(read), "normal"),
        },
    }
}

fn merged_pr(events: &[Event]) -> Option<i64> {
    events.iter().rev().find_map(|event| match event {
        Event::Merged { pr, .. } => Some(pr.0),
        _ => None,
    })
}

/// Where a ticket in flight is, from `position()` with no PR read.
pub(super) fn derived(read: &Read) -> Position {
    place(read.shape, &read.facts, None).position
}

/// The step a ticket in flight is at.
pub(super) fn current(read: &Read) -> Step {
    step_in(&derived(read))
}

use crate::values::position_labels::step_in;

/// The step a record puts its ticket at, for the status note's facts pack.
pub(crate) use crate::values::position_labels::step_of;

/// The words for where a record puts its ticket in flight.
pub(crate) use crate::values::position_labels::doing_of;

pub(super) fn doing(read: &Read) -> String {
    doing_of(read.shape, &read.facts, &read.running)
}

use crate::values::position_labels::plural;

pub(super) fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A commit as a reader sees it: its first seven characters.
fn short(commit: &crate::types::CommitSha) -> &str {
    commit.0.get(..7).unwrap_or(&commit.0)
}

/// One line for an event, or `None` for one the phases leave out.
pub(crate) fn step_text(event: &Event) -> Option<String> {
    Some(match event {
        Event::Claimed { holder, .. } => {
            let host = holder.strip_prefix("run@").unwrap_or(holder);
            format!("Claimed on {host}", host = crate::config::shown_host(host))
        }
        Event::QuestionsAsked { questions, .. } => match questions.len() {
            0 => "Questions: none".to_string(),
            n => format!("Questions: {n} found"),
        },
        Event::QuestionsAnswered { by } => format!("Questions settled by {by}"),
        Event::QuestionAnswered { by, then: None } => format!("Question answered by {by}"),
        Event::QuestionAnswered {
            by,
            then: Some(node),
        } => format!("Question answered by {by}: back to {node}"),
        Event::Diagnosed { .. } => "Diagnosed".to_string(),
        Event::DiagnoseAgain { by } => format!("Diagnosis run again on the deep list by {by}"),
        Event::CaptureFiled { capture, by } => {
            format!("Capture {capture} filed by {by}; waits for the next sighting")
        }
        Event::TicketReopened { .. } => "Reopened by a sighting after a quiet close".to_string(),
        Event::IssueReopened { issue } => format!("Issue #{issue} reopened"),
        Event::Built { .. } => "Built".to_string(),
        Event::Planned { .. } => "Planned".to_string(),
        Event::PlanVerified { findings, .. } if findings.is_empty() => "Plan verified".to_string(),
        Event::PlanVerified { findings, .. } => {
            format!("Plan sent back with {} finding(s)", findings.len())
        }
        Event::Checked {
            receipt: Some(job), ..
        } => format!("Checked locally: passed before on the same files (check job {job})"),
        Event::Checked { .. } => "Checked locally".to_string(),
        Event::CheckRerunPassed { .. } => {
            "What failed passed when run again: no full check".to_string()
        }
        Event::CheckFileSizeOnly { .. } => {
            "Local check failed on file size alone: yard raises the ceilings".to_string()
        }
        Event::CeilingsRaised { commit, .. } => format!(
            "Local check failed on file size alone; yard raised the ceilings in {}, checking again",
            &commit.0[..commit.0.len().min(7)]
        ),
        Event::CheckFailed { tests, .. } => match tests.len() {
            0 => "Local check failed".to_string(),
            n => format!("Local check failed: {}", plural(n, "test")),
        },
        Event::CheckLost {
            token_lost: true, ..
        } => "Local check lost its lane token in a restart: running it again".to_string(),
        Event::CheckLost { .. } => "Local check lost: running it again".to_string(),
        Event::CommandPassed {
            node,
            receipt: Some(job),
            ..
        } => format!("{node} passed before on the same files (job {job})"),
        Event::CommandPassed { node, .. } => format!("{node} passed"),
        Event::CommandFailed { node, files, .. } => match files.len() {
            0 => format!("{node} failed"),
            n => format!("{node} failed: it changed {}", plural(n, "file")),
        },
        Event::TicketPlaced { node, by, .. } => format!("Placed at {node} by {by}"),
        Event::CheckRepaired { .. } => "Check repaired".to_string(),
        Event::CheckFixed { .. } => "Fixed for the failed check, no round".to_string(),
        Event::CheckUnchanged { .. } => "Check repair changed nothing: checking again".to_string(),
        Event::CheckMainRed { .. } => {
            "Local check fails as main does: waiting for main".to_string()
        }
        Event::WorktreeMoved { .. } => "A commit by hand found in the worktree".to_string(),
        Event::WorktreeRerooted { .. } => {
            "Worktree made again on this host from the pushed branch".to_string()
        }
        Event::Pushed { .. } => "Pushed".to_string(),
        Event::PushRebuilt { .. } => {
            "A rewritten head rebuilt on the pushed one, same tree".to_string()
        }
        Event::HeadAdopted {
            commit,
            abandoned: Some(old),
            ..
        } => format!(
            "Adopted a rewritten branch at {}; {} abandoned",
            short(commit),
            short(old)
        ),
        Event::HeadAdopted { by, .. } => format!("Head pushed by hand adopted by {by}"),
        Event::PrOpened { pr } => format!("PR #{} opened", pr.0),
        Event::PrMarkedReady { pr } => format!("PR #{} marked ready", pr.0),
        Event::PrReadyRetry { pr, .. } => {
            format!("Marking PR #{} ready failed: trying once more", pr.0)
        }
        Event::CiPassed { .. } => "CI green".to_string(),
        Event::RerunRequested { .. } => "CI failed: rerun asked".to_string(),
        Event::CiFailed { checks, .. } => format!("CI failed: fix_ci on {}", checks.join(", ")),
        Event::FixCiBlocked { kind, .. } => format!("fix_ci job blocked: {kind}"),
        Event::FlakeRerunAsked { .. } => "fix_ci asks CI for a flake rerun".to_string(),
        Event::FlakeRerunUnavailable { .. } => {
            "No failed Actions run to rerun: CI will be read again".to_string()
        }
        Event::FlakeSuspected { .. } => "fix_ci suspects a flake: CI rerun".to_string(),
        Event::CiFixSent { tests, .. } if tests.is_empty() => {
            "CI failed again: fix round sent".to_string()
        }
        Event::CiFixSent { tests, .. } => {
            format!("CI failed again: fix round sent for {}", tests.join(", "))
        }
        Event::JobRetried { kind, .. } => format!("Job retried once: {kind}"),
        Event::JobStopped { by, .. } => format!("Job stopped by {by}"),
        Event::JobEnded { outcome, .. } => format!("Job ended: {outcome}"),
        Event::BuildMainRefreshed { .. } => "Preparing main for the build".to_string(),
        Event::MainMerged { .. } => "Merged main into the branch".to_string(),
        Event::MergeRepairStarted { files, .. } => {
            format!(
                "Merging main conflicts: {} sent back",
                plural(files.len(), "file")
            )
        }
        Event::MergeOverlapWait { behind, files } => format!(
            "Merging main conflicts with {behind}: waits for it ({})",
            plural(files.len(), "file")
        ),
        Event::MergeOverlapDone { reason } => format!("Overlap wait ended: {}", reason.name()),
        Event::MergeRepaired { .. } => "Merge of main repaired".to_string(),
        Event::MergeResolved { full: None, .. } => {
            "Merge of main resolved: its resolution is reviewed".to_string()
        }
        Event::MergeResolved { full: Some(_), .. } => {
            "Merge of main resolved: the code and behaviour reviews run again".to_string()
        }
        Event::MainMergedBeforeRerun { .. } => "Merged main before a rerun".to_string(),
        Event::FlakeSeen { test, .. } => format!("Flaky test: {test}"),
        Event::FlakeFiled { test, ticket } => format!("Filed {ticket} for flaky {test}"),
        Event::HostFiled { test, ticket } => format!("Filed {ticket} for host failure {test}"),
        Event::FindingFiled { ticket, .. } => format!("Filed {ticket} for an older finding"),
        Event::FindingDeferred { finding, ticket } => {
            format!("Deferred finding {} to {ticket}: main is red", finding.0)
        }
        Event::SightingFiled { ticket, .. } => {
            format!("Filed {ticket} for a defect outside the fix")
        }
        Event::Reviewed { findings, kind, .. } => {
            let what = match kind {
                crate::store::ReviewKind::Code => "Code review",
                crate::store::ReviewKind::Behaviour => "Behaviour review",
                crate::store::ReviewKind::Verify => "Verify",
                crate::store::ReviewKind::Merge => "Merge resolution review",
            };
            match findings.len() {
                0 => format!("{what}: approved"),
                n => format!("{what}: {}", plural(n, "finding")),
            }
        }
        Event::Fixed { round, .. } => format!("Fixed, round {round}"),
        Event::FindingEvidence { finding, .. } => format!("Evidence given for finding {finding}"),
        Event::FixEvidence { .. } => "Evidence given for the fix".to_string(),
        Event::PipelineSmell { finding, .. } => {
            format!("Fix answered finding {finding} without quoting the verify's reason")
        }
        Event::VerifyFindingsKept { findings, .. } => format!(
            "Verify waits for a build slot: {} kept",
            plural(findings.len(), "finding")
        ),
        Event::Verified { open, warning, .. } => {
            let said = match open.len() {
                0 => "Verified".to_string(),
                n => format!("Verified: {} open", plural(n, "finding")),
            };
            // What the verify's form gave that was ignored, or not filed as
            // a ticket for not being on main: a reader can check it here.
            match warning {
                Some(warning) => format!("{said}. {}", warning.replace('\n', "; ")),
                None => said,
            }
        }
        Event::FindingsSettled { by, ruling, .. } => match ruling {
            Some(ruling) => format!("Findings settled by {by}: {ruling}"),
            None => format!("Findings settled by {by}"),
        },
        Event::FindingsCauseSet { cause, by, .. } => {
            format!("Findings' cause set to {cause} by {by}")
        }
        Event::Merged { .. } => "Merged".to_string(),
        Event::MergeSent { .. } => "Merge sent".to_string(),
        Event::MergeAnswered { .. } => "The merge sent did not merge".to_string(),
        Event::MergeHeadMoving { .. } => {
            "Moving the branch past a merge with no answer".to_string()
        }
        Event::MergeHeadMoved { .. } => "Branch moved past a merge with no answer".to_string(),
        Event::MergeRefused { count, .. } => format!("GitHub refused the merge ({count})"),
        Event::MergeCheckFailed { .. } => "Merge check failed".to_string(),
        Event::MigrationRenumbered { from, to, .. } => {
            format!("Migration {from} renumbered to {to}")
        }
        Event::CloseRequested { reason, by } => format!("Close asked by {by}: {reason}"),
        Event::TicketSplit { parent, slices, .. } => {
            let slices: Vec<String> = slices.iter().map(ToString::to_string).collect();
            format!("{parent} split into {}", slices.join(", "))
        }
        Event::TicketWhole { by, ruling } => format!("Ruled whole by {by}: {ruling}"),
        Event::AfterMerge { .. } => "Closed".to_string(),
        Event::CloseSaved { reference, .. } => format!("Work saved to {reference}"),
        Event::CloseSavedDeleted { reference } => format!("Saved work {reference} deleted"),
        Event::TierRaised { to, .. } => format!("Review tier raised to {to}"),
        Event::SecondReviewDue { check, .. } if !check.is_empty() => {
            "Merge waits for an approval: the diff changes a required check".to_string()
        }
        Event::SecondReviewDue { .. } => "Merge waits for a second review".to_string(),
        Event::SecondReviewApproved { role, .. } => format!("Approved by {role}"),
        Event::SecondReviewCarried { role, from, to } => {
            format!("{role}'s approval of {from} carried to {to}: only main merged since")
        }
        Event::Parked(report) => format!("Parked: {}", park_reason(report.reason)),
        Event::RoundsAcknowledged { by } => format!("Rounds acknowledged by {by}"),
        Event::Unparked {
            by,
            ruling,
            why,
            pushed,
            ..
        } => {
            let mut text = match by.is_empty() {
                true => "Unparked".to_string(),
                false => format!("Unparked by {by}"),
            };
            if let Some(sha) = pushed {
                text += &format!(
                    ", {} pushed by hand",
                    short(&crate::types::CommitSha(sha.clone()))
                );
            }
            // The ruling names the decision that holds the reason; a bare
            // unpark's reason is its `why` (console-api.md, "A ruling").
            if let Some(reason) = ruling.as_ref().or(why.as_ref()) {
                text += &format!(": {reason}");
            }
            text
        }
        Event::SaveUnused { commit } => {
            format!("Saved work {} was not used", short(commit))
        }
        Event::Other { name, payload } => match name.as_str() {
            SPEND_STOPPED => "Stopped by the spend brake".to_string(),
            "notice.sent" => {
                // The whole notice, not its headline alone: the repairs and
                // files, or the outside comments, are the point of it.
                let body = payload["body"].as_str().unwrap_or("");
                let rest = body.split_once('\n').map_or("", |(_, rest)| rest.trim());
                let mut text = format!(
                    "Notice to {}: {}",
                    payload["to"].as_str().unwrap_or("?"),
                    payload["headline"].as_str().unwrap_or("")
                );
                if !rest.is_empty() {
                    text += &format!("\n\n{rest}");
                }
                text
            }
            "tier.set" => format!(
                "Review tier set to {}",
                payload["tier"].as_str().unwrap_or("?")
            ),
            // A record from before t-1036 holds the reason as `why`.
            crate::store::PARK_MOVED => {
                let mut text = format!(
                    "Park moved from {} to {} by {}",
                    payload["from"].as_str().unwrap_or("?"),
                    payload["to"].as_str().unwrap_or("?"),
                    payload["by"].as_str().unwrap_or("?")
                );
                if let Some(ruling) = payload["ruling"].as_str().or(payload["why"].as_str()) {
                    text += &format!(": {ruling}");
                }
                text
            }
            "placement.moved" => format!(
                "Moved from {} to {}",
                payload["from"].as_str().unwrap_or("?"),
                payload["to"].as_str().unwrap_or("?")
            ),
            _ => return None,
        },
        Event::PrClosed { .. }
        | Event::ResolutionNoted { .. }
        | Event::IssueClosed { .. }
        | Event::WorktreeRemoved { .. }
        | Event::CheckWorktreeMade { .. }
        | Event::CheckWorktreeRemoved { .. }
        | Event::HostCheckLost { .. }
        | Event::HostCheckCompleted { .. }
        | Event::HostCheckFailed { .. }
        | Event::BranchDeleted { .. }
        | Event::CheckCompared { .. }
        | Event::CheckMergeRepairGranted { .. }
        | Event::WorkflowCheckCarried { .. }
        | Event::JobModelPicked { .. }
        | Event::JobStarted { .. }
        | Event::CheckStarted { .. }
        | Event::CheckDirect { .. }
        | Event::CheckToFix { .. }
        | Event::MemberParked { .. }
        | Event::CheckSuperseded { .. }
        | Event::CiFailedSeen { .. }
        | Event::CiHistoryRead { .. }
        | Event::Unknown => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::git::Worktree;
    use crate::store::TicketKind;
    use crate::types::CommitSha;

    #[test]
    fn fix_words_name_findings_or_fall_back_without_one() {
        use crate::types::FindingId;

        let shape = Shape::from(TicketKind::Task);
        let mut facts = Facts::fold(&[
            Event::Claimed {
                holder: "lane".to_string(),
                worktree: Worktree {
                    path: "worktrees/t-1".into(),
                    branch: "yard/t-1".to_string(),
                },
            },
            Event::TicketPlaced {
                after_job: None,
                node: "fix".to_string(),
                by: "coordinator".to_string(),
                decision: "D-1-1".to_string(),
            },
        ]);
        for (findings, expected) in [
            (vec![FindingId(1), FindingId(2)], "fixing 2 review findings"),
            (vec![FindingId(1)], "fixing 1 review finding"),
            (vec![], "fixing"),
        ] {
            facts.open_findings = findings;
            assert_eq!(doing_of(shape, &facts, &[]), expected);
        }
    }

    #[test]
    fn ci_repair_words_name_failed_ci() {
        let head = CommitSha("c1".to_string());
        let facts = Facts::fold(&[
            Event::Claimed {
                holder: "lane".to_string(),
                worktree: Worktree {
                    path: "worktrees/t-1".into(),
                    branch: "yard/t-1".to_string(),
                },
            },
            Event::TicketPlaced {
                after_job: None,
                node: "fix_ci".to_string(),
                by: "coordinator".to_string(),
                decision: "D-1-1".to_string(),
            },
            Event::Built {
                job: crate::types::JobId(1),
                commit: head.clone(),
                node: None,
            },
            Event::CiFailed {
                commit: head,
                checks: vec!["check-1".to_string()],
                rerun_failed: false,
                new: vec![],
                jobs: vec![],
                build_failed: vec![],
                tests: vec![],
            },
        ]);
        let shape = Shape::from(TicketKind::Task);
        assert_eq!(
            place(shape, &facts, None).position,
            Position::Run(Step::Fix)
        );
        assert_eq!(doing_of(shape, &facts, &[]), "fixing failed CI");
    }
}
