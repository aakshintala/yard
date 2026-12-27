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
use yard::store::DecisionKind;

use super::assert_no_repeating_error;
use super::harness::Yard;
use super::hermetic;
use super::worker::{Job, Rig, supervised_job};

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

/// The yardd address `worker.toml` names.
fn worker_address(rig: &Rig) -> String {
    let config = std::fs::read_to_string(rig.dir().join("worker.toml")).unwrap();
    config
        .lines()
        .find_map(|line| line.strip_prefix("yardd = "))
        .expect("worker.toml names yardd")
        .trim_matches('"')
        .to_string()
}

#[test]
fn a_taken_worker_port_at_the_first_start_still_brings_yardd_and_the_worker_up() {
    let mut rig = Rig::new("w-taken");
    // Another process takes the worker's port before yardd binds it.
    let _held = std::net::TcpListener::bind(worker_address(&rig)).unwrap();
    rig.yard.start();
    rig.start_runner();
    rig.start_worker();
    rig.wait_registered();
}

#[test]
fn a_restart_of_yardd_that_tries_again_keeps_the_address_its_running_worker_knows() {
    let (mut rig, mut job) = running("retry-up", JobKind::Fix);
    let address = worker_address(&rig);
    rig.yard.kill();
    rig.mark_unregistered();
    // Another process takes the console's port, so the first try of the
    // restart fails.
    let _held = std::net::TcpListener::bind(rig.yard.listen()).unwrap();
    let tries = rig.yard.tried.len();
    rig.yard.start();
    assert!(
        rig.yard.tried.len() > tries,
        "yardd came up on its first try"
    );
    assert_eq!(worker_address(&rig), address, "the worker's address moved");
    rig.wait_registered();
    assert_running(&mut rig, &mut job);
    assert_ends_done(&mut job);
}

/// Send `job`'s ticket back to `fix`, and see its check's processes end.
fn placing_at_fix_ends(yard: &Yard, job: &Job) {
    assert!(job.command_runs() && job.exit().is_none());
    let by = Some("flywheel");
    let decision = yard
        .store()
        .record_decision(job.ticket, DecisionKind::Role, "Fix it.", None, by, None)
        .unwrap()
        .name();
    let ticket = job.ticket.to_string();
    let placed = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(yard.root.join("yard.toml"))
        .args(["ticket", "place", &ticket, "fix", "--by", "flywheel"])
        .args(["--decision", &decision])
        .output()
        .unwrap();
    assert!(placed.status.success(), "{placed:?}");
    let gone = yard.wait_for(
        Duration::from_secs(30),
        || !job.command_runs() && job.exit().as_deref() == Some("stopped"),
        || {},
    );
    assert!(gone, "the check still runs\n{}", yard.log());
}

/// A running check's processes are ended where they run (t-1964): in
/// yardd's own host, and through a worker.
#[test]
fn placing_a_ticket_at_fix_ends_its_running_checks_processes() {
    let (rig, job) = running("place", JobKind::Check);
    placing_at_fix_ends(&rig.yard, &job);

    let mut yard = Yard::new("place-local", 1, |text| text);
    yard.start();
    let state = yard.config.jobs.state.clone();
    let scratch = yard.root.join("run");
    let job = supervised_job(&yard, &state, &scratch, 1, JobKind::Check);
    placing_at_fix_ends(&yard, &job);
}
