//! A build that ends while its worker is down, collected once the worker
//! is back (t-934, state 2 of the restart suite), and one that ends `done`,
//! `stopped` or `lost`, with its files or without, while yardd is down
//! (t-980): the worker's jobs run under real `yard supervise` processes,
//! yardd's side is in process with a fake GitHub, as a real yardd process
//! cannot run a pass without GitHub. These cases are in-process; the ones
//! that need no pass are in `tests/restarts/worker_cases.rs`, with real
//! processes.

use super::kit::{Held, Yardd, assert_outlived_or_reran, assert_settled, exit_marker, running};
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

/// Wait until the worker, cut off after `connections` connections, is on a
/// new one held at the relay, with the runner linked to it: a job that ends
/// now has its `finished` queued for the yardd the worker will reach next.
fn linked_again(lane: &Lane, connections: u64) {
    wait_until("the worker to connect again", || {
        lane.worker
            .connections
            .load(std::sync::atomic::Ordering::SeqCst)
            > connections
    });
    let link = lane.worker.current_link.lock().unwrap().clone().unwrap();
    // The runner holds a link's peer before it answers a call on it.
    link.value(Message::Repos { id: 0 }).unwrap();
}

/// How a build ends while yardd is down.
#[derive(Clone, Copy)]
enum End {
    /// Its harness ends of itself.
    Done,
    /// A stop: its supervisor and harness are gone, its `exit` says so.
    Stopped,
    /// Its supervisor and harness die with no `exit`.
    Lost,
}

/// A build that ends as `end` says while yardd is down, its job files
/// removed unless `files`, and the ticket's passes once a new yardd is up,
/// until it is pushed or parked; no job stays running and no pass error
/// repeats. The lane, the build's record and the marker it ended with.
fn ends_while_yardd_is_down(
    name: &str,
    end: End,
    files: bool,
) -> (Lane, crate::store::Job, String) {
    let gate = Gate::new(&format!("{name}-go"));
    let lane = Held::Build.lane(name, &gate, true);
    super::kit::pass_dying(&lane, Some(JobKind::Build), None);
    let key = running(&lane.store, lane.ticket, JobKind::Build).expect("the build runs");
    let connections = lane
        .worker
        .connections
        .load(std::sync::atomic::Ordering::SeqCst);
    // yardd is down: the worker reaches no yardd until the new one is up.
    lane.relay.as_ref().unwrap().cut(None);
    wait_until("the old yardd to see the worker gone", || {
        lane.shared.workers.get("lane-host").is_none()
    });
    let dir = lane.state.join(&key);
    let harness = harness(&gate);
    if !files {
        linked_again(&lane, connections);
    }
    match end {
        End::Done => gate.open(),
        End::Stopped => {
            // The `exit` a stop writes, then no supervisor to write another.
            fs::write(dir.join("exit"), STOPPED).unwrap();
            kill(supervisor(&lane, &key));
            kill(harness);
        }
        End::Lost => {
            kill(supervisor(&lane, &key));
            kill(harness);
        }
    }
    wait_until("the build to end", || match end {
        End::Lost => !crate::ports::job_runner::live::alive(
            fs::read_to_string(dir.join("lock"))
                .unwrap_or_default()
                .trim(),
        ),
        _ => dir.join("exit").exists(),
    });
    if !files {
        // The worker's `finished`, queued for the yardd that is down, lists
        // the files the job had as it ended. Removed after, as here, they
        // are gone when the new yardd copies them (t-1003): the order that
        // raced the removal, made certain.
        wait_until("the worker to queue the build's finished", || {
            lane.worker.lock_unsent().iter().any(
                |sent| matches!(sent, Message::Finished { key: done, ended } if *done == key && !ended.files.is_empty()),
            )
        });
        for name in super::super::protocol::FILES {
            let _ = fs::remove_file(dir.join(name));
        }
    }
    gate.open();
    let yardd = Yardd::start(&lane);
    let (lane, passes) = in_thread(move || {
        let passes = yardd.settle(&lane, false);
        (lane, passes)
    })
    .end("the passes after the restart");
    assert_settled(&lane, &passes);
    let job = job(&lane, &key);
    let marker = exit_marker(&job).trim().to_string();
    (lane, job, marker)
}

#[test]
fn a_build_done_with_its_files_while_yardd_is_down_is_collected_once() {
    let (lane, job, _) = ends_while_yardd_is_down("down-done", End::Done, true);
    assert_eq!(job.state, Some(JobState::Succeeded), "{job:?}");
    assert_eq!(count(&lane, "build.done"), 1, "{:?}", lane.names());
    assert_eq!(builds(&lane).len(), 1, "{:?}", builds(&lane));
}

#[test]
fn a_build_done_with_no_files_while_yardd_is_down_ends_or_runs_again() {
    let (lane, job, _) = ends_while_yardd_is_down("down-done-bare", End::Done, false);
    assert_outlived_or_reran(&lane, &job.key);
}

/// A stop is someone's: the ticket parks for it rather than build again.
fn assert_stopped_and_parked(lane: &Lane, job: &crate::store::Job, marker: &str) {
    assert_eq!(job.state, Some(JobState::Failed), "{job:?}");
    assert_eq!(marker, STOPPED, "{job:?}");
    assert_eq!(crate::dispatcher::stopped(&lane.events()), Some("parked"));
    assert_eq!(builds(lane).len(), 1, "{:?}", builds(lane));
}

#[test]
fn a_build_stopped_with_its_files_while_yardd_is_down_ends_stopped_and_parks() {
    let (lane, job, marker) = ends_while_yardd_is_down("down-stopped", End::Stopped, true);
    assert_stopped_and_parked(&lane, &job, &marker);
}

#[test]
fn a_build_stopped_with_no_files_while_yardd_is_down_ends_stopped_and_parks() {
    let (lane, job, marker) = ends_while_yardd_is_down("down-stopped-bare", End::Stopped, false);
    assert_stopped_and_parked(&lane, &job, &marker);
}

/// worker.md section 5: lost counts toward no limit; the next pass builds
/// again.
fn assert_lost_and_rerun(lane: &Lane, job: &crate::store::Job, marker: &str) {
    assert_outlived_or_reran(lane, &job.key);
    assert_eq!(job.state, Some(JobState::Failed), "{job:?}");
    assert_eq!(marker, "lost", "{job:?}");
}

#[test]
fn a_build_lost_with_its_files_while_yardd_is_down_ends_lost_and_runs_again() {
    let (lane, job, marker) = ends_while_yardd_is_down("down-lost", End::Lost, true);
    assert_lost_and_rerun(&lane, &job, &marker);
}

#[test]
fn a_build_lost_with_no_files_while_yardd_is_down_ends_lost_and_runs_again() {
    let (lane, job, marker) = ends_while_yardd_is_down("down-lost-bare", End::Lost, false);
    assert_lost_and_rerun(&lane, &job, &marker);
}

/// D-1003-1: yardd killed as it starts the build, after its row is written
/// and before any runner, lock or exit exists. The restarted yardd ends the
/// row as not started and the next pass builds again.
#[test]
fn a_build_row_with_no_runner_when_yardd_dies_ends_and_runs_again() {
    let gate = Gate::new("died-at-start");
    let lane = Held::Build.lane("died-at-start", &gate, true);
    gate.open();
    super::kit::pass_dying(&lane, None, Some(JobKind::Build));
    let jobs = lane.store.jobs(lane.ticket).unwrap();
    let row = jobs
        .iter()
        .find(|job| job.kind == JobKind::Build)
        .expect("the build's row is written");
    let key = row.key.clone();
    assert!(row.state.is_none() && row.handle.is_none(), "{row:?}");
    assert!(
        !lane.state.join(&key).join("lock").exists()
            && !lane.state.join(&key).join("exit").exists(),
        "a runner started"
    );
    let yardd = Yardd::start(&lane);
    let (lane, passes) = in_thread(move || {
        let passes = yardd.settle(&lane, false);
        (lane, passes)
    })
    .end("the passes after the restart");
    assert_settled(&lane, &passes);
    let first = job(&lane, &key);
    assert_eq!(first.state, Some(JobState::Failed), "{first:?}");
    assert!(
        lane.store.jobs(lane.ticket).unwrap().iter().any(|b| {
            b.kind == JobKind::Build && b.key != key && b.state == Some(JobState::Succeeded)
        }),
        "no build ran again: {:?}",
        lane.names()
    );
}
