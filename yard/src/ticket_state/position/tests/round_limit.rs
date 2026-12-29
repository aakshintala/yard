//! A fix limit's `per_unpark` and `max_round` (D-1199-1): Fiber's rule,
//! a park before round 3, one round per unpark and none past round 4.

use super::*;
use crate::ticket_state::rounds::{Limit, PAST_MAX_ROUND};

/// The default pipeline with its fix node's limit `limit`.
fn with_fix_limit(limit: Limit) -> Shape {
    let mut pipeline = Pipeline::default_pipeline().clone();
    let fix = pipeline.nodes.iter_mut().find(|n| n.name == "fix").unwrap();
    fix.limit = Some(limit);
    let pipeline: &'static Pipeline = Box::leak(Box::new(pipeline));
    Shape::from(TicketKind::Task).on(pipeline)
}

fn fiber() -> Shape {
    with_fix_limit(Limit {
        alert: None,
        park: 3,
        reason: ParkReason::RoundLimit,
        per_unpark: Some(1),
        max_round: Some(4),
    })
}

/// The park the record is at, appended to it as the conductor would.
fn parks(shape: Shape, events: &mut Vec<Event>) -> ParkReport {
    match position(shape, events, None).position {
        Position::Park(report) if report.reason == ParkReason::RoundLimit => {
            events.push(Event::Parked(report.clone()));
            report
        }
        other => panic!("expected a round_limit park, got {other:?}"),
    }
}

/// An unpark of a round_limit park: the acknowledgement, then the release.
fn unpark(events: &mut Vec<Event>) {
    events.push(Event::RoundsAcknowledged {
        by: "flywheel".to_string(),
    });
    events.push(unparked(None));
}

fn runs(shape: Shape, events: &[Event], round: u32) {
    let derived = position(shape, events, None);
    assert_eq!(derived.position, Position::Run(Step::Fix), "round {round}");
    assert_eq!(derived.rounds.round, round);
}

#[test]
fn one_round_per_unpark_and_none_past_max_round() {
    let shape = fiber();
    let mut events = up_to_review(&[1]);
    for number in 1..=2 {
        runs(shape, &events, number);
        events.extend(round(number));
    }
    // Round 3's park, one unpark, round 3.
    let report = parks(shape, &mut events);
    assert!(!report.seen.contains(PAST_MAX_ROUND), "{}", report.seen);
    unpark(&mut events);
    runs(shape, &events, 3);
    events.extend(round(3));
    // The park before round 4, one unpark, round 4.
    let report = parks(shape, &mut events);
    assert!(
        report.seen.starts_with("round 4 would start"),
        "{}",
        report.seen
    );
    unpark(&mut events);
    runs(shape, &events, 4);
    events.extend(round(4));
    // Round 5 is past max_round: it parks, and an acknowledgement does
    // not admit it (the store refuses the unpark too).
    let report = parks(shape, &mut events);
    assert!(
        report.seen.starts_with("round 5 is past max_round 4"),
        "{}",
        report.seen
    );
    assert!(
        report
            .seen
            .contains("close the ticket, split it, or raise max_round")
    );
    unpark(&mut events);
    let report = parks(shape, &mut events);
    assert!(report.seen.contains(PAST_MAX_ROUND));
}

#[test]
fn a_ruling_owed_fix_does_not_start_a_round_past_max_round() {
    let shape = fiber();
    let mut events = up_to_review(&[1]);
    (1..=4).for_each(|number| events.extend(round(number)));
    events.push(parked(Step::Fix, ParkReason::RoundLimit));
    events.push(unparked(Some("D-1-1")));
    let report = parks(shape, &mut events);
    assert!(report.seen.contains(PAST_MAX_ROUND), "{}", report.seen);
}

#[test]
fn an_ack_before_the_park_admits_one_round_under_per_unpark() {
    let shape = fiber();
    let mut events = up_to_review(&[1]);
    events.push(Event::RoundsAcknowledged {
        by: "flywheel".to_string(),
    });
    for number in 1..=2 {
        runs(shape, &events, number);
        events.extend(round(number));
    }
    parks(shape, &mut events);
}

#[test]
fn with_neither_key_one_unpark_admits_every_later_round() {
    let shape = with_fix_limit(Limit::ROUNDS);
    let mut events = up_to_review(&[1]);
    (1..=5).for_each(|number| events.extend(round(number)));
    parks(shape, &mut events);
    unpark(&mut events);
    for number in 6..=9 {
        runs(shape, &events, number);
        events.extend(round(number));
    }
}
