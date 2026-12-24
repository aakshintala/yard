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
/// its own and waits until it has left the check's session. Not a platform
/// binary such as `sleep`: macOS hides a platform binary's environment from
/// all but root. With `bare`, the sleeper starts with an empty environment,
/// the check's mark gone, so only the process tree finds it.
pub(super) fn escaped_sleeper(pid: &Path, bare: bool) -> String {
    let exe = std::env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let env = match bare {
        true => "env -i ",
        false => "",
    };
    format!(
        "{env}{SLEEPER}='{pid}' '{exe}' --exact {module}::a_sleeper_that_left_its_session \
         --test-threads=1 >/dev/null 2>&1 & \
         while [ ! -e '{pid}' ]; do sleep 0.05; done",
        pid = pid.display(),
        exe = exe.display(),
    )
}

/// Kill `pid` if it runs, and say whether it did.
pub(super) fn reap(pid: &Path) -> bool {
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
    config.check = escaped_sleeper(&pid, false);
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
    let check = format!("{}; sleep 300", escaped_sleeper(&pid, false));
    // A stand-in for the runner: it starts the supervisor, waits for the
    // check to be under way, and exits.
    let status = crate::testing::command("/bin/sh")
        .arg("-c")
        .arg(
            "\"$0\" supervise --dir \"$1\" --runner $$ -- /bin/sh -c \"$2\" & \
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

/// The job dir of a check a test starts itself, with the inputs the
/// supervisor insists on.
fn bare_dir(setup: &Setup) -> PathBuf {
    let dir = setup.root.join("state").join("t-3-check-1-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "check").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    dir
}

/// A detached child that cleared its environment, so it carries no mark,
/// is still found: the supervisor adopts what the check leaves behind, and
/// walks its tree (Linux, where a process can ask for that).
#[cfg(target_os = "linux")]
#[test]
fn a_check_ends_a_detached_child_with_no_environment() {
    let setup = Setup::new("check-ends-bare");
    let mut config = setup.config();
    let pid = setup.root.join("escaped");
    config.check = escaped_sleeper(&pid, true);
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(
        !reap(&pid),
        "the check ended but its detached child with no environment still runs"
    );
}

/// t-1196: an orphan the supervisor adopts and that ends while the check
/// still runs is reaped then, not left a zombie until the check ends: a
/// zombie still answers `kill(pid, 0)`, so a check that waits for its own
/// orphan to go would wait in vain.
#[cfg(target_os = "linux")]
#[test]
fn an_adopted_orphan_that_ends_leaves_no_zombie_while_the_check_runs() {
    let setup = Setup::new("check-reaps-orphans");
    let dir = bare_dir(&setup);
    let orphan = setup.root.join("orphan");
    let seen = setup.root.join("seen");
    // The inner shell exits at once, so its `sleep` is orphaned to the
    // supervisor and ends 0.2 s later; the check then waits up to 5 s for
    // its pid to leave the process table.
    let check = format!(
        "/bin/sh -c 'sleep 0.2 & echo $! > {orphan}'; p=$(cat {orphan}); i=0; \
         while [ $i -lt 250 ]; do \
           [ -e /proc/$p ] || {{ echo gone > {seen}; exit 0; }}; \
           i=$((i+1)); sleep 0.02; \
         done; \
         cut -d' ' -f3 /proc/$p/stat > {seen}; exit 1",
        orphan = orphan.display(),
        seen = seen.display(),
    );
    let status = crate::testing::command(yard_binary())
        .arg("supervise")
        .arg("--dir")
        .arg(&dir)
        .arg("--")
        .args(["/bin/sh", "-c"])
        .arg(check)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        fs::read_to_string(&seen).unwrap().trim(),
        "gone",
        "the adopted orphan stayed in the process table (state shown) while the check ran"
    );
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "0");
}

/// t-1196: an adopted orphan that joined the supervisor's own process group
/// and then ended is reaped too, not skipped for ever as one of the
/// supervisor's own `ps` or `kill` children.
#[cfg(target_os = "linux")]
#[test]
fn an_adopted_orphan_in_the_supervisors_group_leaves_no_zombie_either() {
    let setup = Setup::new("check-reaps-grouped-orphans");
    let dir = bare_dir(&setup);
    let orphan = setup.root.join("orphan");
    let seen = setup.root.join("seen");
    let script = setup.root.join("orphan.py");
    fs::write(
        &script,
        "import os, sys, time\n\
         open(sys.argv[1], 'w').write(str(os.getpid()))\n\
         time.sleep(0.3)\n\
         try:\n    os.setpgid(0, os.getpgid(os.getppid()))\nexcept OSError:\n    pass\n\
         time.sleep(0.2)\n",
    )
    .unwrap();
    let check = format!(
        "/bin/sh -c 'python3 {script} {orphan} &'; sleep 0.1; p=$(cat {orphan}); i=0; \
         while [ $i -lt 250 ]; do \
           [ -e /proc/$p ] || {{ echo gone > {seen}; exit 0; }}; \
           i=$((i+1)); sleep 0.02; \
         done; \
         cut -d' ' -f3 /proc/$p/stat > {seen}; exit 1",
        script = script.display(),
        orphan = orphan.display(),
        seen = seen.display(),
    );
    let status = crate::testing::command(yard_binary())
        .arg("supervise")
        .arg("--dir")
        .arg(&dir)
        .arg("--")
        .args(["/bin/sh", "-c"])
        .arg(check)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::read_to_string(&seen).unwrap().trim(), "gone");
}

/// A runner that ended before its supervisor began, which finds its parent
/// is not that runner, never starts the check: it ends `lost`.
#[test]
fn a_check_whose_runner_ended_before_it_began_never_runs() {
    let setup = Setup::new("check-runner-gone");
    let dir = bare_dir(&setup);
    let mut gone = crate::testing::command("true").spawn().unwrap();
    gone.wait().unwrap();
    let ran = setup.root.join("ran");
    let status = crate::testing::command(yard_binary())
        .arg("supervise")
        .arg("--dir")
        .arg(&dir)
        .arg("--runner")
        .arg(gone.id().to_string())
        .arg("--")
        .args(["/bin/sh", "-c"])
        .arg(format!("touch '{}'", ran.display()))
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "lost");
    assert!(!ran.exists(), "the check ran for a runner that was gone");
}

/// The runner exits right after it starts the supervisor, so it may be gone
/// before the supervisor reads its own parent: the check still ends `lost`
/// and leaves nothing running, whichever came first.
#[test]
fn a_runner_that_exits_at_once_after_starting_a_check_loses_it() {
    let setup = Setup::new("check-runner-exits");
    let dir = bare_dir(&setup);
    let pid = setup.root.join("escaped");
    let check = format!("{}; sleep 300", escaped_sleeper(&pid, false));
    let status = crate::testing::command("/bin/sh")
        .arg("-c")
        .arg("\"$0\" supervise --dir \"$1\" --runner $$ -- /bin/sh -c \"$2\" & exit 0")
        .arg(yard_binary())
        .arg(&dir)
        .arg(&check)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(appears(&dir.join("exit")), "the check outlived its runner");
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "lost");
    if pid.exists() {
        assert!(!reap(&pid), "the check's child outlived its runner");
    }
}

/// A detached platform binary, whose environment the host may hide, is
/// either killed or named in the check's log, never left running unsaid.
#[test]
fn a_detached_process_whose_environment_is_hidden_is_named() {
    let setup = Setup::new("check-hidden-child");
    let mut config = setup.config();
    let pid = setup.root.join("hidden");
    config.check = format!(
        "perl -MPOSIX -e 'POSIX::setsid(); open F, \">$ARGV[0].tmp\"; print F $$; close F; \
         rename \"$ARGV[0].tmp\", $ARGV[0]; exec \"sleep\", \"300\"' '{pid}' & \
         while [ ! -e '{pid}' ]; do sleep 0.05; done",
        pid = pid.display()
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.dir(key).join("stdout")).unwrap();
    let number = fs::read_to_string(&pid).unwrap();
    let ran = reap(&pid);
    assert!(
        !ran || log.contains(number.trim()),
        "{number} still ran and the log does not name it: {log}"
    );
}

/// t-755: a check that ends on its own leaves nothing it started running. The
/// check starts one sleeper in its own process group and one that has left its
/// session, then exits 0. Both are gone when the job has ended.
#[test]
fn a_check_that_ends_leaves_no_process_it_started_running() {
    let setup = Setup::new("check-leaves-children");
    let mut config = setup.config();
    let (same, escaped) = (setup.root.join("same"), setup.root.join("escaped"));
    config.check = format!(
        "sleep 300 & echo $! > '{same}.tmp' && mv '{same}.tmp' '{same}'; {escaped}",
        same = same.display(),
        escaped = escaped_sleeper(&escaped, false),
    );
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let (same, escaped) = (reap(&same), reap(&escaped));
    assert!(!same, "the check ended but its background child still runs");
    assert!(!escaped, "the check ended but its setsid child still runs");
}

/// t-1757: a model job's end leaves nothing its command started, a child
/// that left the session and cleared its environment included.
#[cfg(target_os = "linux")]
#[test]
fn a_model_job_ends_a_detached_child_with_no_environment() {
    let setup = Setup::new("model-job-ends-bare");
    setup.record("DONE", "built");
    let pid = setup.root.join("escaped");
    fs::write(setup.bin("claude.pre"), escaped_sleeper(&pid, true)).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(
        !reap(&pid),
        "the model job ended but its setsid child still runs"
    );
}
