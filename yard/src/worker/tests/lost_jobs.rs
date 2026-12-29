//! Job dirs whose supervisor died are lost, and how the runner ends them.

use super::*;

/// A single jobs listing should check all live supervisors in one process look.
#[test]
fn ten_live_jobs_need_only_one_process_look() {
    const CHILD: &str = "YARD_BATCH_LOOK_CHILD";
    // hermetic: the parent sets this marker for the child.
    if std::env::var_os(CHILD).is_some() {
        let dir = temp_dir("batch-look-child");
        let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
        // hermetic: the parent passes locks for its live child processes.
        let locks: Vec<String> = serde_json::from_str(
            // hermetic: the parent passes these locks to its child.
            &std::env::var("YARD_BATCH_LOOK_LOCKS").unwrap(),
        )
        .unwrap();
        for (n, lock) in locks.iter().enumerate() {
            locked_check(&config.state, &format!("t-{}-check-1-1", n + 1), lock);
            let reused = lock.split_once(' ').unwrap().0;
            locked_check(
                &config.state,
                &format!("t-{}-check-1-1", n + 11),
                &format!("{reused} {NO_START}"),
            );
        }
        let runner = runner::Runner::new(config);
        let jobs = runner.jobs();
        assert_eq!(jobs.len(), 20);
        for job in &jobs {
            let ticket = job.key.split('-').nth(1).unwrap().parse::<usize>().unwrap();
            assert_eq!(
                job.state,
                if ticket > 10 {
                    JobDirState::Lost
                } else {
                    JobDirState::Running
                },
                "{}",
                job.key
            );
        }
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("batch-look");
    let ps = dir.join("ps");
    let count = dir.join("count");
    fs::write(
        &ps,
        "#!/bin/sh\necho look >> \"$YARD_BATCH_LOOK_COUNT\"\nexec /bin/ps \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&ps, fs::Permissions::from_mode(0o755)).unwrap();
    // hermetic: the child prepends its ps wrapper to the inherited tool path.
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
    // Keep distinct supervisors alive through the listing, and reap them on
    // every exit including an assertion failure.
    struct Children(Vec<std::process::Child>);
    impl Drop for Children {
        fn drop(&mut self) {
            for child in &mut self.0 {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    let yard = crate::testing::yard_binary();
    let mut children = Children(Vec::new());
    let mut locks = Vec::new();
    for _ in 0..10 {
        let child = crate::testing::command("/bin/sleep")
            .arg("300")
            .spawn()
            .unwrap();
        let pid = child.id();
        children.0.push(child);
        locks.push(format!(
            "{pid} {}",
            crate::ports::job_runner::live::process_start(pid).unwrap()
        ));
    }
    // jobs() never launches yard; hand the child an existing placeholder so
    // worker_config does not start a cargo build in the nested test process.
    let executable = std::env::current_exe().unwrap();
    let result = crate::testing::command(&executable)
        .args([
            "--exact",
            "worker::tests::lost_jobs::ten_live_jobs_need_only_one_process_look",
        ])
        .env(
            crate::testing::YARD_TEST_BINARY,
            crate::testing::handed(&executable),
        )
        .env(CHILD, "1")
        .env(
            crate::testing::YARD_TEST_BINARY,
            crate::testing::handed(yard),
        )
        .env(
            "YARD_BATCH_LOOK_LOCKS",
            serde_json::to_string(&locks).unwrap(),
        )
        .env("YARD_BATCH_LOOK_COUNT", &count)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "child status: {}\nstdout:\n{}\nstderr:\n{}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let looks = fs::read_to_string(count)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(looks, 1, "ten live jobs need one ps process");
}

/// An idle look must not reread logs or start a process per job. The same
/// measurement covers one job, ten jobs, and ten-times-longer logs.
#[cfg(target_os = "linux")]
#[test]
fn idle_jobs_have_one_process_look_and_read_no_log_bytes() {
    const CHILD: &str = "YARD_IDLE_SCALE_CHILD";
    // hermetic: the parent sets this marker for the child.
    if std::env::var_os(CHILD).is_some() {
        let dir = temp_dir("idle-scale-child");
        let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
        // hermetic: the parent supplies the lock for this child.
        let lock = std::env::var("YARD_BATCH_LOOK_LOCK").unwrap();
        // hermetic: the parent supplies the counter in its scratch dir.
        let count = std::env::var("YARD_BATCH_LOOK_COUNT").unwrap();
        let runner = runner::Runner::new(config.clone());
        let rchar = || -> u64 {
            fs::read_to_string("/proc/thread-self/io")
                .unwrap()
                .lines()
                .find_map(|line| line.strip_prefix("rchar: "))
                .unwrap()
                .parse()
                .unwrap()
        };
        for (jobs, lines) in [(1, 100), (10, 100), (10, 1000)] {
            for n in 1..=jobs {
                let key = format!("t-{n}-check-1-1");
                let job = locked_check(&config.state, &key, &lock);
                fs::write(
                    job.join("events.jsonl"),
                    "{\"kind\":\"said\"}\n".repeat(lines),
                )
                .unwrap();
                runner.events(&key, 0, u64::MAX).unwrap();
            }
            let before = rchar();
            for n in 1..=jobs {
                runner
                    .events(&format!("t-{n}-check-1-1"), lines as u64, u64::MAX)
                    .unwrap();
            }
            let used = rchar() - before;
            let overhead = rchar();
            let overhead = rchar() - overhead;
            assert!(
                used <= overhead + 64,
                "{jobs} idle logs of {lines} lines read {used} bytes (counter overhead {overhead})"
            );
            fs::write(&count, "").unwrap();
            assert_eq!(runner.jobs().len(), jobs);
            let looks = fs::read_to_string(&count).unwrap().lines().count();
            assert_eq!(
                looks, 1,
                "{jobs} jobs need one process-table read and one process"
            );
        }
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("idle-scale");
    let ps = dir.join("ps");
    let count = dir.join("count");
    fs::write(
        &ps,
        "#!/bin/sh\necho look >> \"$YARD_BATCH_LOOK_COUNT\"\nexec /bin/ps \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&ps, fs::Permissions::from_mode(0o755)).unwrap();
    let pid = std::process::id();
    let lock = format!(
        "{pid} {}",
        crate::ports::job_runner::live::process_start(pid).unwrap()
    );
    // As above, this child lists jobs but never launches the yard binary.
    let executable = std::env::current_exe().unwrap();
    let output = crate::testing::command(&executable)
        .args([
            "--exact",
            "worker::tests::lost_jobs::idle_jobs_have_one_process_look_and_read_no_log_bytes",
            "--nocapture",
        ])
        .env(
            crate::testing::YARD_TEST_BINARY,
            crate::testing::handed(&executable),
        )
        .env(CHILD, "1")
        .env("YARD_BATCH_LOOK_LOCK", lock)
        .env("YARD_BATCH_LOOK_COUNT", count)
        .env(
            "PATH",
            // hermetic: the child prepends its ps wrapper to the inherited tool path.
            format!("{}:{}", dir.display(), std::env::var("PATH").unwrap()),
        )
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Listing jobs must not mistake a reused pid for its old supervisor, or
/// lose a live supervisor whose lock predates recorded start times.
#[test]
fn a_jobs_listing_checks_each_supervisors_identity() {
    let dir = temp_dir("batch-identities");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let pid = std::process::id();
    let start = crate::ports::job_runner::live::process_start(pid).unwrap();
    for (n, lock) in [
        format!("{pid} {start}"),
        format!("{pid} {NO_START}"),
        pid.to_string(),
        format!("{} {NO_START}", dead_pid()),
    ]
    .iter()
    .enumerate()
    {
        locked_check(&config.state, &format!("t-{}-check-1-1", n + 1), lock);
    }
    let jobs = runner::Runner::new(config).jobs();
    assert_eq!(
        jobs.iter().map(|job| job.state).collect::<Vec<_>>(),
        [
            JobDirState::Running,
            JobDirState::Lost,
            JobDirState::Running,
            JobDirState::Lost
        ]
    );
}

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

/// A supervisor that finishes during registration must not have its work
/// discarded and restarted as lost.
#[test]
fn an_exit_written_during_the_supervisor_check_is_not_lost() {
    let dir = temp_dir("dir-state-finishing");
    let at = locked_check(&dir, "t-1-check-1-1", "123 456");
    let state = runner::dir_state_with(&at, std::time::SystemTime::now(), |_| {
        fs::write(at.join("exit"), "done").unwrap();
        false
    });
    assert_eq!(state, JobDirState::Ended);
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

/// A ticket placed on `lane-host`, with a run there.
fn placed_ticket(store: &Store) -> (TicketId, crate::types::RunId) {
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Work".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let run = store.start_run(ticket, "lane-host").unwrap();
    (ticket, run)
}

/// t-857, D-857-1: a host that registers again without a job the store runs
/// there (it rebooted) has it ended as lost, failed, with no park; the
/// ticket's next pass reserves a new job, not the lost one. A job with no
/// handle on a claimed ticket is left, as a pass may be launching it.
#[test]
fn a_job_a_rebooted_host_no_longer_has_ends_lost_and_the_next_pass_starts_anew() {
    use crate::ports::job_runner::JobState;
    use crate::store::Held;
    let dir = temp_dir("reboot-lost");
    // yardd already served this host once: no start-up wait is left.
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let lease = Duration::from_secs(600);
    // A pass waits on a job the host ran before it rebooted.
    let (ticket, run) = placed_ticket(&store);
    store.claim(ticket, "lane-host", lease).unwrap();
    let lost = store.new_job(run, ticket, JobKind::Build).unwrap();
    store.set_job_handle(lost.id, &lost.key).unwrap();
    // A pass on another ticket has reserved a job and not yet launched it.
    let (launching, other_run) = placed_ticket(&store);
    store.claim(launching, "lane-host", lease).unwrap();
    let starting = store.new_job(other_run, launching, JobKind::Build).unwrap();
    let relay = Relay::new(&addr);
    let worker = Arc::new(Worker::new(worker_config(&dir, &relay.addr, RIGHT)).unwrap());
    let _serving = Serving {
        relay,
        thread: Some(serve_in_thread(worker)),
    };
    wait_until("the worker registers", || {
        shared.workers.get("lane-host").is_some()
    });
    let jobs = store.jobs(ticket).unwrap();
    let ended = jobs.iter().find(|job| job.id == lost.id).unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert_eq!(ended.log.as_deref(), Some(crate::service::LOST_ON_REGISTER));
    let parked = crate::dispatcher::parked(&store, &[ticket]).unwrap();
    assert!(parked.is_empty(), "parked: {parked:?}");
    let held = Held {
        ticket,
        holder: "lane-host",
        lease,
    };
    let (next, left_behind) = store.reserve_job(held, run, JobKind::Build, true).unwrap();
    assert!(!left_behind, "the lost job was reserved again");
    assert_ne!(next.id, lost.id);
    let unfinished = store.unfinished_jobs_on("lane-host").unwrap();
    assert!(
        unfinished.iter().any(|job| job.key == starting.key),
        "{unfinished:?}"
    );
}

/// t-857: `yard job stop` on a job the host's worker does not have (the
/// host rebooted) ends it in the store as lost, and says so.
#[test]
fn a_job_stop_on_a_job_the_host_does_not_have_ends_it_in_the_store() {
    use crate::ports::job_runner::JobState;
    use crate::service::{Lanes, LiveLanes, tokens::LaneTokens};
    let dir = temp_dir("stop-unknown");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let relay = Relay::new(&addr);
    let worker = Arc::new(Worker::new(worker_config(&dir, &relay.addr, RIGHT)).unwrap());
    let _serving = Serving {
        relay,
        thread: Some(serve_in_thread(worker)),
    };
    wait_until("the worker registers", || {
        shared.workers.get("lane-host").is_some()
    });
    // A job the store says runs there, which the worker has no dir for.
    let (ticket, run) = placed_ticket(&store);
    store
        .claim(ticket, "lane-host", Duration::from_secs(600))
        .unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let lanes = LiveLanes {
        config: crate::config::Live::from(config.clone()),
        yard: yard_binary(),
        workers: shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };
    let by = Some("owner".to_string());
    let stopped = crate::cli::stop_jobs(
        &store,
        ticket,
        &by,
        "stuck",
        Default::default(),
        None,
        &|key| lanes.stop_job(ticket, key),
    )
    .unwrap();
    assert!(
        stopped.text.contains("lane-host has no such job"),
        "{}",
        stopped.text
    );
    assert!(
        stopped.text.contains("ended in the store as lost"),
        "{}",
        stopped.text
    );
    let row = store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.id == job.id)
        .unwrap();
    assert_eq!(row.state, Some(JobState::Failed));
    assert!(store.unfinished_jobs(ticket).unwrap().is_empty());
}

/// t-920: a check, a fix and a questions job a cancel took before their
/// supervisors started (a lock of `STOPPED`, an `exit` of `stopped`, no other
/// file) are collected through a real worker: the stop of the ticket's jobs ends each in the store, twice.
#[test]
fn a_job_a_cancel_stopped_before_it_started_is_collected_through_a_real_worker() {
    let dir = temp_dir("stopped-no-files");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let (ticket, run) = placed_ticket(&store);
    store
        .claim(ticket, "lane-host", Duration::from_secs(600))
        .unwrap();
    let wconfig = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let mut keys = Vec::new();
    for (kind, name) in [
        (JobKind::Check, "check"),
        (JobKind::Fix, "fix"),
        (JobKind::Questions, "questions"),
    ] {
        let job = store.new_job(run, ticket, kind).unwrap();
        store.set_job_handle(job.id, &job.key).unwrap();
        let at = wconfig.state.join(&job.key);
        fs::create_dir_all(&at).unwrap();
        fs::write(at.join("kind"), name).unwrap();
        fs::write(at.join("lock"), STOPPED).unwrap();
        fs::write(at.join("exit"), "stopped").unwrap();
        keys.push(job.key);
    }
    let relay = Relay::new(&addr);
    let worker = Arc::new(Worker::new(worker_config(&dir, &relay.addr, RIGHT)).unwrap());
    let _serving = Serving {
        relay,
        thread: Some(serve_in_thread(worker)),
    };
    wait_until("the worker registers", || {
        shared.workers.get("lane-host").is_some()
    });
    // The ticket's stop, as a pass makes it, over the real worker's
    // connection: it stops each job and collects its result, which has no
    // files. Before t-920 that read failed and left each job `running`.
    fs::create_dir_all(dir.join("yardd-side")).unwrap();
    let runner = crate::ports::job_runner::remote::RemoteJobRunner {
        workers: shared.workers.clone(),
        host: "lane-host".to_string(),
        lane_token: crate::ports::job_runner::remote::no_lane_token(),
        policy: crate::ports::job_runner::live::LiveJobRunner::new(
            // yardd's own jobs dir, apart from the worker's: no local dir
            // for the job exists, as on the host that ran into it.
            worker_config(&dir.join("yardd-side"), "127.0.0.1:1", RIGHT).live(),
        ),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    for pass in 0..2 {
        crate::service::pass::stop_jobs(&store, "lane-host", &shared, &runner, ticket, None)
            .unwrap();
        assert!(
            shared.lock().unstopped.is_empty(),
            "pass {pass}: {:?}",
            shared.lock().unstopped
        );
        assert!(
            store.unfinished_jobs(ticket).unwrap().is_empty(),
            "pass {pass}"
        );
    }
    let rows = store.jobs(ticket).unwrap();
    for key in &keys {
        let row = rows.iter().find(|row| &row.key == key).unwrap();
        assert!(row.state.is_some(), "{key} still running");
        // Ended with the worker's exit: yardd's copy of it says `stopped`.
        let mark = runner.policy.state().join(key).join("exit");
        assert_eq!(fs::read_to_string(mark).unwrap(), "stopped", "{key}");
    }
}

/// t-1032: a check that ended with an `exit` whose wait then fails (its base
/// run cannot start) still finishes: `finished` goes to yardd. Today the wait's
/// error is only logged, so yardd is never told and the job reads running.
#[test]
fn a_check_whose_wait_fails_after_its_exit_still_finishes() {
    let dir = temp_dir("check-wait-fails");
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let (worker, _listener, mut yardd, _thread) = connected_with(&dir, 7200, |worker| {
        worker.heartbeat = Duration::from_millis(50);
    });
    let key = "t-1-check-1000-1";
    let mut order = check_order(&lane);
    let check = order.check.as_mut().unwrap();
    check.check = "echo 'test widgets::a ... FAILED'; exit 101".to_string();
    // The lane is no git repo: the base run's checkout cannot be made.
    check.check_tests = Some("true".to_string());
    let reply = launched(&mut yardd, 1, key, order);
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");
    let exit = worker.config.state.join(key).join("exit");
    wait_until("the check's exit", || exit.exists());
    let ended = yardd.until("the check to finish", |line| match line {
        Message::Ended { key: got, ended } | Message::Finished { key: got, ended }
            if got == key =>
        {
            Some(ended)
        }
        _ => None,
    });
    assert_eq!(ended.state, JobState::Failed);
    assert_eq!(ended.log, "stdout");
    let job = worker.config.state.join(key);
    assert!(!job.join("base-wait").exists(), "base-wait left behind");
    let stdout = fs::read_to_string(job.join("stdout")).unwrap();
    assert!(stdout.contains("waiting on it after failed"), "{stdout}");
    // The worker no longer lists the check as running, once its watch ends.
    let runner = runner_for(&worker.config);
    wait_until("the check to leave the running list", || {
        runner
            .jobs()
            .iter()
            .all(|entry| entry.key != key || entry.state != JobDirState::Running)
    });
    // A yardd that missed the message (down, or reconnected) asks `result`
    // with no peer connected, and gets the same failure.
    yardd.drop_connection();
    match runner.result(key).unwrap() {
        crate::worker::runner::Answer::Value(ok) => assert_eq!(ok["state"], "failed", "{ok}"),
        _ => panic!("not a value"),
    }
    let again = fs::read_to_string(job.join("stdout")).unwrap();
    assert_eq!(again.matches("waiting on it after failed").count(), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// A real yardd listener and worker, a store ticket with a check job
/// reserved, and the yardd-side runner: the job's key, its row, and the parts.
struct CheckRig {
    dir: TempDir,
    shared: Arc<Shared>,
    store: Store,
    ticket: TicketId,
    job: crate::store::Job,
    runner: crate::ports::job_runner::remote::RemoteJobRunner,
    worker: Arc<Worker>,
    serving: Serving,
    config: Config,
}

fn check_rig(name: &str, check: &str) -> CheckRig {
    let dir = temp_dir(name);
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    // Slot holds are kept in the store, as `yardd` starts.
    let shared = crate::service::started(&config, &store, Vec::new()).unwrap();
    let (config, addr) = listen(&dir, shared.clone());
    let (ticket, run) = placed_ticket(&store);
    store
        .claim(ticket, "lane-host", Duration::from_secs(600))
        .unwrap();
    let relay = Relay::new(&addr);
    let worker = Arc::new(Worker::new(worker_config(&dir, &relay.addr, RIGHT)).unwrap());
    let serving = Serving {
        relay,
        thread: Some(serve_in_thread(worker.clone())),
    };
    wait_until("the worker registers", || {
        shared.workers.get("lane-host").is_some()
    });
    // Reserved after the worker registered: a job the host lacks at its
    // register is ended as lost.
    let job = store.new_job(run, ticket, JobKind::Check).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    fs::create_dir_all(dir.join("yardd-side")).unwrap();
    let runner = crate::ports::job_runner::remote::RemoteJobRunner {
        workers: shared.workers.clone(),
        host: "lane-host".to_string(),
        lane_token: crate::ports::job_runner::remote::no_lane_token(),
        policy: crate::ports::job_runner::live::LiveJobRunner::new(
            worker_config(&dir.join("yardd-side"), "127.0.0.1:1", RIGHT).live(),
        ),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    // The lane is no git repo: the check's base run cannot be made.
    let mut order = check_order(&lane);
    order.ticket = Some(ticket);
    let spec = order.check.as_mut().unwrap();
    spec.check = check.to_string();
    spec.check_tests = Some("true".to_string());
    let connection = shared.workers.get("lane-host").unwrap();
    let key = job.key.clone();
    let reply = connection
        .call_for("job_runner", |id| Message::Launch {
            id,
            key,
            order: Box::new(order),
            token: None,
        })
        .unwrap();
    assert!(matches!(reply, Message::Started { .. }), "{reply:?}");
    CheckRig {
        dir,
        shared,
        store,
        ticket,
        job,
        runner,
        worker,
        serving,
        config,
    }
}

/// Wait, within the bound, for yardd's runner to see the job end.
fn ended_in_yardd(rig: &CheckRig) -> crate::ports::job_runner::JobState {
    use crate::ports::job_runner::JobRunner;
    let handle = JobHandle(rig.job.key.clone());
    let mut state = None;
    wait_until("yardd to see the check end", || {
        state = rig
            .runner
            .wait_for(&handle, Duration::from_millis(200))
            .ok()
            .flatten();
        state.is_some()
    });
    state.unwrap()
}

/// t-1032: yardd's side of a check whose wait fails after its exit: the
/// runner sees it end failed, the job's result carries the diagnostic, and
/// recording it in the store leaves no unfinished job on the ticket.
#[test]
fn yardd_ends_a_check_whose_wait_failed_after_its_exit() {
    use crate::ports::job_runner::{JobRunner, JobState};
    let rig = check_rig(
        "check-wait-fails-yardd",
        "echo 'test a::b ... FAILED'; exit 101",
    );
    assert_eq!(ended_in_yardd(&rig), JobState::Failed);
    let result = rig.runner.result(&JobHandle(rig.job.key.clone())).unwrap();
    let log = fs::read_to_string(&result.log).unwrap();
    assert!(log.contains("waiting on it after failed"), "{log}");
    assert!(rig.store.unfinished_jobs(rig.ticket).unwrap().len() == 1);
    rig.store
        .finish_job(rig.job.id, JobState::Failed, "stdout", result.tokens)
        .unwrap();
    assert!(rig.store.unfinished_jobs(rig.ticket).unwrap().is_empty());
    let row = rig.store.jobs(rig.ticket).unwrap();
    assert_eq!(row[0].state, Some(JobState::Failed));
    let _ = fs::remove_dir_all(&rig.dir);
}

/// t-1032: the connection drops while the check runs and the worker's watch
/// ends it with nobody connected; yardd reconnects and still learns it ended
/// failed, within the bound.
#[test]
fn a_check_that_fails_its_wait_while_yardd_is_away_still_ends_after_reconnect() {
    use crate::ports::job_runner::JobState;
    let rig = check_rig(
        "check-wait-fails-away",
        "sleep 2; echo 'test a::b ... FAILED'; exit 101",
    );
    let mut rig = rig;
    let to = rig.serving.relay.target();
    rig.serving.relay.cut(None);
    wait_until("the link to leave the table", || {
        rig.shared.workers.get("lane-host").is_none()
    });
    let state = rig.worker.config.state.join(&rig.job.key);
    wait_until("the check's exit", || state.join("exit").exists());
    wait_until("the watch to give up its base-wait", || {
        !state.join("base-wait").exists()
            && !runner_for(&rig.worker.config)
                .jobs()
                .iter()
                .any(|job| job.key == rig.job.key && job.state == JobDirState::Running)
    });
    // The worker's serve loop returned when the link dropped: serve again.
    rig.serving.thread.take().unwrap().join().unwrap();
    rig.serving.relay.cut(to.as_deref());
    rig.serving.thread = Some(serve_in_thread(rig.worker.clone()));
    wait_until("the worker registers again", || {
        rig.shared.workers.get("lane-host").is_some()
    });
    assert_eq!(ended_in_yardd(&rig), JobState::Failed);
    let _ = fs::remove_dir_all(&rig.dir);
}

/// `yard job stop` of `ticket` through yardd's own handler and lanes: what it
/// printed.
fn job_stop(config: &Config, shared: &Arc<Shared>, ticket: TicketId) -> String {
    use crate::service::server::{Request, Response, Server};
    use crate::service::{LiveLanes, tokens::LaneTokens};
    let server = Server {
        config: config.clone().into(),
        clock: Arc::new(SystemClock),
        lanes: Arc::new(LiveLanes {
            config: config.clone().into(),
            yard: yard_binary(),
            workers: shared.workers.clone(),
            tokens: Default::default(),
            lane_tokens: LaneTokens::default(),
        }),
        shared: shared.clone(),
        request_timeout: Duration::from_secs(10),
        response_timeout: Duration::from_secs(10),
    };
    let args = ["yard", "--config", "c", "job", "stop"];
    let id = ticket.to_string();
    let args = args.into_iter().chain([id.as_str(), "--why", "stuck"]);
    let command = <crate::cli::Cli as clap::Parser>::parse_from(args).command;
    match server.answer(&Request {
        command,
        stdin: String::new(),
        token: None,
    }) {
        Response::Ok(output) => output.text,
        Response::Error(error) => panic!("{error}"),
    }
}

/// t-1969: `yard job stop` through yardd's own handler on a check its worker
/// does not have frees the host's only build slot, which no pass waits on.
#[test]
fn a_job_stop_that_ends_a_check_lost_frees_its_slot_on_a_worker_host() {
    use crate::service::gate::{HeldBack, Need};
    let dir = temp_dir("stop-slot");
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let shared = crate::service::started(&config, &store, Vec::new()).unwrap();
    let (config, addr) = listen(&dir, shared.clone());
    let relay = Relay::new(&addr);
    let worker = Arc::new(Worker::new(worker_config(&dir, &relay.addr, RIGHT)).unwrap());
    let _serving = Serving {
        relay,
        thread: Some(serve_in_thread(worker)),
    };
    wait_until("the worker registers", || {
        shared.workers.get("lane-host").is_some()
    });
    let (ticket, run) = placed_ticket(&store);
    let job = store.new_job(run, ticket, JobKind::Check).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let slots = shared.slots("lane-host");
    slots.set_cap(1);
    let need = Need::default();
    // Without this machine's own readings, whose guards could hold it.
    wait_until("the check takes the slot", || {
        slots.set_gauges(None);
        slots.take(&job.key, Duration::ZERO, &need).is_ok()
    });
    assert_eq!(store.slot_holds("lane-host").unwrap().len(), 1);

    let said = job_stop(&config, &shared, ticket);
    assert!(said.contains("ended in the store as lost"), "{said}");
    assert_eq!(slots.number(&job.key), None);
    assert!(store.slot_holds("lane-host").unwrap().is_empty());
    // The next build finds the slot free. This machine's own readings may
    // still hold it, and those are asked only once a slot is free.
    let next = slots.take("next", Duration::ZERO, &need);
    assert_ne!(next, Err(HeldBack::Full));
}

/// t-1969: a second `yard job stop` of a check still running on a connected
/// worker ends it lost and frees the host's only build slot.
#[test]
fn a_second_job_stop_of_a_check_on_a_worker_host_frees_its_slot() {
    use crate::ports::job_runner::JobState;
    use crate::service::gate::Need;
    let rig = check_rig("stop-twice-worker", "sleep 120");
    let key = &rig.job.key;
    let slots = rig.shared.slots("lane-host");
    slots.set_cap(1);
    let need = Need::default();
    // Without this machine's own readings, whose guards could hold it.
    wait_until("the check takes the slot", || {
        slots.set_gauges(None);
        slots.take(key, Duration::ZERO, &need).is_ok()
    });

    let said = job_stop(&rig.config, &rig.shared, rig.ticket);
    assert!(said.contains("stopped check job"), "{said}");
    assert!(!said.contains("lost"), "{said}");
    // Stopped but not ended in the store: it keeps the slot.
    assert_eq!(rig.store.unfinished_jobs(rig.ticket).unwrap().len(), 1);
    assert_eq!(slots.number(key), Some(1));
    assert_eq!(rig.store.slot_holds("lane-host").unwrap().len(), 1);

    let said = job_stop(&rig.config, &rig.shared, rig.ticket);
    assert!(said.contains("ended in the store as lost"), "{said}");
    let row = &rig.store.jobs(rig.ticket).unwrap()[0];
    assert_eq!(row.state, Some(JobState::Failed));
    // Freed by the stop: nothing has looked for a slot since.
    assert_eq!(slots.number(key), None);
    assert!(rig.store.slot_holds("lane-host").unwrap().is_empty());
    wait_until("the next build takes the slot", || {
        slots.set_gauges(None);
        slots.take("next", Duration::ZERO, &need) == Ok(1)
    });
    let _ = fs::remove_dir_all(&rig.dir);
}
