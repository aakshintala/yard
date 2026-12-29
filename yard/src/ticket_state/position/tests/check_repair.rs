//! Check repairs must not waste full reviews or publish unread model changes.

use super::*;

fn pipeline() -> &'static Pipeline {
    crate::conductor::pipeline_load::load(include_str!("../../../../deploy/pipelines/yard.toml"))
        .unwrap()
        .get("yard")
        .unwrap()
}

fn walked(events: &[Event]) -> Step {
    let pipeline = pipeline();
    pipeline.walk(
        Shape::from(TicketKind::Task).on(pipeline),
        &Facts::fold(events),
    )
}

fn approved() -> Vec<Event> {
    let mut events = up_to_review(&[]);
    events.retain(|event| {
        !matches!(
            event,
            Event::Checked { .. } | Event::Pushed { .. } | Event::CiPassed { .. }
        )
    });
    events
}

fn failed(head: &str) -> Event {
    Event::CheckFailed {
        job: JobId(10),
        commit: sha(head),
        tests: vec!["widget".into()],
        log: String::new(),
        running: None,
        named: true,
    }
}

fn repair(head: &str) -> Event {
    Event::CheckRepaired {
        job: JobId(11),
        commit: sha(head),
        node: Some("repair".into()),
    }
}

fn verified(head: &str, new: &[i64]) -> Event {
    let mut event = round_open(1, new, &[]).pop().unwrap();
    if let Event::Verified { commit, .. } = &mut event {
        *commit = sha(head);
    }
    event
}

fn checked(head: &str) -> Event {
    shipped(head).remove(0)
}

#[test]
fn an_approved_head_repair_is_verified_then_checked_then_pushed() {
    let mut events = approved();
    assert_eq!(walked(&events), Step::Check);
    events.push(failed("c1"));
    assert_eq!(walked(&events), Step::Check);
    events.push(repair("r1"));
    assert_eq!(walked(&events), Step::Verify);
    let facts = Facts::fold(&events);
    assert_eq!(facts.fix_base, Some(sha("c1")));
    assert_eq!(facts.fixes, 0);
    events.push(verified("r1", &[]));
    assert_eq!(walked(&events), Step::Check);
    events.push(checked("r1"));
    assert_eq!(walked(&events), Step::Push);
}

#[test]
fn two_repairs_before_verify_keep_the_first_base_and_newest_head() {
    let mut events = approved();
    events.extend([failed("c1"), repair("r1"), failed("r1"), repair("r2")]);
    let facts = Facts::fold(&events);
    assert_eq!(facts.fix_base, Some(sha("c1")));
    assert_eq!(facts.head, Some(sha("r2")));
    assert_eq!(walked(&events), Step::Verify);
    events.push(verified("r2", &[]));
    assert_eq!(walked(&events), Step::Check);
    events.push(checked("r2"));
    assert_eq!(walked(&events), Step::Push);
}

#[test]
fn a_p1_in_the_repair_goes_to_fix_not_publish() {
    let mut events = approved();
    events.extend([failed("c1"), repair("r1"), verified("r1", &[42])]);
    assert_eq!(walked(&events), Step::Fix);
}

#[test]
fn unread_nodes_still_review_and_read_nodes_keep_their_reading() {
    for partial in [false, true] {
        let mut events = vec![claimed(), asked(&[]), built("c1")];
        if partial {
            events.push(review(ReviewKind::Code, &[]));
        }
        events.extend([failed("c1"), repair("r1")]);
        assert_eq!(walked(&events), Step::Review);
        let facts = Facts::fold(&events);
        let node = pipeline()
            .review_due(TicketKind::Task.into(), &facts)
            .unwrap();
        assert_eq!(
            node.name,
            if partial {
                "behaviour_review"
            } else {
                "code_review"
            }
        );
        assert_eq!(facts.fix_unverified, partial);
    }
}

#[test]
fn a_waiting_review_fix_keeps_its_base_and_findings_over_the_repair() {
    let mut events = up_to_review(&[1]);
    events.push(round(1).remove(0));
    events.extend([failed("f1"), repair("r1")]);
    let facts = Facts::fold(&events);
    assert_eq!(facts.fix_base, Some(sha("c1")));
    assert_eq!(facts.open_findings, vec![FindingId(1)]);
    assert_eq!(walked(&events), Step::Verify);
}

#[test]
fn an_unchanged_repair_needs_no_verify_and_a_hand_or_adopted_head_needs_full_reviews() {
    let mut events = approved();
    events.extend([failed("c1"), repair("c1")]);
    assert_eq!(walked(&events), Step::Check);
    assert!(!Facts::fold(&events).fix_unverified);
    for moved in [
        Event::WorktreeMoved {
            commit: sha("hand"),
        },
        Event::HeadAdopted {
            commit: sha("hand"),
            from: sha("c1"),
            by: "role".into(),
            note: String::new(),
            rewritten: false,
            abandoned: None,
        },
    ] {
        let mut events = approved();
        events.push(moved);
        assert_eq!(walked(&events), Step::Review);
        assert!(Facts::fold(&events).reviewed_nodes.is_empty());
    }
}

#[test]
fn switching_keeps_a_failed_check_and_a_completed_repair_runnable() {
    for node in [None, Some("repair".to_string())] {
        let mut events = approved();
        events.push(failed("c1"));
        assert_eq!(pipeline().gone(&Facts::fold(&events)), None);
        assert_eq!(walked(&events), Step::Check);
        events.push(Event::CheckRepaired {
            job: JobId(11),
            commit: sha("r1"),
            node,
        });
        assert_eq!(pipeline().gone(&Facts::fold(&events)), None);
        assert_eq!(walked(&events), Step::Verify);
    }
}
