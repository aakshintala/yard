//! A job's process group and session are killed whole.

use super::*;

/// A hub that starts just before the harness ends must lose the job mark in
/// the final cleanup, even if the periodic watcher has not seen it yet.
#[cfg(target_os = "linux")]
#[test]
fn a_late_listening_hub_is_unmarked_and_spared_at_job_end() {
    let setup = Setup::new("late-hub");
    setup.record("DONE", "built");
    let home = setup.root.join("fiber");
    fs::create_dir_all(home.join("run")).unwrap();
    let pid_file = setup.root.join("hub-pid");
    let script = setup.root.join("hub.py");
    fs::write(&script, "import os, socket, sys, time\ns = socket.socket(socket.AF_UNIX)\ns.bind(sys.argv[1])\ns.listen(1)\nopen(sys.argv[2] + '.tmp', 'w').write(str(os.getpid()))\nos.rename(sys.argv[2] + '.tmp', sys.argv[2])\ntime.sleep(300)\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        format!("python3 '{}' '{}' '{}' </dev/null >/dev/null 2>&1 &\nwhile [ ! -s '{}' ]; do sleep 0.01; done\n", script.display(), home.join("run/hub").display(), pid_file.display(), pid_file.display()),
    ).unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    wait_for_file(&pid_file);
    let pid: i32 = fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    struct Hub(i32);
    impl Drop for Hub {
        fn drop(&mut self) {
            // SAFETY: kill takes only a pid and a signal.
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }
    let hub = Hub(pid);
    let limit = || {
        // SAFETY: prlimit only writes to the valid limit pointer.
        unsafe {
            let mut value: libc::rlimit = std::mem::zeroed();
            assert_eq!(
                libc::prlimit(hub.0, libc::RLIMIT_LOCKS, std::ptr::null(), &mut value),
                0
            );
            value
        }
    };
    let marked = limit();
    assert_ne!(marked.rlim_cur, marked.rlim_max, "hub was already unmarked");
    // The old watcher would remove the mark on its next 200 ms tick.
    thread::sleep(Duration::from_millis(500));
    assert_eq!(limit().rlim_cur, marked.rlim_cur, "hub scanned too soon");
    fs::remove_file(setup.bin("claude.hold")).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let unmarked = limit();
    assert_eq!(
        unmarked.rlim_cur, unmarked.rlim_max,
        "hub kept the job mark"
    );
}

/// A timed-out check's group is gone when `kill_group` returns, not only its
/// leader. A member that cannot go yet is forced here: a zombie in the group,
/// whose parent (this test) has not reaped it, stays a member however often it
/// is killed, so `kill_group` must still be waiting after the leader is
/// reaped, and return once the member is reaped.
#[test]
fn kill_group_waits_for_a_member_that_outlives_the_leader() {
    use std::os::unix::process::CommandExt;
    let mut leader = crate::testing::command("sleep")
        .arg("100")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = leader.id();
    let mut member = crate::testing::command("true")
        .process_group(pid as i32)
        .spawn()
        .unwrap();
    // Wait without reaping, so `member` stays a zombie in the group.
    let until = Instant::now() + Duration::from_secs(60);
    while !member_is_zombie(member.id()) {
        assert!(Instant::now() < until, "the member never exited");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(group_alive(pid as i32), "no group to kill");
    let (done, returned) = std::sync::mpsc::channel();
    let killer = thread::spawn(move || {
        kill_group(pid, Some(&mut leader));
        done.send(()).unwrap();
    });
    assert!(
        returned.recv_timeout(Duration::from_millis(1500)).is_err(),
        "kill_group returned while a member of the group remained"
    );
    member.wait().unwrap();
    returned
        .recv_timeout(Duration::from_secs(30))
        .expect("kill_group did not return once the group was empty");
    killer.join().unwrap();
    assert!(!group_alive(pid as i32), "group still alive");
}

fn member_is_zombie(pid: u32) -> bool {
    let out = crate::testing::command("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().starts_with('Z')
}

/// The wait for a group to empty does not give up at `STOP_WAIT`: a member
/// that stays past it must still be waited for.
#[test]
fn wait_until_gone_outlasts_the_stop_wait() {
    let gone_at = Instant::now() + STOP_WAIT + Duration::from_millis(300);
    wait_until_gone(|| Instant::now() < gone_at);
    assert!(
        Instant::now() >= gone_at,
        "returned while a member remained"
    );
}

/// Set by the leader test below for the process it starts under `setsid`.
const LEADER_CHILD: &str = "YARD_TEST_RUNNER_LEADER_CHILD";

/// A session leader ending its session returns at once, not after `STOP_WAIT`.
#[test]
fn end_session_returns_when_only_the_leader_is_left() {
    use std::os::unix::process::CommandExt;
    let module = module_path!().split_once("::").unwrap().1;
    let child = format!("{module}::a_session_leader_ends_its_session");
    let mut command = crate::testing::command(std::env::current_exe().unwrap());
    command
        .args(["--exact", child.as_str(), "--test-threads=1"])
        .env(LEADER_CHILD, "1");
    // SAFETY: setsid is async-signal-safe and touches no memory.
    unsafe { command.pre_exec(|| Ok(()).inspect(|_| _ = libc::setsid())) };
    let out = command.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "the leader counted itself\n{text}");
    assert!(text.contains("1 passed"), "the child ran nothing: {text}");
}

/// The child of the test above. Without [`LEADER_CHILD`] it passes at once.
#[test]
fn a_session_leader_ends_its_session() {
    // hermetic: the test above sets it for this child.
    if std::env::var_os(LEADER_CHILD).is_none() {
        return;
    }
    let mut sleeper = crate::testing::command("sleep").arg("30").spawn().unwrap();
    let start = Instant::now();
    let _ = end_session(std::process::id() as i32, SIGTERM, false, STOP_WAIT);
    let took = start.elapsed();
    let _ = sleeper.wait();
    assert!(took < Duration::from_millis(500), "took {took:?}");
}

/// A timeout kill of a job that exits on TERM ends within 500 ms of a job that
/// ends by itself at the same moment.
#[test]
fn a_timeout_kill_of_a_term_responsive_job_returns_at_once() {
    let run = |name: &str, check: &str, timeout_ms: u64| {
        let setup = Setup::new(name);
        let mut config = setup.config();
        config.check = check.to_string();
        config.check_timeout = Duration::from_millis(timeout_ms);
        let runner = LiveJobRunner::new(config);
        let start = Instant::now();
        let spec = setup.spec(JobKind::Check);
        let job = runner.start("t-3-check-1-1", &spec).unwrap();
        runner.wait_for(&job, wait::bound()).unwrap();
        start.elapsed()
    };
    let by_itself = run("check-ends-itself", "sleep 0.2", 30_000);
    let killed = run("check-timeout-fast", "sleep 30 & wait", 200);
    let extra = killed.saturating_sub(by_itself);
    assert!(extra.as_millis() < 500, "the kill took {extra:?} more");
}
