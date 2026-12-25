//! The `fix_ci` node: a CI failure that stood after wait_ci's own rerun
//! starts a fix_ci round at once, under `limit = {alert=3, park=5,
//! reason="ci_failed"}` (ci-throughput.md, section 3).

use super::*;

fn waiting_for_ci() -> Vec<Event> {
    // The default order reviews before it publishes: both reviews are in
    // the record, and CI has not yet passed.
    let mut events = up_to_review(&[]);
    events.retain(|event| !matches!(event, Event::CiPassed { .. }));
    events
}

fn ci_failed(commit: &str, rerun_failed: bool) -> Event {
    Event::CiFailed {
        commit: sha(commit),
        checks: vec!["check-1".to_string()],
        rerun_failed,
        new: Vec::new(),
        jobs: Vec::new(),
        tests: Vec::new(),
    }
}

fn flake(commit: &str) -> Event {
    Event::FlakeSuspected {
        job: JobId(9),
        commit: sha(commit),
        what: "passed 5 times locally".to_string(),
    }
}

fn fixed_ci(job: i64, commit: &str, round: u32) -> Event {
    Event::Fixed {
        job: JobId(job),
        commit: sha(commit),
        round,
        report: None,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: Some("fix_ci".to_string()),
    }
}

fn derived(events: &[Event], pr: &PrRead) -> Derived {
    position(TicketKind::Task.into(), events, Some(pr))
}

#[test]
fn a_ci_failure_runs_fix_ci_at_once_and_its_fix_goes_back_through_check() {
    let mut events = waiting_for_ci();
    events.push(rerun("c1", 1));
    events.push(ci_failed("c1", false));
    let failed = pr_read_at(
        "c1",
        PrState::Open,
        &[CheckState::Passed, CheckState::Failed],
        2,
    );
    let now = derived(&events, &failed);
    assert_eq!(now.position, Position::Run(Step::Fix));
    assert_eq!((now.rounds.round, now.rounds.alert), (1, false));
    let facts = Facts::fold(&events);
    assert_eq!(facts.ci_failure.as_ref().unwrap().checks, ["check-1"]);

    // The fix's head goes through the local check, as a review fix's does.
    events.push(fixed_ci(4, "f1", 1));
    let facts = Facts::fold(&events);
    assert_eq!((facts.fix_ci_rounds, facts.ci_failure.is_none()), (1, true));
    // Review fix rounds are not touched: the round rule is the review's.
    assert_eq!(facts.fixes, 0);
    assert_eq!(at(&events, Some(&failed)), Position::Run(Step::Check));
}

#[test]
fn a_suspected_flake_counts_a_round_and_waits_on_the_rerun() {
    let mut events = waiting_for_ci();
    events.push(rerun("c1", 1));
    events.push(ci_failed("c1", false));
    events.push(flake("c1"));
    events.push(rerun("c1", 1));
    let facts = Facts::fold(&events);
    assert_eq!(facts.fix_ci_rounds, 1);
    assert_eq!(facts.flake_rerun, Some(sha("c1")));
    assert!(facts.ci_failure.is_none());
    // The rerun is pending: the ticket waits on CI, not on a fix.
    let pending = pr_read_at(
        "c1",
        PrState::Open,
        &[CheckState::Passed, CheckState::Pending],
        3,
    );
    assert!(matches!(
        at(&events, Some(&pending)),
        Position::Wait {
            step: Step::WaitCi,
            ..
        }
    ));
    // A second failure is the next round, told the rerun failed.
    events.push(ci_failed("c1", true));
    let failed = pr_read_at(
        "c1",
        PrState::Open,
        &[CheckState::Passed, CheckState::Failed],
        3,
    );
    let now = derived(&events, &failed);
    assert_eq!(now.position, Position::Run(Step::Fix));
    assert_eq!(now.rounds.round, 2);
    assert!(Facts::fold(&events).ci_failure.unwrap().rerun_failed);
}

#[test]
fn the_fix_ci_limit_alerts_at_round_3_and_parks_ci_failed_at_round_5() {
    let failed = pr_read_at(
        "c1",
        PrState::Open,
        &[CheckState::Passed, CheckState::Failed],
        2,
    );
    let mut events = waiting_for_ci();
    events.push(rerun("c1", 1));
    let mut seen = Vec::new();
    for round in 1..=5 {
        events.push(ci_failed("c1", round > 1));
        let now = derived(&events, &failed);
        seen.push((
            now.rounds.round,
            now.rounds.alert,
            reason(now.position.clone()),
        ));
        // Each round a blocked flake: it counts as a round all the same.
        events.push(flake("c1"));
    }
    assert_eq!(
        seen,
        [
            (1, false, None),
            (2, false, None),
            (3, true, None),
            (4, true, None),
            (5, true, Some(ParkReason::CiFailed)),
        ]
    );
    // A ruling on the park buys the next round.
    events.pop();
    events.push(parked(Step::Fix, ParkReason::CiFailed));
    events.push(unparked(Some("D-1-1")));
    let now = derived(&events, &failed);
    assert_eq!(now.position, Position::Run(Step::Fix));
}

/// A suspected flake's owed rerun finishes a round already counted: at the
/// fifth round's limit it neither parks nor alerts, so `fix_ci_step` can ask
/// again (F-4212, F-4213).
#[test]
fn an_owed_flake_rerun_at_the_round_limit_is_run_not_parked_or_alerted() {
    let failed = pr_read_at(
        "c1",
        PrState::Open,
        &[CheckState::Passed, CheckState::Failed],
        2,
    );
    let mut events = waiting_for_ci();
    events.push(rerun("c1", 1));
    for round in 1..=3 {
        events.push(ci_failed("c1", round > 1));
        events.push(fixed_ci(round + 10, "c1", round as u32));
    }
    events.push(ci_failed("c1", false));
    events.push(flake("c1"));
    let facts = Facts::fold(&events);
    assert_eq!((facts.fix_ci_rounds, facts.flake_owed.is_some()), (4, true));
    let now = derived(&events, &failed);
    assert_eq!(now.position, Position::Run(Step::Fix));
    assert!(!now.rounds.alert);
    // Once the rerun is recorded and fails, the fifth round is a new round
    // and parks.
    events.push(rerun("c1", 1));
    events.push(ci_failed("c1", true));
    assert_eq!(
        reason(derived(&events, &failed).position),
        Some(ParkReason::CiFailed)
    );
}
