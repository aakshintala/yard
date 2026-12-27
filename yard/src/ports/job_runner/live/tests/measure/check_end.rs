//! t-755, t-1757: a check, or a model job under its supervisor, and
//! everything it started end together.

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

/// A model job whose harness starts the detached child with no environment
/// at `pid`, then runs until it is ended.
#[cfg(target_os = "linux")]
fn held_with_child(name: &str) -> (Setup, PathBuf) {
    let setup = Setup::new(name);
    setup.record("DONE", "built");
    let pid = setup.root.join("escaped");
    fs::write(setup.bin("claude.pre"), escaped_sleeper(&pid, true)).unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    (setup, pid)
}

/// Whether the process whose pid is in the file `pid` runs.
#[cfg(target_os = "linux")]
fn runs(pid: &Path) -> bool {
    running(&fs::read_to_string(pid).unwrap())
}

/// t-1757: a stop ends the detached child too.
#[cfg(target_os = "linux")]
#[test]
fn a_stopped_model_job_ends_a_detached_child_with_no_environment() {
    let (setup, pid) = held_with_child("model-job-stop-bare");
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&pid);
    assert!(runs(&pid), "the child did not run before the stop");
    runner.stop(key).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert!(!reap(&pid), "the job was stopped but its child still runs");
}

/// t-1757: a timeout ends the detached child too. The limit counts from
/// before the harness runs, so on a loaded host it can pass before the child
/// starts: that job proves nothing and is tried again with a longer limit.
#[cfg(target_os = "linux")]
#[test]
fn a_model_job_past_its_limit_ends_a_detached_child_with_no_environment() {
    for limit in [3, 10, 30] {
        let (setup, pid) = held_with_child("model-job-timeout-bare");
        let mut config = setup.harnessed(&[]);
        config.job_timeout = Some(Duration::from_secs(limit));
        let runner = LiveJobRunner::new(config);
        let key = "t-3-build-1-1";
        let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
        assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
        if !pid.exists() {
            continue;
        }
        assert!(setup.job_dir(key).join("timeout").exists());
        assert!(!reap(&pid), "the job timed out but its child still runs");
        return;
    }
    panic!("the child never started within the limit");
}

/// t-1757: the end of one model job leaves another's detached child alone.
#[cfg(target_os = "linux")]
#[test]
fn the_end_of_one_model_job_leaves_anothers_child_running() {
    let (one, one_pid) = held_with_child("model-jobs-one");
    let (two, two_pid) = held_with_child("model-jobs-two");
    let key = "t-3-build-1-1";
    let start = |setup: &Setup| {
        let runner = LiveJobRunner::new(setup.harnessed(&[]));
        let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
        (runner, job)
    };
    let (first, first_job) = start(&one);
    let (second, second_job) = start(&two);
    wait_for_file(&one_pid);
    wait_for_file(&two_pid);
    fs::remove_file(one.bin("claude.hold")).unwrap();
    assert_eq!(first.wait(&first_job).unwrap(), JobState::Succeeded);
    let (first_child, second_child) = (reap(&one_pid), runs(&two_pid));
    let second_going = !two.job_dir(key).join("exit").exists();
    fs::remove_file(two.bin("claude.hold")).unwrap();
    assert_eq!(second.wait(&second_job).unwrap(), JobState::Succeeded);
    let second_after = reap(&two_pid);
    assert!(!first_child, "the first job's child outlived it");
    assert!(
        second_child,
        "the first job's end killed the second's child"
    );
    assert!(second_going, "the first job's end ended the second");
    assert!(!second_after, "the second job's child outlived it");
}

/// t-1757: a runner that restarts leaves a model job and its child running,
/// and the job's own end still ends the child.
#[cfg(target_os = "linux")]
#[test]
fn a_restarted_runner_leaves_a_model_job_and_its_child_running() {
    let (setup, pid) = held_with_child("model-job-restart");
    let key = "t-3-build-1-1";
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&pid);
    drop(runner);
    let again = LiveJobRunner::new(setup.harnessed(&[]));
    let short = Duration::from_millis(500);
    assert_eq!(again.wait_for(&job, short).unwrap(), None);
    let child = runs(&pid);
    fs::remove_file(setup.bin("claude.hold")).unwrap();
    assert_eq!(again.wait(&job).unwrap(), JobState::Succeeded);
    assert!(child, "the restart ended the job's child");
    assert!(!reap(&pid), "the job ended but its child still runs");
}

/// t-1757: after a model job's supervisor died, the runner that records the
/// end kills what left the session but kept its environment, by its mark.
#[test]
fn a_dead_supervisors_model_job_ends_a_detached_child_by_its_mark() {
    let setup = Setup::new("model-job-dead-supervisor");
    setup.record("DONE", "built");
    let pid = setup.root.join("escaped");
    fs::write(setup.bin("claude.pre"), escaped_sleeper(&pid, false)).unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&pid);
    kill_supervisor(&setup, key);
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert!(!reap(&pid), "the job was recorded ended, its child runs");
}

/// t-1757: Fiber's shared hub, started by the job itself in a `FIBER_HOME`
/// only the job knows, outlives it, while the job's children from before and
/// after it are ended, wherever they work. An orphan of the hub's own, which
/// could be a command of another job's session, is left and named.
#[cfg(target_os = "linux")]
#[test]
fn a_model_jobs_end_spares_a_hub_it_started() {
    let setup = Setup::new("mj-hub");
    setup.record("DONE", "built");
    let home = setup.root.join("f");
    fs::create_dir_all(home.join("run")).unwrap();
    let [before, hub, after, away, theirs] =
        ["before", "hub", "after", "away", "theirs"].map(|name| setup.root.join(name));
    let script = setup.root.join("hub.py");
    fs::write(
        &script,
        "import os, socket, sys, time\n\
         os.setsid()\n\
         s = socket.socket(socket.AF_UNIX)\n\
         s.bind(sys.argv[1])\n\
         s.listen(8)\n\
         open(sys.argv[2] + '.tmp', 'w').write(str(os.getpid()))\n\
         os.rename(sys.argv[2] + '.tmp', sys.argv[2])\n\
         time.sleep(2)\n\
         child = os.fork()\n\
         if child == 0:\n\
         \x20   if os.fork() == 0:\n\
         \x20       os.setsid()\n\
         \x20       s.close()\n\
         \x20       os.chdir('/')\n\
         \x20       open(sys.argv[3] + '.tmp', 'w').write(str(os.getpid()))\n\
         \x20       os.rename(sys.argv[3] + '.tmp', sys.argv[3])\n\
         \x20       time.sleep(300)\n\
         \x20   os._exit(0)\n\
         os.waitpid(child, 0)\n\
         time.sleep(300)\n",
    )
    .unwrap();
    // The hub begins at least two clock ticks after the first child.
    let pre = format!(
        "{first}; sleep 0.1; export FIBER_HOME='{home}'; \
         python3 '{script}' \"$FIBER_HOME/run/hub\" '{hub}' '{theirs}' >/dev/null 2>&1 & \
         while [ ! -e '{theirs}' ]; do sleep 0.05; done; {last}; (cd / && {away})",
        first = escaped_sleeper(&before, true),
        last = escaped_sleeper(&after, true),
        away = escaped_sleeper(&away, true),
        script = script.display(),
        home = home.display(),
        hub = hub.display(),
        theirs = theirs.display(),
    );
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let named = fs::read_to_string(&theirs).unwrap();
    let [before, hub, after, away, theirs] = [before, hub, after, away, theirs].map(|p| reap(&p));
    let log = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(hub, "the job's end killed the shared hub: {log}");
    assert!(!before, "a child from before the hub still runs: {log}");
    assert!(!after, "a child in the job's worktree still runs: {log}");
    assert!(
        !away,
        "a child outside the job's worktree still runs: {log}"
    );
    assert!(theirs, "the hub's own orphan was killed: {log}");
    assert!(log.contains(named.trim()), "{named} is not named: {log}");
}

/// A formatter must carry the job mark used to find detached children on macOS.
#[test]
fn a_model_jobs_format_command_sees_its_cleanup_mark() {
    let setup = Setup::new("model-job-format-mark");
    setup.record("DONE", "built");
    let lane = setup.repo();
    let mark = setup.root.join("format-mark");
    let mut config = setup.harnessed(&[]);
    config.format = Some(format!(
        "printf '%s' \"${{YARD_CHECK_ID-}}\" > '{}'",
        mark.display()
    ));
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        worktree: lane,
        ..setup.spec(JobKind::Build)
    };
    let key = "t-3-build-1-1";
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(
        fs::read_to_string(mark).unwrap(),
        setup.job_dir(key).to_string_lossy(),
        "the format command did not receive the job's cleanup mark"
    );
}

/// t-1757: what a format command that succeeds leaves running is ended too.
#[test]
fn a_model_job_ends_what_a_successful_format_left_running() {
    let setup = Setup::new("model-job-format-child");
    setup.record("DONE", "built");
    let lane = setup.repo();
    let pid = setup.root.join("formatter");
    let mut config = setup.harnessed(&[]);
    config.format = Some(escaped_sleeper(&pid, false));
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        worktree: lane,
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(!reap(&pid), "the job ended but its formatter's child runs");
}

/// t-1757: an orphan a model job leaves that ends while the job runs is
/// reaped then, and the harness's own end is still read.
#[cfg(target_os = "linux")]
#[test]
fn an_adopted_orphan_leaves_no_zombie_while_a_model_job_runs() {
    let setup = Setup::new("model-job-reaps");
    setup.record("DONE", "built");
    let (orphan, seen) = (setup.root.join("orphan"), setup.root.join("seen"));
    let pre = format!(
        "/bin/sh -c 'sleep 0.2 & echo $! > {orphan}'; p=$(cat {orphan}); i=0; \
         while [ -e /proc/$p ] && [ $i -lt 600 ]; do i=$((i+1)); sleep 0.05; done; \
         if [ -e /proc/$p ]; then echo there; else echo gone; fi > {seen}",
        orphan = orphan.display(),
        seen = seen.display(),
    );
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(fs::read_to_string(&seen).unwrap().trim(), "gone");
}
