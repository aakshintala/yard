//! A repo whose check and reviews are one `group` node (pipeline.md section
//! 1, "Groups"): every member ends before the ticket goes on, once.

use super::*;

/// `check`, `code_review` and `behaviour_review` as the group `verdicts`,
/// and no repair node.
const GROUPED: &str = r#"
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

fn grouped_world() -> World {
    let mut world = World::new();
    world.pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(GROUPED).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "grouped".to_string(),
        )),
    };
    world
}

/// The next job of `kind` leaves one finding, `text`.
fn finds(world: &World, kind: JobKind, text: &str) {
    let output = JobOutput::Review {
        findings: vec![(text.to_string(), Cause::Implementation)],
        blocks_main: Vec::new(),
        notes: Vec::new(),
    };
    world.jobs.script(kind, JobState::Succeeded, output);
}

fn fails_the_check(world: &World) {
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
}

/// Where `name` first is in `record`.
#[track_caller]
fn at(record: &[String], name: &str) -> usize {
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

/// D-1737-1: the pipeline names no repair node, so a failed check gets
/// yard's built-in repair, and the group runs again on the repaired head.
#[test]
fn a_failed_check_gets_one_built_in_repair_and_the_group_runs_again() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    fails_the_check(&world);

    assert_eq!(world.run(ticket), done());

    let mut record = world.record(ticket);
    record.retain(|name| name != "job.model_picked");
    assert_eq!(
        from_failure(&record, 4),
        [
            "check.failed",
            "check.repaired",
            "check.done",
            "review.done"
        ]
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    let repair = builds[1].repair.as_ref().unwrap();
    assert_eq!(repair.tests, ["widgets::holds_three"]);
    assert_eq!(builds[1].models, None);
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "check.repaired").unwrap();
    // It names no node: a record with none has the default's, and reads so.
    let repaired = yard::conductor::Event::from_row(repaired).unwrap();
    assert!(
        matches!(
            repaired,
            yard::conductor::Event::CheckRepaired { node: None, .. }
        ),
        "{repaired:?}"
    );
    // It runs in the author's session.
    let resumed = world.jobs.resumed_specs();
    assert_eq!(resumed.len(), 1);
    assert!(resumed[0].repair.is_some());
    // No review read the head the check failed on.
    assert_eq!(world.git.pushed(), [sha("c2")]);
    for kind in [JobKind::Review, JobKind::Behaviour] {
        let reviews = jobs_of(&world, kind);
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0].head, Some(sha("c2")));
    }
}

#[test]
fn a_check_that_fails_again_after_its_repair_parks_job_failed() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    fails_the_check(&world);
    fails_the_check(&world);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("not parked: {:?}", world.record(ticket));
    };

    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(count(&world, JobKind::Review), 0);
    assert!(world.git.pushed().is_empty());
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
