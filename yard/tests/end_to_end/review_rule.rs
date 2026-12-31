//! A repo's own `review` through the conductor (`docs/design/repo-policy.md`,
//! section 1, "What `review = "off"` does", and section 3, "Tickets under
//! way").
//!
//! Holds: Tickets whose repo asks for no review, and tickets under way when
//! the rule changes. Which models each value takes is in
//! `prefer_different.rs`.
//!
//! Edit it for: A case for what a repo's `review` makes of a ticket.

use super::nodes_and_second_review::{
    approve, pushed_head, second_review_conductor, second_review_world,
};
use super::placed_reviews::ready_to_merge;
use super::*;

const NAMED: &str = "crates/loop/src/reviewer/mod.rs";

/// [`second_review_conductor`] in a repo whose `review` is `rule`.
fn asking<'w>(world: &'w World, rule: &str) -> Conductor<'w> {
    let mut conductor = second_review_conductor(world);
    conductor.repo_mut().review = Some(rule.to_string());
    conductor
}

/// The next review job finds one blocking thing.
fn find_one(world: &World) {
    let finding = "The widget drops its fourth item without an error.";
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            findings: vec![(finding.to_string(), Cause::Implementation)],
            blocks_main: vec![],
            notes: Vec::new(),
        },
    );
}

fn count(world: &World, kind: JobKind) -> usize {
    world.job_kinds().iter().filter(|k| **k == kind).count()
}

/// No reviewer runs, nothing records a review, and the status on the merged
/// head says why.
#[test]
fn a_ticket_merges_with_review_off_and_no_review_of_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &asking(&world, "off"), ticket),
        Outcome::Done
    );

    assert_eq!(
        world.job_kinds(),
        [JobKind::Questions, JobKind::Build, JobKind::Check]
    );
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c1"), ReviewStatus::NotAsked)]
    );
    let record = world.record(ticket);
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
    assert!(!record.contains(&"review.done".to_string()), "{record:?}");
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
}

/// A named path still waits for its second review, or the role's approval.
#[test]
fn a_named_path_waits_for_its_second_review_with_review_off() {
    let world = second_review_world(&[("a-2", "a")]);
    world.git.set_changed_paths(&[NAMED]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = asking(&world, "off");

    let outcome = drive_with(&world, &conductor, ticket);
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::SecondReview(_),
                ..
            }
        ),
        "{outcome:?}"
    );

    approve(&world, ticket, "surveyor", &pushed_head(&world, ticket));
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(count(&world, JobKind::Review), 0);
}

/// The second review's blocking finding is fixed and verified before the
/// merge (D-3121-1).
#[test]
fn a_second_review_s_finding_is_fixed_and_verified_with_review_off() {
    let world = second_review_world(&[("b-1", "b")]);
    world
        .jobs
        .use_list(JobKind::Verify, Tier::Normal, vec![entry("b-1", "b")]);
    world.git.set_changed_paths(&[NAMED]);
    find_one(&world);
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &asking(&world, "off"), ticket),
        Outcome::Done
    );

    let reviewers = [
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Fix,
        JobKind::Verify,
    ];
    let ran: Vec<_> = world
        .job_kinds()
        .into_iter()
        .filter(|kind| reviewers.contains(kind))
        .collect();
    assert_eq!(ran, [JobKind::Review, JobKind::Fix, JobKind::Verify]);
    let events = world.store.events(ticket).unwrap();
    let at = |name: &str| events.iter().position(|e| e.name == name).unwrap();
    assert_eq!(events[at("review.done")].payload["node"], "second_review");
    assert_eq!(events[at("verify.done")].payload["node"], "second_review");
    assert!(at("verify.done") < at("merge.done"));
}

/// Turned off with a blocking finding open and its fix not verified: the
/// ticket merges with no verify, and the finding is still there to read.
#[test]
fn a_finding_open_when_review_is_turned_off_holds_nothing() {
    let world = second_review_world(&[("b-1", "b")]);
    // No verify may run on the author's own family.
    world
        .jobs
        .use_list(JobKind::Verify, Tier::Normal, vec![entry("a-1", "a")]);
    find_one(&world);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let stopped = drive_with(&world, &asking(&world, "different"), ticket);
    assert!(matches!(stopped, Outcome::Wait { .. }), "{stopped:?}");
    assert_eq!(world.store.open_findings(ticket).unwrap().len(), 1);

    assert_eq!(
        drive_with(&world, &asking(&world, "off"), ticket),
        Outcome::Done
    );

    assert_eq!(count(&world, JobKind::Verify), 0);
    assert_eq!(world.store.open_findings(ticket).unwrap().len(), 1);
}

/// Turned on: a head no review read is reviewed before it merges.
#[test]
fn a_head_with_no_review_is_reviewed_once_review_is_turned_on() {
    let world = second_review_world(&[("b-1", "b")]);
    let ticket = ready_to_merge(&world, &asking(&world, "off"));
    assert_eq!(count(&world, JobKind::Review), 0);

    assert_eq!(
        drive_with(&world, &asking(&world, "different"), ticket),
        Outcome::Done
    );

    assert_eq!(count(&world, JobKind::Review), 1);
    assert_eq!(
        world.code_host.statuses().last(),
        Some(&(sha("c1"), ReviewStatus::Approved))
    );
}

/// Made `"different"`: a head reviewed by the author's own family is reviewed
/// again by another; one reviewed by another family is not.
#[test]
fn a_same_family_review_is_done_again_once_the_rule_is_different() {
    for (first, reviews) in [(("a-2", "a"), 2), (("b-1", "b"), 1)] {
        let world = second_review_world(&[first]);
        let ticket = ready_to_merge(&world, &asking(&world, "prefer_different"));
        assert_eq!(count(&world, JobKind::Review), 1);
        world
            .jobs
            .use_list(JobKind::Review, Tier::Normal, vec![entry("b-2", "b")]);

        assert_eq!(
            drive_with(&world, &asking(&world, "different"), ticket),
            Outcome::Done
        );

        assert_eq!(count(&world, JobKind::Review), reviews, "{first:?}");
    }
}
