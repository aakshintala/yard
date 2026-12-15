//! t-755: a check and everything it started end together.

use super::*;

/// A wait of up to 30 s for `path` to exist.
fn appears(path: &Path) -> bool {
    let until = Instant::now() + Duration::from_secs(30);
    while !path.exists() && Instant::now() < until {
        thread::sleep(Duration::from_millis(20));
    }
    path.exists()
}

/// Set in the child [`escaped_sleeper`] starts: where it writes its pid.
const SLEEPER: &str = "YARD_TEST_CHECK_END_SLEEPER";

/// The sleeper's half: nothing unless [`SLEEPER`] is set. Then it leaves its
/// session, as t-266's test binary did, writes its pid and sleeps.
#[test]
fn a_sleeper_that_left_its_session() {
    // hermetic: escaped_sleeper sets it for this child process.
    let Some(pid) = std::env::var_os(SLEEPER) else {
        return;
    };
    // SAFETY: setsid takes nothing and touches no memory.
    assert_ne!(unsafe { libc::setsid() }, -1);
    let tmp = format!("{}.tmp", Path::new(&pid).display());
    fs::write(&tmp, std::process::id().to_string()).unwrap();
    fs::rename(&tmp, &pid).unwrap();
    thread::sleep(Duration::from_secs(300));
}

/// A shell line that starts this test binary as a sleeper in a session of
/// its own and waits until it has left the check's session, so only the
/// check's mark finds it. Not a platform binary such as `sleep`: macOS
/// hides a platform binary's environment from all but root.
fn escaped_sleeper(pid: &Path) -> String {
    let exe = std::env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    format!(
        "{SLEEPER}='{pid}' '{exe}' --exact {module}::a_sleeper_that_left_its_session \
         --test-threads=1 >/dev/null 2>&1 & \
         while [ ! -e '{pid}' ]; do sleep 0.05; done",
        pid = pid.display(),
        exe = exe.display(),
    )
}

/// Kill `pid` if it runs, and say whether it did.
fn reap(pid: &Path) -> bool {
    let pid = fs::read_to_string(pid).unwrap();
    let ran = running(&pid);
    let _ = crate::testing::command("kill")
        .args(["-KILL", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status();
    ran
}

/// A check whose child called `setsid` before the check ended leaves it
/// running no more.
#[test]
fn a_check_ends_a_child_that_left_its_session() {
    let setup = Setup::new("check-ends-setsid");
    let mut config = setup.config();
    let pid = setup.root.join("escaped");
    config.check = escaped_sleeper(&pid);
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(
        !reap(&pid),
        "the check ended but its setsid child still runs"
    );
}

/// The runner that started a check's supervisor stops: the check and what
/// it started are killed and the check is recorded `lost`, to run again.
#[test]
fn a_check_ends_when_its_runner_stops() {
    let setup = Setup::new("check-runner-stops");
    let dir = setup.root.join("state").join("t-3-check-1-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "check").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    let pid = setup.root.join("escaped");
    let check = format!("{}; sleep 300", escaped_sleeper(&pid));
    // A stand-in for the runner: it starts the supervisor, waits for the
    // check to be under way, and exits.
    let status = crate::testing::command("/bin/sh")
        .arg("-c")
        .arg(
            "\"$0\" supervise --dir \"$1\" -- /bin/sh -c \"$2\" & \
             while [ ! -e \"$3\" ]; do sleep 0.05; done",
        )
        .arg(yard_binary())
        .arg(&dir)
        .arg(&check)
        .arg(&pid)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(appears(&dir.join("exit")), "the check outlived its runner");
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "lost");
    assert!(
        !reap(&pid),
        "the runner stopped but the check's child still runs"
    );
}
