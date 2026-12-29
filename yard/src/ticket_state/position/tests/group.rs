//! The walk of a `group` node (pipeline.md section 1, "Groups").

use super::*;
use crate::ticket_state::pipeline::{Node, NodeType};

/// The default with its check and both reviews as one group, and no repair
/// node.
fn grouped() -> Pipeline {
    let mut pipeline = Pipeline::default_pipeline().clone();
    pipeline.nodes.retain(|node| node.name != "repair");
    let members = ["check", "code_review", "behaviour_review"];
    for node in &mut pipeline.nodes {
        if members.contains(&node.name.as_str()) {
            node.edges.clear();
        }
        for (_, to) in &mut node.edges {
            if to == "check" {
                *to = "verdicts".to_string();
            }
        }
    }
    let mut group = Node::new(
        "verdicts",
        NodeType::Group,
        &[("pass", "publish"), ("fail", "fix")],
    );
    group.members = members.map(String::from).into();
    pipeline.nodes.push(group);
    pipeline
}

fn walked(events: &[Event]) -> Step {
    grouped().walk(TicketKind::Task.into(), &Facts::fold(events))
}

fn checked(commit: &str) -> Event {
    shipped(commit).remove(0)
}

/// Built, with the group's check passed on the head.
fn to_the_reviews() -> Vec<Event> {
    vec![claimed(), asked(&[]), built("c1"), checked("c1")]
}

fn failed(commit: &str) -> Event {
    Event::CheckFailed {
        job: JobId(2),
        commit: sha(commit),
        tests: vec!["widgets::a".to_string()],
        log: String::new(),
        running: None,
        named: true,
    }
}

/// The review node the walk stops at.
fn next_review(events: &[Event]) -> String {
    let pipeline = grouped();
    let due = pipeline.review_due(TicketKind::Task.into(), &Facts::fold(events));
    due.unwrap().name.clone()
}

#[test]
fn every_member_runs_in_order_before_the_group_passes() {
    let mut events = to_the_reviews();
    let check = events.pop().unwrap();
    assert_eq!(walked(&events), Step::Check);
    events.push(check);
    assert_eq!(walked(&events), Step::Review);
    assert_eq!(next_review(&events), "code_review");
    events.push(reviewed(&[]));
    assert_eq!(walked(&events), Step::Review);
    assert_eq!(next_review(&events), "behaviour_review");
    events.push(review(ReviewKind::Behaviour, &[]));
    assert_eq!(walked(&events), Step::Push);
}

#[test]
fn the_fix_waits_for_the_last_review_whichever_found_something() {
    for (code, behaviour) in [(&[1][..], &[][..]), (&[], &[2]), (&[1], &[2])] {
        let mut events = to_the_reviews();
        events.push(reviewed(code));
        assert_eq!(walked(&events), Step::Review);
        assert_eq!(next_review(&events), "behaviour_review");
        events.push(review(ReviewKind::Behaviour, behaviour));
        assert_eq!(walked(&events), Step::Fix);
        // The fix's head goes through the group again: check, then verify.
        events.push(round(1).remove(0));
        assert_eq!(walked(&events), Step::Check);
        events.push(checked("f1"));
        assert_eq!(walked(&events), Step::Verify);
    }
}

#[test]
fn a_fix_that_leaves_the_head_runs_the_groups_check_again() {
    let mut events = to_the_reviews();
    events.push(reviewed(&[1]));
    events.push(review(ReviewKind::Behaviour, &[]));
    let mut fixed = round(1).remove(0);
    if let Event::Fixed { commit, .. } = &mut fixed {
        *commit = sha("c1");
    }
    events.push(fixed);
    assert_eq!(walked(&events), Step::Check);
    events.push(checked("c1"));
    assert_eq!(walked(&events), Step::Verify);
}

/// A failed check stops no other member: the reviews go on, then the fix
/// starts, and the check runs first on the head it made (D-1738-1).
#[test]
fn a_failed_check_goes_to_the_fix_once_the_reviews_have_ended() {
    let mut events = to_the_reviews();
    events.pop();
    events.push(failed("c1"));
    assert_eq!(walked(&events), Step::Review);
    events.push(reviewed(&[]));
    events.push(review(ReviewKind::Behaviour, &[]));
    assert_eq!(walked(&events), Step::Fix);
    let fixed = Event::CheckFixed {
        job: JobId(9),
        commit: sha("c2"),
        report: None,
        node: None,
    };
    assert_eq!(grouped().node_of(&fixed).unwrap().name, "fix");
    events.push(fixed);
    assert_eq!(walked(&events), Step::Check);
    let facts = Facts::fold(&events);
    assert_eq!((facts.fixes, facts.check_fixes), (0, 1));
}

/// A repair of a named node that is gone is still gone, and so is a
/// node-less one where the check is in no group.
#[test]
fn only_a_groups_check_owns_a_repair_that_names_no_node() {
    let repaired = |node: Option<&str>| Event::CheckRepaired {
        job: JobId(3),
        commit: sha("r1"),
        node: node.map(String::from),
    };
    assert!(grouped().node_of(&repaired(Some("mend"))).is_err());
    let mut alone = Pipeline::default_pipeline().clone();
    alone.nodes.retain(|node| node.name != "repair");
    assert!(alone.node_of(&repaired(None)).is_err());
}

#[test]
fn a_ticket_placed_at_a_member_starts_at_its_group() {
    let mut events = to_the_reviews();
    events.push(Event::TicketPlaced {
        node: "behaviour_review".to_string(),
        by: "surveyor".to_string(),
        decision: "D-1-1".to_string(),
        after_job: None,
    });
    assert_eq!(walked(&events), Step::Review);
}

#[test]
fn a_ci_fix_goes_through_the_group_and_is_verified() {
    let mut events = to_the_reviews();
    events.push(reviewed(&[]));
    events.push(review(ReviewKind::Behaviour, &[]));
    events.push(Event::CiFailed {
        commit: sha("c1"),
        checks: vec!["ci".to_string()],
        rerun_failed: false,
        new: Vec::new(),
        jobs: Vec::new(),
        build_failed: Vec::new(),
        tests: Vec::new(),
    });
    let mut fixed = round(1).remove(0);
    if let Event::Fixed { node, .. } = &mut fixed {
        *node = Some("fix_ci".to_string());
    }
    events.push(fixed);
    assert_eq!(walked(&events), Step::Check);
    events.push(checked("f1"));
    assert_eq!(walked(&events), Step::Verify);
}
