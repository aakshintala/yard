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

/// t-888: a job `yard job stop` recorded stopped that the store never ended,
/// whose stop on its host can no longer finish (its dir is gone), is ended
/// lost by the next tick's stop, not retried; the ticket's pass then runs
/// and `yard status` shows no stuck stop.
#[test]
fn a_failed_stop_of_a_job_recorded_stopped_is_dropped_and_the_pass_runs() {
    let mut world = World::new("t888-stuck-stop");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    world.ask(&["job", "stop", "t-1", "--why", "lost in the restart"]);
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
    // The stop yardd retries fails on the host, as it did for a job whose
    // dir was gone.
    world.shared.lock().unstopped.insert(job.key.clone(), a);
    world.lanes.jobs.lock().unwrap().fail_next_stop();

    world.tick();
    assert!(world.shared.lock().unstopped.is_empty());
    // The pass parks `stopped` for the recorded stop; the role unparks it, as
    // the coordinator did on 12-16, and the next tick runs the pass.
    assert!(parked(&world, a));
    world.ask(&["unpark", "t-1"]);
    for _ in 0..3 {
        world.clock.advance(WAIT);
        world.tick();
    }

    assert!(world.shared.lock().unstopped.is_empty());
    let jobs = world.store.jobs(a).unwrap();
    let ended = jobs.iter().find(|row| row.id == job.id).unwrap();
    assert_eq!(ended.state, Some(JobState::Failed), "{jobs:?}");
    assert!(
        ended.log.as_deref().unwrap().starts_with("lost"),
        "{ended:?}"
    );
    assert!(jobs.len() > 1, "the ticket's pass did not run: {jobs:?}");
    let status = world.ask(&["status"]).text;
    assert!(!status.contains("\nstopping:"), "{status}");
}

/// t-888: `yard status` lists each job yardd is still trying to stop, with
/// its ticket, host, since when and the last error.
#[test]
fn status_lists_a_job_whose_stop_keeps_failing() {
    let world = World::new("t888-status");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.fail_next_stop();
    yard::service::stop_jobs(&world.store, "lane-host", &world.shared, &*jobs, a, None).unwrap();
    drop(jobs);
    assert!(world.shared.lock().unstopped.contains_key(&job.key));

    let status = world.ask(&["status"]).text;
    let line = status
        .lines()
        .find(|line| line.starts_with("stopping:"))
        .unwrap_or_else(|| panic!("no stuck stop listed: {status}"));
    assert_eq!(
        line,
        format!(
            "stopping: job {}\tt-1\tlane-host\t0m\tjob_runner: job {} still runs",
            job.id, job.key
        )
    );
}

/// t-888: a second `yard job stop` of a job the store never ended ends it
/// lost and records no second `job.stopped`; a third has nothing to stop
/// and succeeds with a note.
#[test]
fn a_repeated_job_stop_ends_the_job_lost_once_then_is_a_no_op() {
    let world = World::new("t888-repeat-stop");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let stops = |world: &World| {
        let events = world.store.events(a).unwrap();
        events.iter().filter(|e| e.name == "job.stopped").count()
    };

    world.ask(&["job", "stop", "t-1", "--why", "lost in the restart"]);
    assert_eq!(stops(&world), 1);
    let again = world.ask(&["job", "stop", "t-1", "--why", "still stuck"]);
    assert!(again.text.contains("already stopped"), "{}", again.text);
    assert_eq!(stops(&world), 1);
    let ended = world.store.jobs(a).unwrap();
    let ended = ended.iter().find(|row| row.id == job.id).unwrap();
    assert_eq!(ended.log.as_deref(), Some(yard::store::LOST_UNREAD));
    assert_eq!(world.store.unfinished_jobs(a).unwrap(), []);

    let third = world.ask(&["job", "stop", "t-1", "--why", "once more"]);
    assert!(third.text.contains("nothing to stop"), "{}", third.text);
    assert_eq!(stops(&world), 1);
}

/// t-888: a stop that fails for a job recorded stopped, which the host still
/// has, is not taken as gone: it stays listed as stuck and the job is not
/// ended, so no other job runs beside it.
#[test]
fn a_failed_stop_of_a_recorded_stopped_job_the_host_still_has_is_kept() {
    let mut world = World::new("t888-kept");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    world.ask(&["job", "stop", "t-1", "--why", "lost in the restart"]);
    world.shared.lock().unstopped.insert(job.key.clone(), a);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.know(&job.key);
        jobs.fail_next_stop();
    }
    world.tick();
    assert!(world.shared.lock().unstopped.contains_key(&job.key));
    // A repeated `job stop` whose stop fails does not end it either.
    world.lanes.jobs.lock().unwrap().fail_next_stop();
    let cli = Cli::try_parse_from([
        "yard", "--config", "c", "job", "stop", "t-1", "--why", "again",
    ])
    .unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    assert!(matches!(
        world.server().answer(&request),
        Response::Error(_)
    ));
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
}
