//! A build that ends while its worker is down, collected once the worker
//! is back (t-934, state 2 of the restart suite): the worker's jobs run
//! under real `yard supervise` processes, yardd's side is in process with a
//! fake GitHub, as a real yardd process cannot run a pass without GitHub.

use super::*;

/// The pid named first in the build's `lock`: its supervisor.
fn supervisor(lane: &Lane, key: &str) -> libc::pid_t {
    let lock = fs::read_to_string(lane.state.join(key).join("lock")).unwrap();
    lock.split_whitespace().next().unwrap().parse().unwrap()
}

/// The pid the gated harness wrote as it reached the gate.
fn harness(gate: &Gate) -> libc::pid_t {
    wait_until("the harness to reach the gate", || {
        gate.go().with_extension("pid").exists()
    });
    let pid = fs::read_to_string(gate.go().with_extension("pid")).unwrap();
    pid.trim().parse().unwrap()
}

fn kill(pid: libc::pid_t) {
    // SAFETY: kill takes plain integers and touches no memory.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

/// A new worker on the lane's config, in place of the dead one, once it has
/// registered with yardd.
fn restart_worker(lane: &mut Lane) {
    let restarted = Arc::new(Worker::new(lane.worker.config.clone()).unwrap());
    serve_in_thread(restarted.clone());
    wait_until("the restarted worker to register", || {
        lane.shared.workers.get("lane-host").is_some()
    });
    lane.worker = restarted;
}

/// The store's record of the lane's job `key`.
fn job(lane: &Lane, key: &str) -> crate::store::Job {
    let jobs = lane.store.jobs(lane.ticket).unwrap();
    jobs.into_iter().find(|job| job.key == key).unwrap()
}

/// What the job's copied `exit` file says, next to the log yardd recorded.
fn exit_marker(job: &crate::store::Job) -> String {
    let log = std::path::PathBuf::from(job.log.as_deref().unwrap_or_default());
    fs::read_to_string(log.with_file_name("exit")).unwrap_or_default()
}

/// worker.md section 5: a build whose supervisor dies while its worker is
/// down ends `lost` once the worker is back, and the ticket's next pass
/// builds again with a new job: nothing stays `running`.
#[test]
fn a_build_lost_while_its_worker_is_down_ends_lost_and_runs_again() {
    let (mut lane, gate) = lane_with_a_dead_worker("ends-lost");
    let key = builds(&lane).pop().unwrap();
    let harness = harness(&gate);
    kill(supervisor(&lane, &key));
    kill(harness);
    gate.open();
    restart_worker(&mut lane);
    lane.pass();
    let lost = job(&lane, &key);
    assert_eq!(lost.state, Some(JobState::Failed), "{lost:?}");
    assert_eq!(exit_marker(&lost).trim(), "lost", "{lost:?}");
    lane.pass();
    assert_eq!(count(&lane, "build.done"), 1, "{:?}", lane.names());
    assert!(
        lane.names().contains(&"push.done".to_string()),
        "{:?}",
        lane.names()
    );
}

/// t-920, expected to fail until its fix lands (that PR drops the
/// `should_panic`): a build its worker ended `stopped` before it wrote any
/// job file is never collected after the worker restarts. Each pass fails
/// on "ended (stopped) with no files to copy" and the job stays `running`.
#[test]
#[should_panic(expected = "was never collected")]
fn t920_a_build_its_worker_ended_stopped_with_no_files_is_collected() {
    let (mut lane, gate) = lane_with_a_dead_worker("ends-stopped");
    let key = builds(&lane).pop().unwrap();
    let harness = harness(&gate);
    kill(supervisor(&lane, &key));
    kill(harness);
    // As a stop before the harness wrote anything leaves the job's dir.
    let dir = lane.state.join(&key);
    for name in super::super::protocol::FILES {
        let _ = fs::remove_file(dir.join(name));
    }
    fs::write(dir.join("exit"), STOPPED).unwrap();
    gate.open();
    restart_worker(&mut lane);
    lane.pass();
    lane.pass();
    let stopped = job(&lane, &key);
    // Each assert but the last has its own message, so only the missing
    // `build.done` (the build never collected) satisfies `should_panic`.
    assert_eq!(
        stopped.state,
        Some(JobState::Failed),
        "a stopped build must end failed: {stopped:?}"
    );
    // The stop reason: the exit marker the job ended with, copied beside
    // its log, says `stopped`, not a failure of its own.
    assert_eq!(exit_marker(&stopped).trim(), "stopped", "{stopped:?}");
    assert_eq!(
        count(&lane, "build.done"),
        1,
        "the build {key} its worker ended stopped with no files was never collected: {:?}",
        lane.names()
    );
}
