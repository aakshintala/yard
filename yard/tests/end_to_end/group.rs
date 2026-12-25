//! A repo whose check and reviews are one `group` node (pipeline.md section
//! 1, "Groups"): every member ends before the ticket goes on, once.

use super::*;

/// `check`, `code_review` and `behaviour_review` as the group `verdicts`,
/// and no repair node.
pub(super) const GROUPED: &str = r#"
[pipeline.grouped]
rounds_node = "fix"

[pipeline.grouped.questions]
type = "job"
brief = "questions"
done = "build"

[pipeline.grouped.build]
type = "job"
brief = "build"
done = "verdicts"

[pipeline.grouped.verdicts]
type = "group"
members = ["check", "code_review", "behaviour_review"]
pass = "publish"
fail = "fix"

[pipeline.grouped.check]
type = "check"

[pipeline.grouped.code_review]
type = "review"
kind = "code"

[pipeline.grouped.behaviour_review]
type = "review"
kind = "behaviour"

[pipeline.grouped.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "verdicts"

[pipeline.grouped.publish]
type = "publish"
done = "wait_ci"

[pipeline.grouped.wait_ci]
type = "wait_ci"
pass = "merge"

[pipeline.grouped.merge]
type = "merge"
"#;

pub(super) fn grouped_world() -> World {
    world_of(GROUPED)
}

/// A world whose repo runs the pipeline `grouped` of `text`.
pub(super) fn world_of(text: &str) -> World {
    let mut world = World::new();
    world.pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "grouped".to_string(),
        )),
    };
    world
}

/// The next job of `kind` leaves one finding, `text`.
pub(super) fn finds(world: &World, kind: JobKind, text: &str) {
    let output = JobOutput::Review {
        findings: vec![(text.to_string(), Cause::Implementation)],
        blocks_main: Vec::new(),
        notes: Vec::new(),
    };
    world.jobs.script(kind, JobState::Succeeded, output);
}

pub(super) fn fails_the_check(world: &World) {
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
}

/// Where `name` first is in `record`.
#[track_caller]
pub(super) fn at(record: &[String], name: &str) -> usize {
    let at = record.iter().position(|event| event == name);
    at.unwrap_or_else(|| panic!("no {name} in {record:?}"))
}

#[test]
fn both_reviews_findings_go_to_one_fix_job() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    finds(&world, JobKind::Review, "The widget drops its fourth item.");
    finds(&world, JobKind::Behaviour, "The screen shows no count.");

    assert_eq!(world.run(ticket), done());

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    let texts: Vec<&str> = fixes[0].findings.iter().map(|f| f.body.as_str()).collect();
    assert_eq!(
        texts,
        [
            "The widget drops its fourth item.",
            "The screen shows no count."
        ]
    );
    // Each review ran once, on the build's head, before the fix.
    assert_eq!(count(&world, JobKind::Review), 1);
    assert_eq!(count(&world, JobKind::Behaviour), 1);
    // The fix's head went through the group again before the one push.
    let record = world.record(ticket);
    let fixed = at(&record, "fix.done");
    let after = &record[fixed..];
    assert!(at(after, "check.done") < at(after, "verify.done"));
    assert!(at(after, "verify.done") < at(after, "push.done"));
    assert!(!record[..fixed].contains(&"push.done".to_string()));
    assert_eq!(world.git.pushed().len(), 1);
}

#[test]
fn a_ticket_publishes_once_the_check_passed_and_every_review_approved() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let reviews: Vec<usize> = (record.iter().enumerate())
        .filter(|(_, name)| *name == "review.done")
        .map(|(at, _)| at)
        .collect();
    assert_eq!(reviews.len(), 2, "{record:?}");
    assert!(at(&record, "check.done") < reviews[0]);
    assert!(reviews[1] < at(&record, "push.done"));
    assert_eq!(count(&world, JobKind::Fix), 0);
    // Each judged the head that was pushed.
    let pushed = world.git.pushed();
    assert_eq!(pushed.len(), 1);
    assert_eq!(checked(&world, ticket), [pushed[0].0.clone()]);
    for kind in [JobKind::Review, JobKind::Behaviour] {
        assert_eq!(jobs_of(&world, kind)[0].head, Some(pushed[0].clone()));
    }
}

/// The review jobs started after the ticket, reviewed and held at its merge,
/// was placed at `node`; it merges only after they end.
fn reviews_after_a_placement_at(node: &str) -> Vec<JobKind> {
    let world = grouped_world();
    let ticket = placed_reviews::ready_to_merge(&world, &world.conductor("lane-a"));
    let started = world.job_kinds().len();
    place_at(&world, ticket, node, "Read the count again.");

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let record = world.record(ticket);
    let after = &record[at(&record, "ticket.placed")..];
    let last = after.iter().rposition(|name| name == "review.done");
    assert!(last.unwrap() < at(after, "merge.done"), "{after:?}");
    let jobs = world.jobs.started()[started..].to_vec();
    for job in &jobs {
        assert!(job.brief.contains("Read the count again."), "{}", job.brief);
    }
    jobs.iter().map(|job| job.kind).collect()
}

/// t-1773: a placement at the group runs all its reviews again; one at a
/// member, that review and those after it.
#[test]
fn a_placement_at_the_group_or_a_member_runs_its_reviews_again() {
    let both = [JobKind::Review, JobKind::Behaviour];
    assert_eq!(reviews_after_a_placement_at("verdicts"), both);
    assert_eq!(reviews_after_a_placement_at("code_review"), both);
    assert_eq!(
        reviews_after_a_placement_at("behaviour_review"),
        [JobKind::Behaviour]
    );
}
