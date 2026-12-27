//! A run cancelled for a red main's fix (`ci.cancelled_for_fix`) gives no
//! verdict, whichever attempt GitHub cancelled (t-913).

use super::*;
use crate::conductor::{CI_CANCELLED_FOR_FIX, CI_REQUEUED};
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

/// The cancel recorded and any refusal of it, the attempt and conclusion of
/// the failed check, and whether the ticket still waits for the rerun.
#[test]
fn only_the_attempt_cancelled_for_a_fix_has_no_verdict() {
    let judged = Position::Run(Step::RerunCi);
    // (run, attempt) cancelled, the attempt whose cancel was refused, the read.
    let cases = [
        // Recorded at attempt 1; the run was rerun before the cancel landed,
        // so GitHub cancelled attempt 2.
        ((0, 1), None, (1, "cancelled"), &WAITS),
        ((0, 1), None, (2, "cancelled"), &WAITS),
        ((0, 1), None, (3, "cancelled"), &WAITS),
        // An attempt before the one cancelled still waits.
        ((0, 2), None, (1, "failure"), &WAITS),
        // A dependency failure in the attempt cancelled.
        ((0, 1), None, (1, "failure"), &WAITS),
        // A refused cancel hides no genuine failure, nor does it drop a
        // later attempt's cancel.
        ((0, 1), Some(1), (1, "failure"), &judged),
        ((0, 2), Some(1), (2, "failure"), &WAITS),
        ((0, 1), None, (2, "failure"), &judged),
        // Another run cancelled.
        ((9, 1), None, (1, "cancelled"), &judged),
    ];
    for ((run, attempt), refused, (at, conclusion), expected) in cases {
        let mut events = cancelled_for_fix(json!({"run": run, "attempt": attempt, "for": "t-2"}));
        if let Some(refused) = refused {
            events.push(Event::Other {
                name: CI_REQUEUED.to_string(),
                payload: json!({"run": 0, "attempt": refused, "for": "t-2", "reason": "cancel refused"}),
            });
        }
        assert_eq!(
            at_published(&events, Some(&failed(at, conclusion))),
            *expected,
            "run {run} attempt {attempt}, refused {refused:?}, {conclusion} at {at}"
        );
    }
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
