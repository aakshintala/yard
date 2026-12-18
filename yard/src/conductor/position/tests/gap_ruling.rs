//! One ruling is enough (t-616): the fold side of a `spec_gap` ruling.

use super::*;

/// One ruling is enough (t-616): a gap the verify also held for
/// surveyor is decided by the `spec_gap` park's ruling, so the fix step
/// runs a fix for it and parks no `surveyor`, now or after a later
/// verify holds it again.
#[test]
fn a_spec_gap_ruling_decides_a_gap_held_for_surveyor_and_the_fix_runs() {
    let mut events = up_to_review(&[1, 2]);
    let mut round = round_open(1, &[2], &[2]);
    if let Some(Event::Verified { causes, .. }) = round.last_mut() {
        causes.insert(FindingId(2), Cause::SpecGap);
    }
    events.extend(round);
    assert_eq!(
        at(&events, None),
        park(Step::Fix, ParkReason::SpecGap, "spec gap: [2]".to_string())
    );
    events.push(parked(Step::Fix, ParkReason::SpecGap));
    events.push(ruled(&[2]));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    let facts = Facts::fold(&events);
    assert_eq!(facts.open_findings, [FindingId(2)]);
    assert!(facts.surveyor.is_empty());
    // The fix's verify holds it for surveyor again: still decided. (Left
    // open twice, it parks `finding_stuck`, never `surveyor`.)
    events.extend(round_open(2, &[2], &[2]));
    assert!(Facts::fold(&events).surveyor.is_empty());
    assert!(!matches!(
        at(&events, None),
        Position::Park(ParkReport {
            reason: ParkReason::Surveyor,
            ..
        })
    ));
}

/// Admin's approval of the due head stands in for the configured role's
/// (identities.md, section 1): the second review does not run, while a
/// third role's approval still does not count.
#[test]
fn an_admin_approval_suppresses_the_second_review() {
    let mut events = vec![claimed(), built("c1")];
    events.extend(shipped("c1"));
    events.push(Event::SecondReviewDue {
        head: sha("c1"),
        paths: vec!["src".to_string()],
        check: Vec::new(),
        role: "design".to_string(),
    });
    assert!(Facts::fold(&events).second_review_runs());
    events.push(Event::SecondReviewApproved {
        role: "flywheel".to_string(),
        head: sha("c1"),
    });
    assert!(Facts::fold(&events).second_review_runs());
    events.push(Event::SecondReviewApproved {
        role: crate::store::ADMIN.to_string(),
        head: sha("c1"),
    });
    assert!(!Facts::fold(&events).second_review_runs());
}
