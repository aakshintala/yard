//! Job dirs whose supervisor died are lost, and how the runner ends them.

use super::*;

/// A check's job dir `key` under `state` with `lock` and no `exit`.
fn locked_check(state: &Path, key: &str, lock: &str) -> PathBuf {
    let at = state.join(key);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("kind"), "check").unwrap();
    fs::write(at.join("lock"), lock).unwrap();
    at
}

/// worker.md section 5: a job dir whose `lock` names a process that has
/// ended, with no `exit`, is `lost`; one whose holder lives is `running`, as
/// is one a stop took. An empty lock is `running` for its first minute and
/// `lost` after.
#[test]
fn a_job_dir_whose_lock_holder_died_is_listed_lost() {
    use crate::ports::job_runner::live::process_start;
    let dir = temp_dir("dir-state-lost");
    let state = dir.join("state");
    let me = std::process::id();
    let mine = format!("{me} {}", process_start(me).unwrap());
    let state_of = |key: &str, lock: &str| runner::dir_state(&locked_check(&state, key, lock));
    assert_eq!(
        state_of("t-1-check-1-1", &format!("{} {NO_START}", dead_pid())),
        JobDirState::Lost
    );
    assert_eq!(state_of("t-1-check-1-2", &mine), JobDirState::Running);
    // A live pid that something else took after the supervisor ended.
    assert_eq!(
        state_of("t-1-check-1-3", &format!("{me} {NO_START}")),
        JobDirState::Lost
    );
    // A host that gives no start time: the pid alone.
    assert_eq!(
        state_of("t-1-check-1-4", &me.to_string()),
        JobDirState::Running
    );
    assert_eq!(
        state_of("t-1-check-1-5", &dead_pid().to_string()),
        JobDirState::Lost
    );
    assert_eq!(state_of("t-1-check-1-6", STOPPED), JobDirState::Running);
    let empty = locked_check(&state, "t-1-check-1-7", "");
    // The lock's age is fixed and the clock is given, so no wall clock is read.
    let written = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    fs::File::options()
        .write(true)
        .open(empty.join("lock"))
        .unwrap()
        .set_modified(written)
        .unwrap();
    let at = |after: Duration| runner::dir_state_at(&empty, written + after);
    assert_eq!(at(Duration::ZERO), JobDirState::Running);
    assert_eq!(
        at(runner::EMPTY_LOCK_GRACE - Duration::from_secs(1)),
        JobDirState::Running
    );
    assert_eq!(
        at(runner::EMPTY_LOCK_GRACE + Duration::from_secs(1)),
        JobDirState::Lost
    );
    // An `exit` ends it, whatever the lock says.
    fs::write(state.join("t-1-check-1-1").join("exit"), "lost").unwrap();
    assert_eq!(
        runner::dir_state(&state.join("t-1-check-1-1")),
        JobDirState::Ended
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A job whose supervisor died with no `exit` is listed `lost` in
/// `register.jobs`, and a heartbeat's `running` counts only the one whose
/// supervisor holds its lock.
#[test]
fn a_job_whose_supervisor_died_is_registered_lost_and_not_counted_running() {
    use crate::ports::job_runner::live::process_start;
    let dir = temp_dir("register-lost");
    let (worker, listener, mut yardd, thread) = connected_with(&dir, 7200, |worker| {
        worker.heartbeat = Duration::from_millis(50);
    });
    // The runner serves the worker, so it has looked at the job dirs it
    // started with: these come after, and nothing in it waits on them.
    let state = worker.config.state.clone();
    let lost = "t-1-check-1000-1";
    locked_check(&state, lost, &format!("{} {NO_START}", dead_pid()));
    let held = "t-2-check-1000-1";
    let me = std::process::id();
    locked_check(
        &state,
        held,
        &format!("{me} {}", process_start(me).unwrap()),
    );
    let mut running = || {
        yardd.until("a heartbeat", |line| match line {
            Message::Heartbeat { running, .. } => Some(running),
            _ => None,
        })
    };
    let until = Instant::now() + Duration::from_secs(120);
    while running() != 1 {
        assert!(Instant::now() < until, "no heartbeat counted the held job");
    }
    for _ in 0..3 {
        assert_eq!(running(), 1, "the lost job is not counted running");
    }
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread(serving);
    let (_yardd, register) = accept_with(&listener, 7200, Vec::new());
    let Message::Register { jobs, .. } = register else {
        unreachable!()
    };
    let listed = |key: &str| jobs.iter().find(|job| job.key == key).map(|job| job.state);
    assert_eq!(listed(lost), Some(JobDirState::Lost));
    assert_eq!(listed(held), Some(JobDirState::Running));
    assert!(!state.join(lost).join("exit").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A runner that starts with a job dir listed `lost` waits on it as on a
/// running one: the wait writes its `exit` as `lost`.
#[test]
fn a_runner_ends_a_lost_job_it_started_with_as_lost() {
    let dir = temp_dir("runner-start-lost");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-check-1000-1";
    let at = locked_check(&config.state, key, &format!("{} {NO_START}", dead_pid()));
    assert_eq!(runner::dir_state(&at), JobDirState::Lost);
    let _runner = runner_for(&config);
    let exit = at.join("exit");
    wait_until("the lost job's exit", || exit.exists());
    assert_eq!(fs::read_to_string(&exit).unwrap().trim(), "lost");
    let _ = fs::remove_dir_all(&dir);
}

/// A job dir whose empty `lock` is past its grace is listed `lost`, and the
/// runner's wait ends it as `lost` too: an empty lock names no session to stop.
#[test]
fn a_runner_ends_an_old_empty_lock_job_as_lost() {
    let dir = temp_dir("runner-empty-lock");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let key = "t-1-check-1000-1";
    let at = locked_check(&config.state, key, "");
    let old = std::time::SystemTime::now() - runner::EMPTY_LOCK_GRACE - Duration::from_secs(600);
    fs::File::options()
        .write(true)
        .open(at.join("lock"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(runner::dir_state(&at), JobDirState::Lost);
    let _runner = runner_for(&config);
    let exit = at.join("exit");
    wait_until("the lost job's exit", || exit.exists());
    assert_eq!(fs::read_to_string(&exit).unwrap().trim(), "lost");
    let _ = fs::remove_dir_all(&dir);
}

/// A heartbeat that read the jobs while one ran, held until that job's
/// `finished` has gone, does not count it when it is sent after.
#[test]
fn a_heartbeat_read_before_a_finished_and_sent_after_it_does_not_count_the_job() {
    let dir = temp_dir("beat-across-finished");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        worker.heartbeat = Duration::from_millis(50);
    });
    let (built, held) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    *worker.hold_beat.lock().unwrap() = Some((built, released));
    let key = "t-1-check-1000-1";
    // The job stays up until the test makes `release`, not for a time.
    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check =
        "touch ran; while [ ! -e release ]; do sleep 0.05; done".to_string();
    let reply = launched(&mut yardd, 1, key, order);
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");
    held.recv_timeout(Duration::from_secs(30))
        .expect("a heartbeat to read the job running");
    wait_until("the job to run", || lane.join("ran").exists());
    let lock = fs::read_to_string(worker.config.state.join(key).join("lock")).unwrap();
    let pid: libc::pid_t = lock.split_whitespace().next().unwrap().parse().unwrap();
    // SAFETY: kill takes plain integers; the pid is the job's supervisor.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    yardd.until("the job to finish", |line| match line {
        Message::Finished { key: got, .. } if got == key => Some(()),
        _ => None,
    });
    release.send(()).unwrap();
    fs::write(lane.join("release"), "").unwrap();
    let running = yardd.until("the held heartbeat", |line| match line {
        Message::Heartbeat { running, .. } => Some(running),
        _ => None,
    });
    assert_eq!(
        running, 0,
        "a heartbeat sent after the finish counted the job"
    );
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A job whose supervisor is killed ends as it did: its `exit` is written
/// `lost`, and `finished` goes out once.
#[test]
fn a_job_whose_supervisor_is_killed_finishes_lost_once() {
    let dir = temp_dir("supervisor-killed");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        worker.heartbeat = Duration::from_millis(50);
    });
    let key = "t-1-check-1000-1";
    let reply = launched(&mut yardd, 1, key, check_order(&lane));
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");
    wait_until("the job to run", || lane.join("ran").exists());
    let lock = fs::read_to_string(worker.config.state.join(key).join("lock")).unwrap();
    let pid: libc::pid_t = lock.split_whitespace().next().unwrap().parse().unwrap();
    // SAFETY: kill takes plain integers; the pid is the job's supervisor.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    let ended = yardd.until("the job to finish", |line| match line {
        Message::Finished { key: got, ended } if got == key => Some(ended),
        _ => None,
    });
    assert_eq!(ended.exit.trim(), "lost");
    let exit = worker.config.state.join(key).join("exit");
    assert_eq!(fs::read_to_string(&exit).unwrap().trim(), "lost");
    let mut beats = 0;
    yardd.until("five heartbeats after the finish", |line| match line {
        Message::Finished { key: got, .. } if got == key => panic!("{key} finished twice"),
        Message::Heartbeat { running, .. } => {
            assert_eq!(running, 0);
            beats += 1;
            (beats >= 5).then_some(())
        }
        _ => None,
    });
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A bare `refused` sends the reader to yardd's log; a proven refusal's
/// reason is logged as yardd gave it.
#[test]
fn a_bare_refusal_says_the_reason_is_in_yardds_log() {
    assert_eq!(
        WorkerError::Refused("refused".to_string()).to_string(),
        "yardd refused the register; the reason is in yardd's log"
    );
    assert_eq!(
        WorkerError::Refused("worker version 1 is not yardd's 2".to_string()).to_string(),
        "yardd refused this worker: worker version 1 is not yardd's 2"
    );
}
