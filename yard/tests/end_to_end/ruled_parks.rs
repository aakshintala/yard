//! t-912: a ruling always reaches a model job. A check park whose failure
//! no record holds, released with a ruling, starts the job that made the
//! head, with the ruling in its brief; so does a placement at that job's
//! node followed by the ruled unpark.

use super::*;

// The other ruled park, `too_big`, and the split that avoids it.
#[path = "split.rs"]
mod split;

/// The check fails, the build repairs it, and the check fails again: the
/// ticket parks `job_failed` at the check with no failure recorded.
fn parked_after_its_repair_failed(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(report) = world.conductor("lane-a").run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::Check, ParkReason::JobFailed)
    );
    ticket
}

#[test]
fn a_placement_at_build_then_a_ruled_unpark_starts_a_build_job_with_the_ruling() {
    let world = World::new();
    let ticket = parked_after_its_repair_failed(&world);
    let builds = jobs_of(&world, JobKind::Build).len();
    let checks = jobs_of(&world, JobKind::Check).len();
    world
        .store
        .place_ticket(ticket, "build", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
    unpark_ruling(&world, ticket, "t912 placed ruling");

    world.run(ticket);

    let built = jobs_of(&world, JobKind::Build);
    assert_eq!(built.len(), builds + 1, "{:?}", world.record(ticket));
    assert!(
        built[builds].brief.contains("t912 placed ruling"),
        "{}",
        built[builds].brief
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    // The build ran before any check of the same head: the next check is
    // the one on the build's commit.
    let record = world.record(ticket);
    let unparked = record.iter().rposition(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.repaired", "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Check).len(), checks + 1);
}

/// A fix made the head and its check failed again after the repair: a
/// placement at `build` followed by a ruled unpark still sends the build
/// job, not the fix the head came from, and it is the first job started.
#[test]
fn a_placement_at_build_on_a_fix_made_head_starts_a_build_job_first() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(report) = world.conductor("lane-a").run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::Check, ParkReason::JobFailed)
    );
    let started = world.jobs.started().len();
    let builds = jobs_of(&world, JobKind::Build).len();
    world
        .store
        .place_ticket(ticket, "build", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
    unpark_ruling(&world, ticket, "t912 fix head ruling");

    world.run(ticket);

    let first = &world.jobs.started()[started];
    assert_eq!(first.kind, JobKind::Build, "{:?}", world.record(ticket));
    assert!(
        first.brief.contains("t912 fix head ruling"),
        "{}",
        first.brief
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), builds + 1);
}

/// t-1237: a ticket placed at `fix` by a decision, with no finding open,
/// runs a fix job that ends with free evidence and changes no file. The
/// evidence is recorded with `fix.done`, reaches the PR body, and the verify
/// is told the placing decision and the evidence.
#[test]
fn a_fix_placed_with_no_findings_carries_its_free_evidence_to_the_pr_and_the_verify() {
    let world = World::new();
    let ticket = parked_after_its_repair_failed(&world);
    world
        .store
        .place_ticket(ticket, "fix", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
    unpark_ruling(&world, ticket, "t1237 give 20-run counts");
    let started = |kind| {
        if kind == JobKind::Fix {
            world.git.leave_unchanged();
            let fix = world
                .store
                .jobs(ticket)
                .unwrap()
                .into_iter()
                .rfind(|job| job.kind == JobKind::Fix)
                .unwrap();
            let form = serde_json::json!({
                "changed": "- counted", "evidence": "t1237 20 runs: 20 passed",
            });
            world
                .store
                .insert_handoff(fix.id, ticket, "fix", "done", &form)
                .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    let _ = conductor.run(ticket);

    let events = world.store.events(ticket).unwrap();
    let done = events.iter().position(|e| e.name == "fix.done").unwrap();
    let evidence = events
        .iter()
        .position(|e| e.name == "fix.evidence")
        .unwrap();
    assert_eq!(evidence + 1, done, "{:?}", world.record(ticket));
    assert_eq!(events[evidence].payload["text"], "t1237 20 runs: 20 passed");
    assert!(
        world
            .github
            .bodies()
            .iter()
            .any(|(_, body)| body.contains("## Evidence") && body.contains("t1237 20 runs")),
        "{:?}",
        world.github.bodies()
    );
    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    for part in [
        "## No finding was sent",
        "decision D-1-1",
        "t1237 20 runs: 20 passed",
    ] {
        assert!(verify.brief.contains(part), "{part}: {}", verify.brief);
    }
}
