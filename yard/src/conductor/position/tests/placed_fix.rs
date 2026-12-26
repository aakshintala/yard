//! A ticket brought in with its work done and placed at fix: its first fix
//! has no commit before it on record, so no verify can judge it (t-1696).

use super::*;

#[test]
fn placed_check_without_recorded_commit_runs_check() {
    let events = vec![
        Event::TicketPlaced {
            after_job: None,
            node: "check".to_string(),
            by: "coordinator".to_string(),
            decision: "D-1-1".to_string(),
        },
        claimed(),
    ];
    let facts = Facts::fold(&events);
    assert_eq!(facts.placed.as_deref(), Some("check"));
    assert!(facts.worktree.is_some());
    assert_eq!(facts.head, None);
    assert_eq!(facts.checked, None);
    let mut with_head = events.clone();
    with_head.push(built("c1"));
    assert_eq!(at(&with_head, None), Position::Run(Step::Check));
    assert_eq!(at(&events, None), Position::Run(Step::Check));
}

fn placed_at_fix() -> Vec<Event> {
    vec![
        claimed(),
        Event::TicketPlaced {
            after_job: None,
            node: "fix".to_string(),
            by: "coordinator".to_string(),
            decision: "D-1-1".to_string(),
        },
    ]
}

fn fixed(commit: &str, findings: &[i64]) -> Event {
    Event::Fixed {
        job: JobId(1),
        commit: sha(commit),
        round: 1,
        report: None,
        findings: findings.iter().copied().map(FindingId).collect(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: Some("fix".to_string()),
    }
}

fn check_failed(commit: &str) -> Event {
    Event::CheckFailed {
        job: JobId(2),
        commit: sha(commit),
        tests: vec!["a_test".to_string()],
        running: None,
        log: "check.log".to_string(),
        named: true,
    }
}

fn review_of(commit: &str, kind: ReviewKind, findings: &[i64]) -> Event {
    let mut event = review(kind, findings);
    if let Event::Reviewed { commit: read, .. } = &mut event {
        *read = sha(commit);
    }
    event
}

/// Push, PR and CI for `commit`, whose check and reviews are done.
fn published(commit: &str) -> Vec<Event> {
    let mut events = shipped(commit).split_off(1);
    events.push(Event::PrOpened { pr: PrNumber(5) });
    events
}

fn green(commit: &str) -> PrRead {
    pr_read(commit, PrState::Open, &[CheckState::Passed])
}

/// t-1668's order: the finding goes to a fix, and that fix to a verify
/// from the first fix's commit.
#[test]
fn a_finding_on_the_first_fix_goes_to_a_fix_and_then_its_verify() {
    let mut events = placed_at_fix();
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    events.push(fixed("c1", &[]));
    assert_eq!(at(&events, None), Position::Run(Step::Check));
    events.push(shipped("c1")[0].clone());
    events.extend(published("c1"));
    assert_eq!(at(&events, Some(&green("c1"))), Position::Run(Step::Review));
    events.push(review_of("c1", ReviewKind::Code, &[]));
    assert_eq!(at(&events, Some(&green("c1"))), Position::Run(Step::Review));
    events.push(review_of("c1", ReviewKind::Behaviour, &[1]));
    assert_eq!(at(&events, Some(&green("c1"))), Position::Run(Step::Fix));

    events.push(fixed("c2", &[1]));
    events.extend(shipped("c2"));
    assert_eq!(at(&events, Some(&green("c2"))), Position::Run(Step::Verify));
    assert_eq!(Facts::fold(&events).fix_base, Some(sha("c1")));
}

/// The ticket already parked on the missing base: a plain unpark, with
/// nothing else recorded, sends its finding to a fix.
#[test]
fn a_plain_unpark_frees_a_ticket_parked_on_the_missing_base() {
    let mut events = placed_at_fix();
    events.push(fixed("c1", &[]));
    events.push(shipped("c1")[0].clone());
    events.extend(published("c1"));
    events.push(review_of("c1", ReviewKind::Code, &[]));
    events.push(review_of("c1", ReviewKind::Behaviour, &[1]));
    events.push(parked(Step::Verify, ParkReason::PassFailed));
    events.push(unparked(None));
    assert_eq!(at(&events, Some(&green("c1"))), Position::Run(Step::Fix));
}

/// t-1617's order: the check fails on the first fix and a second commit
/// follows before any review, from a repair or from another fix.
#[test]
fn a_failed_check_and_a_second_fix_before_any_review_never_lack_a_base() {
    let repaired = Event::CheckRepaired {
        job: JobId(3),
        commit: sha("c2"),
        node: None,
    };
    for second in [repaired, fixed("c2", &[])] {
        for found in [&[][..], &[1][..]] {
            let mut events = placed_at_fix();
            events.push(fixed("c1", &[]));
            events.push(check_failed("c1"));
            assert_eq!(at(&events, None), Position::Run(Step::Check));
            events.push(second.clone());
            events.extend(shipped("c2"));
            events.push(Event::PrOpened { pr: PrNumber(5) });
            assert_eq!(at(&events, Some(&green("c2"))), Position::Run(Step::Review));
            events.push(review_of("c2", ReviewKind::Code, &[]));
            events.push(review_of("c2", ReviewKind::Behaviour, found));
            let expected = match (&second, found) {
                // The second fix has the first's commit to diff from.
                (Event::Fixed { .. }, _) => Step::Verify,
                (_, []) => Step::Merge,
                _ => Step::Fix,
            };
            assert_eq!(at(&events, Some(&green("c2"))), Position::Run(expected));
            let base = Facts::fold(&events).fix_base;
            assert_eq!(base.is_some(), expected == Step::Verify);
        }
    }
}

/// Clean reviews have read the whole change: the ticket is published and
/// merged with no verify, whichever side of the publish the reviews are.
#[test]
fn clean_reviews_of_the_first_fix_go_on_to_publish_and_merge() {
    let mut events = placed_at_fix();
    events.push(fixed("c1", &[]));
    events.push(shipped("c1")[0].clone());
    let mut reviewed_first = events.clone();
    reviewed_first.push(review_of("c1", ReviewKind::Code, &[]));
    reviewed_first.push(review_of("c1", ReviewKind::Behaviour, &[]));
    assert_eq!(at(&reviewed_first, None), Position::Run(Step::Push));
    reviewed_first.extend(published("c1"));
    assert_eq!(
        at(&reviewed_first, Some(&green("c1"))),
        Position::Run(Step::Merge)
    );

    events.extend(published("c1"));
    events.push(review_of("c1", ReviewKind::Code, &[]));
    events.push(review_of("c1", ReviewKind::Behaviour, &[]));
    assert_eq!(
        at_published(&events, Some(&green("c1"))),
        Position::Run(Step::Merge)
    );
}
