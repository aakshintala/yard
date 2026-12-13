//! No open finding is no surveyor hold (t-726).

use super::*;

/// A ticket placed at fix by a ruling with no open findings runs its fix
/// job; `all` over an empty list once parked it for surveyor on nothing.
#[test]
fn a_fix_placed_with_no_open_findings_runs_and_does_not_park() {
    let mut events = up_to_review(&[]);
    events.push(Event::TicketPlaced {
        node: "fix".to_string(),
        by: "coordinator".to_string(),
        decision: "D-719-2".to_string(),
    });
    let facts = Facts::fold(&events);
    assert!(facts.open_findings.is_empty());
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
}

/// One open finding held for surveyor still parks for surveyor, naming it.
#[test]
fn one_open_finding_held_for_surveyor_parks_naming_it() {
    let mut events = up_to_review(&[2]);
    events.extend(round_open(1, &[2], &[2]));
    let Position::Park(report) = at(&events, None) else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Fix);
    assert_eq!(report.reason, ParkReason::Surveyor);
    let named = format!(": {}", FindingId(2));
    assert!(report.seen.ends_with(&named), "{}", report.seen);
}
