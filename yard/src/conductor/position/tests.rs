//! Tests of where a ticket is, with the record builders they share.

use std::path::PathBuf;

use super::*;
mod ci_merge;
mod diagnose;
mod empty_surveyor;
mod failed_first;
mod fix_cancel;
mod fix_ci;
mod gap_ruling;
mod group;
mod pipeline;
mod placed_fix;
mod plan_placed;
mod round_limit;
mod rounds;
mod surveyor;
use crate::conductor::measure::Full;
use crate::conductor::pipeline::Pipeline;
use crate::ports::git::Worktree;
use crate::ports::github::{Check, Mergeable, PrWait};
use crate::ports::job_runner::{Diagnosis, JobKind};
use crate::store::{Cause, ReviewKind};
use crate::types::{JobId, PrNumber, ReviewId, TicketId, Tier};

fn sha(text: &str) -> CommitSha {
    CommitSha(text.to_string())
}

fn claimed() -> Event {
    Event::Claimed {
        holder: "lane-a".to_string(),
        worktree: Worktree {
            path: PathBuf::from("worktrees/t-1"),
            branch: "yard/t-1".to_string(),
        },
    }
}

/// Check, push and green CI for `commit`.
fn shipped(commit: &str) -> Vec<Event> {
    vec![
        Event::Checked {
            job: JobId(2),
            commit: sha(commit),
            receipt: None,
        },
        Event::Pushed {
            commit: sha(commit),
        },
        Event::CiPassed {
            commit: sha(commit),
        },
    ]
}

fn lost(commit: &str) -> Event {
    Event::CheckLost {
        job: JobId(2),
        commit: sha(commit),
        token_lost: false,
    }
}

fn built(commit: &str) -> Event {
    Event::Built {
        job: JobId(1),
        commit: sha(commit),
        node: None,
    }
}

/// A default answer (no `--then`) sends the ticket back to the node
/// that asked, even when an earlier build left a head standing.
#[test]
fn a_default_answer_runs_the_asking_node_again() {
    let events = vec![
        claimed(),
        built("c1"),
        Event::Parked(ParkReport {
            step: Step::Build,
            reason: ParkReason::Question,
            seen: "the build job asks".to_string(),
            logs: Vec::new(),
        }),
        Event::QuestionAnswered {
            by: "surveyor".to_string(),
            then: None,
        },
    ];
    let facts = Facts::fold(&events);
    assert!(facts.rerunning("build"), "{:?}", facts.sent_back);
    let mut done = events;
    done.push(built("c2"));
    assert_eq!(Facts::fold(&done).sent_back, None);
}

#[test]
fn a_check_result_that_is_not_a_loss_ends_the_streak_of_lost_checks() {
    let main_red = Event::CheckMainRed {
        job: JobId(3),
        commit: sha("c1"),
        what: "main is red".to_string(),
    };
    let failed = Event::CheckFailed {
        job: JobId(3),
        commit: sha("c1"),
        tests: Vec::new(),
        log: String::new(),
        running: None,
        named: false,
    };
    for between in [main_red, failed] {
        let events = [built("c1"), lost("c1"), lost("c1"), between, lost("c1")];
        assert_eq!(Facts::fold(&events).lost.len(), 1);
    }
    let passed = shipped("c1")[0].clone();
    let events = [built("c1"), lost("c1"), lost("c1"), passed, lost("c1")];
    assert_eq!(Facts::fold(&events).lost.len(), 1);
}

/// A command's result ends the streak of lost runs on one head, as a
/// check's does.
#[test]
fn a_command_result_ends_the_streak_of_lost_checks() {
    let passed = Event::CommandPassed {
        job: JobId(3),
        commit: sha("c1"),
        node: "format".to_string(),
        receipt: None,
    };
    let failed = Event::CommandFailed {
        job: JobId(3),
        commit: sha("c1"),
        node: "format".to_string(),
        files: Vec::new(),
        log: String::new(),
    };
    for between in [passed, failed] {
        let events = [built("c1"), lost("c1"), lost("c1"), between, lost("c1")];
        assert_eq!(Facts::fold(&events).lost.len(), 1);
    }
}

#[test]
fn a_new_head_ends_the_streak_of_lost_checks() {
    let events = [
        built("c1"),
        lost("c1"),
        lost("c1"),
        built("c2"),
        built("c1"),
    ];
    assert!(Facts::fold(&events).lost.is_empty());
    let events = [built("c1"), lost("c1"), lost("c1"), lost("c1")];
    assert_eq!(Facts::fold(&events).lost.len(), 3);
}

fn reviewed(findings: &[i64]) -> Event {
    review(ReviewKind::Code, findings)
}

fn review(kind: ReviewKind, findings: &[i64]) -> Event {
    Event::Reviewed {
        node: None,
        job: JobId(3),
        review: ReviewId(1),
        commit: sha("c1"),
        findings: findings.iter().copied().map(FindingId).collect(),
        kind,
        causes: Vec::new(),
    }
}

fn asked(questions: &[&str]) -> Event {
    Event::QuestionsAsked {
        job: JobId(9),
        questions: questions.iter().map(|q| q.to_string()).collect(),
        description: Default::default(),
        warning: None,
        node: None,
    }
}

/// A record up to a first review that left `findings` open.
fn up_to_review(findings: &[i64]) -> Vec<Event> {
    let mut events = vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
        Event::PrOpened { pr: PrNumber(5) },
    ];
    events.extend(shipped("c1"));
    events.push(reviewed(findings));
    events.push(review(ReviewKind::Behaviour, &[]));
    events
}

fn fixed(commit: &str, round: u32) -> Event {
    Event::Fixed {
        job: JobId(4),
        commit: sha(commit),
        report: None,
        round,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    }
}

fn verified(commit: &str, open: &[i64], surveyor: &[i64]) -> Event {
    let ids = |ids: &[i64]| ids.iter().copied().map(FindingId).collect();
    Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(5),
        commit: sha(commit),
        open: ids(open),
        surveyor: ids(surveyor),
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
    }
}

/// One whole round that leaves finding `number` open, and only it: fix,
/// check, push, CI, verify.
fn round(number: u32) -> Vec<Event> {
    round_open(number, &[i64::from(number)], &[])
}

/// One whole round whose verify leaves `open` open and holds `surveyor`.
fn round_open(number: u32, open: &[i64], surveyor: &[i64]) -> Vec<Event> {
    let commit = format!("f{number}");
    let mut events = vec![fixed(&commit, number)];
    events.extend(shipped(&commit));
    events.push(verified(&commit, open, surveyor));
    events
}

/// Check n is a job of Actions run n, on its first attempt.
fn pr_read(head: &str, state: PrState, checks: &[CheckState]) -> PrRead {
    pr_read_at(head, state, checks, 1)
}

fn pr_read_at(head: &str, state: PrState, checks: &[CheckState], attempt: u32) -> PrRead {
    let checks = checks.iter().enumerate().map(|(index, state)| Check {
        name: format!("check-{index}"),
        state: *state,
        run: Some(RunAttempt {
            run: index as i64,
            attempt,
        }),
        queued: false,
        platform: None,
        conclusion: state.conclusion(),
    });
    PrRead::Ready(PrSnapshot {
        head: sha(head),
        state,
        checks: checks.collect(),
        mergeable: Mergeable::Mergeable,
        merge_commit: None,
        behind: false,
        draft: false,
    })
}

fn at(events: &[Event], pr: Option<&PrRead>) -> Position {
    position(TicketKind::Task.into(), events, pr).position
}

fn ruled(findings: &[i64]) -> Event {
    Event::Unparked {
        by: "surveyor".to_string(),
        ruling: Some("D-1-1".to_string()),
        findings: findings.iter().copied().map(FindingId).collect(),
        not_a_gap: false,
        causes: Default::default(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    }
}

fn parked(step: Step, reason: ParkReason) -> Event {
    Event::Parked(ParkReport {
        step,
        reason,
        seen: String::new(),
        logs: Vec::new(),
    })
}

fn unparked(ruling: Option<&str>) -> Event {
    Event::Unparked {
        by: "flywheel".to_string(),
        ruling: ruling.map(str::to_string),
        findings: Vec::new(),
        not_a_gap: false,
        causes: Default::default(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    }
}

fn unparked_by(who: &str) -> Event {
    let mut event = unparked(None);
    if let Event::Unparked { by, .. } = &mut event {
        *by = who.to_string();
    }
    event
}

/// GitHub accepted a rerun of Actions run `run` on `commit`, to attempt 2.
fn rerun(commit: &str, run: i64) -> Event {
    Event::RerunRequested {
        checks: Vec::new(),
        commit: sha(commit),
        tests: Vec::new(),
        runs: vec![RunAttempt { run, attempt: 2 }],
    }
}

fn refused(commit: &str, count: u32) -> Event {
    Event::MergeRefused {
        commit: sha(commit),
        message: "Base branch was modified".to_string(),
        count,
    }
}

fn reason(position: Position) -> Option<ParkReason> {
    match position {
        Position::Park(report) => Some(report.reason),
        _ => None,
    }
}

fn other(name: &str) -> Event {
    Event::Other {
        name: name.to_string(),
        payload: serde_json::json!({"tier": "deep", "by": "surveyor"}),
    }
}

/// The pipeline before review moved ahead of the first push: check →
/// publish → wait_ci → the reviews → merge. A test whose record is
/// written in that order, pushed before any review, places it here.
fn publish_first() -> &'static Pipeline {
    let mut pipeline = Pipeline::default_pipeline().clone();
    for (from, outcome, to) in [
        ("check", "pass", "publish"),
        ("wait_ci", "pass", "code_review"),
        ("second_review", "approved", "merge"),
    ] {
        let node = pipeline.nodes.iter_mut().find(|n| n.name == from).unwrap();
        node.edges.retain(|(o, _)| o != outcome);
        node.edges.push((outcome.to_string(), to.to_string()));
    }
    pipeline.name = "publish_first".to_string();
    Pipeline::keep(pipeline)
}

/// [`at`] on [`publish_first`].
fn at_published(events: &[Event], pr: Option<&PrRead>) -> Position {
    let shape = Shape::from(TicketKind::Task).on(publish_first());
    position(shape, events, pr).position
}
