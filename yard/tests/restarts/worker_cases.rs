//! The restart suite's cases with a worker process (t-980): a real `yardd`, a
//! real `yard runner` and `yard worker`, and a job a real `yard supervise`
//! runs, with yardd, the worker or both killed by SIGKILL and started again.
//! Each case runs until the restarted yardd has the job's state settled: the
//! worker registers again, the job is neither lost nor run twice, and its
//! end is recorded once or left to the pass that waits on it. The cases that
//! need a pass are in-process, see the header of `restarts.rs`. Edit it for:
//! a case of a worker host's job across a restart.

use std::time::Duration;

use yard::ports::job_runner::JobKind;

use super::assert_no_repeating_error;
use super::pass::{Held, Model, Pass, ended_lost};
use super::worker::{Job, Rig};

/// A yardd with its worker and runner up and registered, and a job of `kind`
/// running on its host.
///
/// The job starts before the worker registers, so the register lists its
/// dir. A job put in the store after the register, while yardd's reserve of
/// the host is still in flight, is one the listing did not name: the reserve
/// stops it as a job that never began (t-1002). yardd launches nothing on a
/// host before that reserve ends, so only the rig could make that job.
fn running(name: &str, kind: JobKind) -> (Rig, Job) {
    let mut rig = Rig::new(name);
    rig.yard.start();
    rig.start_runner();
    let job = rig.job(kind);
    rig.start_worker();
    rig.wait_registered();
    (rig, job)
}

/// The job still runs, once, and is in the store as one unfinished job.
fn assert_running(rig: &mut Rig, job: &mut Job) {
    assert!(job.supervised(), "the supervisor ended");
    assert_eq!(job.exit(), None, "the job ended");
    assert_eq!(job.runs(), 1, "the job's command ran again");
    let jobs = rig.jobs_of(job.ticket);
    assert_eq!(jobs.len(), 1, "a second job started: {jobs:?}");
    assert_eq!(jobs[0].state, None, "the job was ended: {:?}", jobs[0]);
    assert_no_repeating_error(&rig.yard);
}

/// The job ends as its command does, and ran once.
fn assert_ends_done(job: &mut Job) {
    job.release();
    let ended = std::time::Instant::now() + Duration::from_secs(30);
    while job.exit().is_none() {
        assert!(std::time::Instant::now() < ended, "the job never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        job.exit().as_deref(),
        Some("0"),
        "the job ended other than 0"
    );
    assert_eq!(job.runs(), 1);
}

#[test]
fn a_worker_killed_mid_job_leaves_the_job_and_registers_again() {
    for (name, kind) in [("w-fix", JobKind::Fix), ("w-build", JobKind::Build)] {
        let (mut rig, mut job) = running(name, kind);
        rig.kill_worker();
        rig.wait_unregistered();
        assert_running(&mut rig, &mut job);
        rig.start_worker();
        rig.wait_registered();
        assert_running(&mut rig, &mut job);
        assert_ends_done(&mut job);
    }
}

#[test]
fn a_worker_and_its_runner_killed_mid_job_leave_the_job_and_register_again() {
    let (mut rig, mut job) = running("w-runner", JobKind::Questions);
    rig.kill_worker();
    rig.kill_runner();
    rig.wait_unregistered();
    assert_running(&mut rig, &mut job);
    rig.start_runner();
    rig.start_worker();
    rig.wait_registered();
    assert_running(&mut rig, &mut job);
    assert_ends_done(&mut job);
}

#[test]
fn yardd_killed_while_a_worker_holds_a_job_keeps_the_job_when_the_worker_registers_again() {
    for (name, kind) in [("y-fix", JobKind::Fix), ("y-build", JobKind::Build)] {
        let (mut rig, mut job) = running(name, kind);
        rig.yard.kill();
        // The worker and the job live on.
        assert_eq!(rig.alive(), (true, true));
        assert!(job.supervised());
        // yardd could not record the drop: do it, so a registration is seen.
        rig.mark_unregistered();
        rig.yard.start();
        rig.wait_registered();
        assert_running(&mut rig, &mut job);
        assert_ends_done(&mut job);
    }
}

#[test]
fn yardd_and_its_worker_killed_together_keep_the_job() {
    let (mut rig, mut job) = running("both", JobKind::Fix);
    rig.yard.kill();
    rig.kill_worker();
    rig.mark_unregistered();
    assert!(job.supervised());
    rig.yard.start();
    // A worker that starts after yardd, and one that started before it.
    rig.start_worker();
    rig.wait_registered();
    assert_running(&mut rig, &mut job);
    assert_ends_done(&mut job);
}

#[test]
fn a_job_that_ends_done_while_yardd_is_down_is_found_ended_once() {
    let (mut rig, job) = running("down-done", JobKind::Fix);
    rig.yard.kill();
    rig.mark_unregistered();
    job.release();
    let ended = std::time::Instant::now() + Duration::from_secs(30);
    while job.exit().is_none() {
        assert!(std::time::Instant::now() < ended, "the job never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    rig.yard.start();
    rig.wait_registered();
    assert_eq!(
        job.exit().as_deref(),
        Some("0"),
        "the job ended other than 0"
    );
    assert_eq!(job.runs(), 1);
    let jobs = rig.jobs_of(job.ticket);
    assert_eq!(jobs.len(), 1, "a second job started: {jobs:?}");
    assert_no_repeating_error(&rig.yard);
}

#[test]
fn a_job_stopped_while_yardd_is_down_ends_stopped_once_on_registration() {
    let (mut rig, mut job) = running("down-stopped", JobKind::Build);
    rig.yard.kill();
    rig.mark_unregistered();
    rig.yard
        .store()
        .append_event(
            job.ticket,
            "parked",
            &serde_json::json!({"reason": "stopped for the case", "step": "build"}),
        )
        .unwrap();
    rig.yard.start();
    rig.wait_registered();
    let ended = rig.yard.wait_for(
        Duration::from_secs(60),
        || rig.jobs_of(job.ticket)[0].state.is_some(),
        || {},
    );
    assert!(ended, "the stopped job was never ended\n{}", rig.yard.log());
    let jobs = rig.jobs_of(job.ticket);
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(job.runs(), 1);
    assert!(
        !job.supervised() || job.exit().is_some(),
        "the stopped job still runs"
    );
    assert_no_repeating_error(&rig.yard);
}

#[test]
fn a_job_lost_with_its_files_while_yardd_is_down_is_not_run_again() {
    let (mut rig, mut job) = running("down-lost", JobKind::Fix);
    rig.yard.kill();
    rig.mark_unregistered();
    job.kill_supervisor();
    rig.yard.start();
    rig.wait_registered();
    // Restart recovery stops and ends the lost job without running it again.
    let ended = rig.yard.wait_for(
        Duration::from_secs(60),
        || rig.jobs_of(job.ticket)[0].state.is_some(),
        || {},
    );
    assert!(ended, "the lost job was never ended\n{}", rig.yard.log());
    assert_eq!(job.exit().as_deref(), Some("stopped"));
    assert_eq!(job.runs(), 1);
    let jobs = rig.jobs_of(job.ticket);
    assert_eq!(jobs.len(), 1, "a second job started: {jobs:?}");
    assert_no_repeating_error(&rig.yard);
}

#[test]
fn a_job_lost_with_no_files_while_yardd_is_down_ends_once_and_is_not_run_again() {
    let (mut rig, mut job) = running("down-bare", JobKind::Fix);
    rig.yard.kill();
    rig.mark_unregistered();
    job.kill_supervisor();
    std::fs::remove_dir_all(&job.dir).unwrap();
    rig.yard.start();
    rig.wait_registered();
    let ended = rig.yard.wait_for(
        Duration::from_secs(60),
        || rig.jobs_of(job.ticket)[0].state.is_some(),
        || {},
    );
    assert!(ended, "the lost job was never ended\n{}", rig.yard.log());
    assert_eq!(job.runs(), 1);
    assert_no_repeating_error(&rig.yard);
}

/// The rig stands in for launchd KeepAlive, restarting from the same path.
#[test]
fn a_deploy_restarts_the_runner_and_records_a_model_job_end_once() {
    let mut pass = Pass::new("deploy-model", Held::Build, Model::default());
    pass.rig.watch_runner();
    pass.start();
    let ticket = pass.ticket();
    let key = pass.held(ticket, Held::Build.kind());
    let build = pass.rig.deploy_runner();
    pass.rig.wait_runner_exit();
    pass.rig.start_runner();
    let version = super::hermetic::command(pass.rig.runner_binary())
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).contains(&build));
    pass.open();
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    let builds = pass.jobs(ticket, Held::Build.kind());
    assert_eq!(builds.len(), 1, "{}", pass.report(ticket));
    assert_eq!(builds[0].key, key);
    assert!(!ended_lost(&builds[0]));
    assert_eq!(pass.count(ticket, "build.done"), 1);
    std::thread::sleep(Duration::from_secs(2));
    assert!(pass.rig.alive().0, "same build caused a restart loop");
}

#[test]
fn a_deploy_loses_a_running_check_and_runs_it_again_once() {
    let mut pass = Pass::new("deploy-check", Held::Check, Model::default());
    pass.rig.watch_runner();
    pass.start();
    let ticket = pass.ticket();
    let key = pass.held(ticket, Held::Check.kind());
    pass.rig.deploy_runner();
    pass.rig.wait_runner_exit();
    pass.rig.start_runner();
    pass.open();
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    let checks = pass.jobs(ticket, Held::Check.kind());
    assert_eq!(checks.len(), 2, "{}", pass.report(ticket));
    let first = checks.iter().find(|job| job.key == key).unwrap();
    assert!(ended_lost(first), "{first:?}");
    assert_eq!(checks.iter().filter(|job| ended_lost(job)).count(), 1);
    assert_eq!(pass.count(ticket, "check.done"), 1);
    assert_eq!(pass.count(ticket, "fix.done"), 0);
}

#[test]
fn a_runner_keeps_serving_with_a_missing_or_unrunnable_deploy() {
    for missing in [false, true] {
        let mut rig = Rig::new(if missing {
            "deploy-missing"
        } else {
            "deploy-bad"
        });
        rig.watch_runner();
        rig.yard.start();
        rig.start_runner();
        let mut job = rig.job(JobKind::Questions);
        std::thread::sleep(Duration::from_secs(2));
        if missing {
            std::fs::remove_file(rig.runner_binary()).unwrap();
        } else {
            let next = rig.dir().join("bad-next");
            std::fs::write(&next, "not an executable").unwrap();
            std::fs::rename(next, rig.runner_binary()).unwrap();
        }
        std::thread::sleep(Duration::from_secs(3));
        assert!(rig.alive().0);
        assert_eq!(
            rig.log("runner").matches("keeping current build:").count(),
            1,
            "{}",
            rig.log("runner")
        );
        rig.start_worker();
        rig.wait_registered();
        assert_running(&mut rig, &mut job);
        assert_ends_done(&mut job);
        rig.deploy_runner();
        rig.wait_runner_exit();
    }
}
