//! A run cancelled for a red main's fix (`ci.cancelled_for_fix`) gives no
//! verdict, whichever attempt GitHub cancelled (t-913).

use super::*;
use crate::conductor::CI_CANCELLED_FOR_FIX;
use serde_json::json;

fn cancelled_for_fix(payload: serde_json::Value) -> Vec<Event> {
    let mut events = up_to_review(&[]);
    events.truncate(6);
    events.push(Event::Other {
        name: CI_CANCELLED_FOR_FIX.to_string(),
        payload,
    });
    events
}

/// Check 0 failed on run 0 at `attempt`, ended `conclusion`.
fn failed(attempt: u32, conclusion: &str) -> PrRead {
    let mut read = pr_read_at("c1", PrState::Open, &[CheckState::Failed], attempt);
    let PrRead::Ready(snapshot) = &mut read else {
        unreachable!()
    };
    snapshot.checks[0].conclusion = Some(conclusion.to_string());
    read
}

const WAITS: Position = Position::Wait {
    step: Step::WaitCi,
    on: Wait::Rerun,
};

#[test]
fn a_later_attempt_ended_cancelled_is_no_verdict() {
    // Recorded at attempt 1; the run was rerun before the cancel landed, so
    // GitHub cancelled attempt 2.
    let events = cancelled_for_fix(json!({"run": 0, "attempt": 1, "for": "t-2"}));
    assert_eq!(at_published(&events, Some(&failed(1, "cancelled"))), WAITS);
    assert_eq!(at_published(&events, Some(&failed(2, "cancelled"))), WAITS);
    assert_eq!(at_published(&events, Some(&failed(3, "cancelled"))), WAITS);
}

#[test]
fn an_attempt_before_the_one_cancelled_still_waits() {
    let events = cancelled_for_fix(json!({"run": 0, "attempt": 2, "for": "t-2"}));
    assert_eq!(at_published(&events, Some(&failed(1, "failure"))), WAITS);
}

#[test]
fn a_dependency_failure_in_the_attempt_cancelled_for_a_fix_has_no_verdict() {
    let events = cancelled_for_fix(json!({"run": 0, "attempt": 1, "for": "t-2"}));
    assert_eq!(at_published(&events, Some(&failed(1, "failure"))), WAITS);
}

#[test]
fn a_failure_at_or_after_the_attempt_cancelled_is_judged() {
    let events = cancelled_for_fix(json!({"run": 0, "attempt": 1, "for": "t-2"}));
    for attempt in [1, 2] {
        assert_eq!(
            at_published(&events, Some(&failed(attempt, "failure"))),
            Position::Run(Step::RerunCi),
            "attempt {attempt}"
        );
    }
}

#[test]
fn another_run_cancelled_is_judged() {
    let events = cancelled_for_fix(json!({"run": 9, "attempt": 1, "for": "t-2"}));
    assert_eq!(
        at_published(&events, Some(&failed(1, "cancelled"))),
        Position::Run(Step::RerunCi)
    );
}

#[test]
fn an_event_without_an_attempt_hides_any_cancelled_attempt_and_no_failure() {
    let events = cancelled_for_fix(json!({"run": 0, "for": "t-2"}));
    let facts = Facts::fold(&events);
    assert_eq!(
        facts.cancelled_runs,
        vec![CancelledRun {
            run: 0,
            attempt: None
        }]
    );
    for attempt in [1, 2] {
        assert_eq!(
            at_published(&events, Some(&failed(attempt, "cancelled"))),
            WAITS
        );
        assert_eq!(
            at_published(&events, Some(&failed(attempt, "failure"))),
            Position::Run(Step::RerunCi)
        );
    }
}
