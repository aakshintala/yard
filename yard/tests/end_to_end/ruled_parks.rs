//! t-912: a ruling always reaches a model job. A check park whose failure
//! no record holds, released with a ruling, starts the job that made the
//! head, with the ruling in its brief; so does a placement at that job's
//! node followed by the ruled unpark.

use super::*;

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
