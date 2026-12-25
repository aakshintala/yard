//! `[models] review_family = "prefer_different"` through the conductor
//! (`docs/design/models.md`, sections 1 and 3).
//!
//! Holds: Tickets whose review runs on a family that wrote the change, and
//! the second review's order under the setting.
//!
//! Edit it for: A case for the review family setting.

use yard::config::ReviewFamily;

use super::nodes_and_second_review::{
    approve, pushed_head, second_review_conductor, second_review_world,
};
use super::*;

/// [`second_review_conductor`] under `prefer_different`.
fn preferring(world: &World) -> Conductor<'_> {
    let mut conductor = second_review_conductor(world);
    conductor.config_mut().models.review_family = ReviewFamily::PreferDifferent;
    conductor
}

/// Each review job's model and whether its pick says it ran on an author's
/// family, oldest first.
fn reviews(world: &World, ticket: TicketId) -> Vec<(String, bool)> {
    let events = world.store.events(ticket).unwrap();
    let jobs = world.store.jobs(ticket).unwrap();
    jobs.into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .map(|job| {
            let picked = events
                .iter()
                .find(|e| e.name == "job.model_picked" && e.payload["job"] == job.id.0)
                .unwrap();
            let on_author = picked.payload["author_family"] == true;
            (job.model.unwrap(), on_author)
        })
        .collect()
}

const NAMED: &str = "crates/loop/src/reviewer/mod.rs";

/// One family: the first and the second review run on it, each marked, in
/// a session that is not the build's, and the clean second review merges.
#[test]
fn one_family_reviews_both_times_in_sessions_of_their_own() {
    let world = second_review_world(&[("a-2", "a")]);
    world.jobs.resumable();
    world.git.set_changed_paths(&[NAMED]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &preferring(&world), ticket),
        Outcome::Done
    );

    let ran = ("a-2".to_string(), true);
    assert_eq!(reviews(&world, ticket), [ran.clone(), ran]);
    assert!(
        world
            .jobs
            .resumed_specs()
            .iter()
            .all(|spec| spec.kind != JobKind::Review)
    );
}

/// The second review takes a family no build, fix or first review job used,
/// and else a first reviewer's that wrote nothing: neither is marked.
#[test]
fn the_second_review_takes_an_unused_family_before_a_first_reviewer_s() {
    for (list, models) in [
        (
            &[("a-2", "a"), ("b-1", "b"), ("c-1", "c")][..],
            ["b-1", "c-1"],
        ),
        (&[("a-2", "a"), ("b-1", "b")][..], ["b-1", "b-1"]),
    ] {
        let world = second_review_world(list);
        world.git.set_changed_paths(&[NAMED]);
        let ticket = world.ticket(TicketKind::Task, &[]);

        assert_eq!(
            drive_with(&world, &preferring(&world), ticket),
            Outcome::Done
        );

        let models = models.map(|model| (model.to_string(), false));
        assert_eq!(reviews(&world, ticket), models);
    }
}

/// A fix on the second reviewer's family leaves its clean review standing.
#[test]
fn a_fix_on_the_second_reviewer_s_family_does_not_void_that_review() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .jobs
        .use_list(JobKind::Fix, Tier::Normal, vec![entry("c-2", "c")]);
    world
        .jobs
        .use_list(JobKind::Verify, Tier::Normal, vec![entry("b-2", "b")]);
    world.git.set_changed_paths(&[NAMED]);
    let review = |findings| JobOutput::Review {
        findings,
        blocks_main: vec![],
        notes: Vec::new(),
    };
    let finding = (
        "The reviewer drops a finding it cannot parse.".to_string(),
        Cause::Implementation,
    );
    for findings in [vec![], vec![finding]] {
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review(findings));
    }
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &preferring(&world), ticket),
        Outcome::Done
    );

    assert!(world.job_kinds().contains(&JobKind::Fix));
}

/// A change to what a required check does still waits for the role.
#[test]
fn a_required_check_change_still_waits_for_the_role() {
    let world = second_review_world(&[("a-2", "a")]);
    world.git.set_changed_paths(&["scripts/check"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = preferring(&world);

    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));

    approve(&world, ticket, "surveyor", &pushed_head(&world, ticket));
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
}
