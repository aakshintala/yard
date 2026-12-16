//! D-883-1: a job whose dir or `exit` file is missing when yardd reads it,
//! with no supervisor running it, is lost: it counts toward no failure limit
//! and the step runs again with a new job.

use super::*;

/// A world whose ticket parks `pass_failed` at its first counted error, with
/// a build of `a` running.
fn one_error_parks(name: &str) -> (World, TicketId) {
    let world = World::with(name, |text| format!("{text}\n[limits]\npass_errors = 1\n"));
    let a = world.ticket("a", TicketKind::Task);
    world.running_build(a);
    (world, a)
}

fn parked(world: &World, a: TicketId) -> bool {
    let events = world.store.events(a).unwrap();
    events.iter().any(|event| event.name == "parked")
}

fn lost(world: &World, a: TicketId) -> Vec<yard::store::Job> {
    let jobs = world.store.jobs(a).unwrap();
    let lost = |job: &yard::store::Job| job.log.as_deref() == Some(yard::store::LOST_UNREAD);
    jobs.into_iter().filter(lost).collect()
}

/// Three passes in a row lose their job to a wait that fails with `error`,
/// more than the one counted error that parks this world's ticket; then the
/// step runs again with a new job.
fn lose_each_pass(world: &mut World, a: TicketId, error: &str) {
    for losses in 1..=MAX_ERRORS as usize {
        world.lanes.jobs.lock().unwrap().lose_next_wait(error);
        for _ in 0..5 {
            if lost(world, a).len() == losses {
                break;
            }
            world.tick();
            world.clock.advance(WAIT);
        }
        assert_eq!(lost(world, a).len(), losses, "the pass's job was not lost");
        assert!(!parked(world, a), "a lost job parked the ticket");
    }
    let gone = lost(world, a);
    assert!(
        gone.iter().all(|job| job.state == Some(JobState::Failed)),
        "{gone:?}"
    );
    let last = gone.last().unwrap().clone();
    world.tick();
    let jobs = world.store.jobs(a).unwrap();
    let after = jobs.iter().skip_while(|job| job.key != last.key).skip(1);
    let rerun = after.filter(|job| job.kind == last.kind).count();
    assert!(rerun > 0, "the step did not run again: {jobs:?}");
    assert!(!parked(world, a));
}

#[test]
fn a_job_whose_exit_file_is_missing_is_lost_and_its_step_runs_again() {
    let (mut world, a) = one_error_parks("lost-exit");
    lose_each_pass(
        &mut world,
        a,
        "jobs/k/exit: No such file or directory (os error 2)",
    );
}

#[test]
fn a_job_whose_dir_is_missing_is_lost_and_its_step_runs_again() {
    let (mut world, a) = one_error_parks("lost-dir");
    lose_each_pass(&mut world, a, "no job under key k");
}

/// A job whose `exit` holds a failure failed: it is not taken as lost.
#[test]
fn a_job_whose_exit_holds_a_failure_still_counts_as_a_failure() {
    let (mut world, a) = one_error_parks("lost-failed");
    world
        .lanes
        .jobs
        .lock()
        .unwrap()
        .script(JobKind::Questions, JobState::Failed, JobOutput::None);
    world.tick();
    let jobs = world.store.jobs(a).unwrap();
    let failed = jobs
        .iter()
        .find(|job| job.kind == JobKind::Questions)
        .unwrap();
    assert_eq!(failed.state, Some(JobState::Failed), "{jobs:?}");
    assert!(lost(&world, a).is_empty(), "a failed job was ended lost");
    assert!(parked(&world, a), "the failure did not count");
}

/// A wait that fails on a job its runner still finds is an error, as before:
/// it counts, and the ticket parks.
#[test]
fn a_failed_wait_on_a_job_the_runner_still_finds_counts_as_an_error() {
    let (mut world, a) = one_error_parks("lost-found");
    world.lanes.jobs.lock().unwrap().fail_next_wait(|| {});
    world.tick();
    assert!(parked(&world, a), "the error did not count");
    assert!(lost(&world, a).is_empty());
}
