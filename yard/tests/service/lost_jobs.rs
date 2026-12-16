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

/// A job whose supervisor died with no `exit`, so its runner records it
/// `lost` while its lock stays: the runner still finds it, yet it is lost,
/// not a failure. Each pass counts nothing and the step runs again.
#[test]
fn a_job_the_runner_recorded_lost_counts_no_failure_and_runs_again() {
    let (mut world, a) = one_error_parks("lost-recorded");
    for losses in 1..=MAX_ERRORS as usize {
        world
            .lanes
            .jobs
            .lock()
            .unwrap()
            .script_lost(JobKind::Questions);
        for _ in 0..5 {
            if lost(&world, a).len() == losses {
                break;
            }
            world.tick();
            world.clock.advance(WAIT);
        }
        assert_eq!(lost(&world, a).len(), losses, "the job was not lost");
        assert!(!parked(&world, a), "a lost job parked the ticket");
    }
}

/// The wait ends well but the result cannot be read, the job gone: lost.
#[test]
fn a_job_lost_between_its_wait_and_its_result_counts_no_failure() {
    let (mut world, a) = one_error_parks("lost-result");
    for losses in 1..=MAX_ERRORS as usize {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.lose_next_result("jobs/k/exit: No such file or directory (os error 2)");
        drop(jobs);
        for _ in 0..5 {
            if lost(&world, a).len() == losses {
                break;
            }
            world.tick();
            world.clock.advance(WAIT);
        }
        assert_eq!(lost(&world, a).len(), losses, "the job was not lost");
        assert!(!parked(&world, a), "a lost job parked the ticket");
    }
}

/// An error that names no missing file is not taken as a lost job.
#[test]
fn an_unrelated_result_error_on_an_unfound_job_still_counts() {
    let (mut world, a) = one_error_parks("lost-other");
    world
        .lanes
        .jobs
        .lock()
        .unwrap()
        .lose_next_result("disk full");
    world.tick();
    assert!(parked(&world, a), "the error did not count");
    assert!(lost(&world, a).is_empty());
}

/// A job with no `exit` whose supervisor still runs has not finished: the
/// pass waits, the job is found throughout, and nothing is lost or rerun.
#[test]
fn a_job_with_no_exit_and_a_live_supervisor_is_waited_for_not_rerun() {
    let (mut world, a) = one_error_parks("lost-live");
    world.lanes.jobs.lock().unwrap().slow_waits(3);
    world.tick();
    for _ in 0..5 {
        world.clock.advance(WAIT);
        world.tick();
    }
    let jobs = world.store.jobs(a).unwrap();
    let questions = jobs.iter().filter(|j| j.kind == JobKind::Questions);
    assert_eq!(questions.count(), 1, "the live job was rerun: {jobs:?}");
    assert!(lost(&world, a).is_empty(), "a live job was lost");
    assert!(!parked(&world, a), "waiting parked the ticket");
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

/// A check whose supervisor died with no `exit` is lost as a model job is: no
/// failed check, no repair, and the check runs again.
#[test]
fn a_check_the_runner_recorded_lost_counts_no_failure_and_runs_again() {
    let mut world = World::new("lost-check");
    let a = world.ticket("a", TicketKind::Task);
    world.lanes.jobs.lock().unwrap().script_lost(JobKind::Check);
    world.tick();
    let gone = lost(&world, a);
    assert_eq!(
        gone.iter().map(|job| job.kind).collect::<Vec<_>>(),
        [JobKind::Check],
        "{gone:?}"
    );
    let events = world.store.events(a).unwrap();
    let names: Vec<_> = events.iter().map(|event| event.name.as_str()).collect();
    assert!(!names.contains(&"parked"), "{names:?}");
    assert!(
        !names.iter().any(|name| name.starts_with("check.failed")),
        "{names:?}"
    );
    world.clock.advance(WAIT);
    world.tick();
    let checks = world.store.jobs(a).unwrap();
    let checks = checks.iter().filter(|job| job.kind == JobKind::Check);
    assert!(checks.count() > 1, "the check did not run again");
}

/// What a build left in its lane when its supervisor died is saved as work in
/// progress before the step runs again, as for any build that did not
/// succeed.
#[test]
fn a_build_the_runner_recorded_lost_has_its_work_saved() {
    let mut world = World::new("lost-wip");
    let a = world.ticket("a", TicketKind::Task);
    world.lanes.jobs.lock().unwrap().script_lost(JobKind::Build);
    world.tick();
    let gone = lost(&world, a);
    assert_eq!(gone.len(), 1, "{gone:?}");
    let events = world.store.events(a).unwrap();
    let after = |event: &&_| {
        let event: &yard::store::EventRow = event;
        event.name.starts_with("wip.") && event.payload["after_job"] == gone[0].id.0
    };
    assert_eq!(events.iter().filter(after).count(), 1, "{events:?}");
}
