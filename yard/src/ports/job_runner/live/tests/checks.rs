//! Check jobs: their worktree, temp dir and environment, the sccache server
//! they may start, their timeouts, the repo's test patterns and `check_env`.

use super::*;

#[test]
fn the_check_runs_in_the_worktree_with_its_own_temp_dir_which_is_removed_after() {
    let setup = Setup::new("check");
    let mut config = setup.config();
    config.check = "pwd; echo \"$TMPDIR\"; test -d \"$TMPDIR\"".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";

    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = runner.result(&job).unwrap();
    let log = fs::read_to_string(&result.log).unwrap();
    let tmp = temp_dir(&setup.root.join("tmp"), key);
    let lines: Vec<&str> = without_unread_note(&log).lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(Path::new(lines[0]).ends_with("worktree"));
    assert_eq!(lines[1], tmp.display().to_string());
    assert!(!tmp.exists());
    assert_eq!(setup.runs(), 0);

    // An ended check is found by its key, and a new runner reads how it ended.
    let runner = setup.runner();
    assert_eq!(runner.find(key).unwrap(), Some(job.clone()));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
}

/// A check whose rustc wrapper is sccache starts the shared server first,
/// under the parent of every run's `TMPDIR`, so the server's temp dir is still
/// there once the run's own is removed.
#[test]
fn a_check_starts_sccache_with_a_temp_dir_that_outlives_the_run() {
    let setup = Setup::new("check-sccache");
    setup.rustc_wrapper("sccache");
    let mut config = setup.config();
    config.check = "echo \"$TMPDIR\"".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";

    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let tmp = setup.root.join("tmp");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(
        without_unread_note(&log).trim(),
        temp_dir(&tmp, key).display().to_string()
    );
    let started = fs::read_to_string(setup.root.join("sccache.log")).unwrap();
    let shown = tmp.display();
    assert_eq!(
        started,
        format!("--start-server {shown}\n--show-stats {shown}\n")
    );
    assert!(!temp_dir(&tmp, key).exists());
    assert!(tmp.is_dir());
}

/// No test that runs a live check reaches the machine's sccache: a test build
/// refuses to start a check whose sccache wrapper resolves outside the test
/// process's temp roots, however the check finds it (`RUSTC_WRAPPER` in its
/// environment, a cargo config, or a bare name on its `PATH`), and the check
/// fails to start with an error naming the wrapper, so the shared server never
/// starts. A stub of the test's own, under its root, still starts. This holds
/// in every test that runs a live check, so none of them run again here.
#[test]
fn no_live_check_test_starts_the_machines_sccache_server() {
    const MACHINES: &str = "/yard-test-machine/bin/sccache";
    let check = |setup: &Setup, check_env: &[String]| {
        let mut config = setup.config();
        config.check = "true".to_string();
        config.check_env = check_env.to_vec();
        let runner = LiveJobRunner::new(config);
        let key = "t-3-check-1-1";
        match runner.start(key, &setup.spec(JobKind::Check)) {
            Ok(job) => Ok(runner.wait(&job).unwrap()),
            Err(error) => Err(error.to_string()),
        }
    };
    let refused = |what: &str, ran: Result<JobState, String>| {
        let error = ran.expect_err(what);
        assert!(
            error.contains("machine's sccache server"),
            "{what}: {error}"
        );
        assert!(error.contains(MACHINES), "{what}: {error}");
    };

    let setup = Setup::new("no-test-sccache-env");
    refused(
        "RUSTC_WRAPPER",
        check(&setup, &[format!("RUSTC_WRAPPER={MACHINES}")]),
    );
    let setup = Setup::new("no-test-sccache-config");
    setup.cargo_config("worktree", "config.toml", MACHINES);
    refused("a cargo config", check(&setup, &[]));

    // A bare name resolves on the check's `PATH`: outside the temp roots it
    // is refused, in the test's own `bin` it is let through, and found
    // nowhere it starts nothing and is let through too.
    let setup = Setup::new("no-test-sccache-path");
    let path = |dirs: &[&Path]| Some(std::env::join_paths(dirs).unwrap());
    let cwd = setup.root.join("worktree");
    let sh = super::super::machine_sccache::refuse("sh", &cwd, path(&[Path::new("/bin")]).as_ref());
    assert!(sh.is_err(), "{sh:?}");
    setup.stub(&setup.bin("sccache"));
    let bin = setup.root.join("bin");
    let ours = super::super::machine_sccache::refuse("sccache", &cwd, path(&[&bin]).as_ref());
    assert!(ours.is_ok(), "{ours:?}");
    let nowhere = super::super::machine_sccache::refuse("sccache", &cwd, path(&[&cwd]).as_ref());
    assert!(nowhere.is_ok(), "{nowhere:?}");

    // A non-executable file ahead of the machine's wrapper is skipped by the
    // shell, so it does not make the lookup the test's.
    let dead = setup.root.join("dead");
    fs::create_dir_all(&dead).unwrap();
    fs::write(dead.join("sh"), "").unwrap();
    let skipped = super::super::machine_sccache::refuse(
        "sh",
        &cwd,
        path(&[&dead, Path::new("/bin")]).as_ref(),
    );
    assert!(skipped.is_err(), "{skipped:?}");
    // A symlink under the test's root to the machine's wrapper, and a path
    // that climbs out of the root, are the machine's.
    let link = setup.root.join("bin").join("sh");
    std::os::unix::fs::symlink(std::fs::canonicalize("/bin/sh").unwrap(), &link).unwrap();
    let linked = super::super::machine_sccache::refuse("sh", &cwd, path(&[&bin]).as_ref());
    assert!(linked.is_err(), "{linked:?}");
    let climbing = setup
        .root
        .join("..")
        .join("..")
        .join("..")
        .join("bin")
        .join("sh");
    let climbed =
        super::super::machine_sccache::refuse(&climbing.display().to_string(), &cwd, None);
    assert!(climbed.is_err(), "{climbed:?}");

    // The test's own stub, named the same ways, starts the server.
    let stub = setup.bin("sccache").display().to_string();
    assert_eq!(
        check(&setup, &[format!("RUSTC_WRAPPER={stub}")]),
        Ok(JobState::Succeeded)
    );
    let started = fs::read_to_string(setup.root.join("sccache.log")).unwrap();
    assert!(started.starts_with("--start-server "), "{started}");
}

/// The nearest cargo config decides: a worktree naming another wrapper starts
/// no sccache server.
#[test]
fn a_check_whose_rustc_wrapper_is_not_sccache_starts_no_server() {
    let setup = Setup::new("check-no-sccache");
    setup.rustc_wrapper("ccache");
    let runner = setup.runner();
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(!setup.root.join("sccache.log").exists());
}

/// The check's shell may `cd` before it runs cargo, so a `.cargo` below the
/// worktree root counts too.
#[test]
fn a_check_that_changes_directory_to_an_sccache_config_starts_the_server() {
    let setup = Setup::new("check-sccache-subdir");
    setup.cargo_config("worktree/yard", "config.toml", "sccache");
    setup.stub(&setup.bin("sccache"));
    let started = setup.check_log("cd yard && true").unwrap();
    assert!(started.starts_with("--start-server "));
}

/// Cargo reads `.cargo/config` and ignores `config.toml` beside it.
#[test]
fn a_check_follows_the_cargo_config_file_cargo_reads() {
    let setup = Setup::new("check-sccache-config-file");
    setup.cargo_config("worktree", "config", "sccache");
    setup.cargo_config("worktree", "config.toml", "");
    setup.stub(&setup.bin("sccache"));
    assert!(setup.check_log("true").is_some());

    let setup = Setup::new("check-sccache-config-toml-ignored");
    setup.cargo_config("worktree", "config", "");
    setup.cargo_config("worktree", "config.toml", "sccache");
    setup.stub(&setup.bin("sccache"));
    assert!(setup.check_log("true").is_none());
}

/// A relative wrapper path in a config file is relative to the directory above
/// that config's `.cargo`, not to the check's directory.
#[test]
fn a_check_resolves_a_relative_wrapper_against_its_config() {
    let setup = Setup::new("check-sccache-relative");
    setup.cargo_config(".", "config.toml", "tools/sccache");
    setup.stub(&setup.root.join("tools/sccache"));
    let started = setup.check_log("true").unwrap();
    assert!(started.starts_with("--start-server "));
}

#[test]
fn a_failing_check_fails() {
    let setup = Setup::new("check-fails");
    let mut config = setup.config();
    config.check = "echo broken; exit 3".to_string();
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let exit = fs::read_to_string(setup.root.join("state/t-3-check-1-1/exit")).unwrap();
    assert_eq!(exit, "exit 3");
}

#[test]
fn a_check_that_outlasts_its_timeout_is_killed_and_fails() {
    let setup = Setup::new("check-timeout");
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    config.check_timeout = Duration::from_millis(200);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();

    // A short wait while the check runs says it still runs.
    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(10)).unwrap(),
        None
    );
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "timeout");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("yard: the check timed out after 0.2 s"));
    assert!(!temp_dir(&setup.root.join("tmp"), key).exists());
}

/// A check's failed tests are read with the repo's `failed_test_pattern`.
#[test]
fn a_check_reads_its_failed_tests_with_the_repos_pattern() {
    let setup = Setup::new("failed-pattern");
    let runner = LiveJobRunner::new(LiveConfig {
        failed_test_pattern: Some(TestPatterns::One(
            r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$".to_string(),
        )),
        ..setup.config()
    });
    let dir = setup.root.join("state").join("t-3-check-1-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("stdout"),
        "        PASS [   0.003s] widgets store::a\n        FAIL [   0.004s] widgets store::b\n",
    )
    .unwrap();
    let (failed, running) = runner.check_named("t-3-check-1-1").unwrap();
    assert_eq!(failed, ["store::b"]);
    assert!(running.is_empty());
}

/// A check killed at its timeout names the tests still running then, read
/// with the repo's `running_test_pattern`; one that ended on its own names
/// none, whatever its log says.
#[test]
fn a_timed_out_check_reads_its_running_tests_with_the_repos_pattern() {
    let setup = Setup::new("running-pattern");
    let runner = LiveJobRunner::new(LiveConfig {
        running_test_pattern: Some(r"^SLOW (\S+)$".to_string()),
        test_report: None,
        ..setup.config()
    });
    let dir = setup.root.join("state").join("t-3-check-1-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("stdout"),
        "test store::a ... FAILED\nSLOW store::b\ntest store::c has been running for over 60 seconds\n",
    )
    .unwrap();
    fs::write(dir.join("exit"), "exit 101").unwrap();
    let (_, running) = runner.check_named("t-3-check-1-1").unwrap();
    assert!(running.is_empty());
    fs::write(dir.join("exit"), "timeout").unwrap();
    let (failed, running) = runner.check_named("t-3-check-1-1").unwrap();
    assert_eq!(failed, ["store::a"]);
    assert_eq!(running, ["store::b"]);
}

/// A check names the checkout it runs in as its worktree, for the form check
/// of a `yard job end` it runs.
#[test]
fn the_check_is_told_its_worktree() {
    let setup = Setup::new("check-worktree");
    let mut config = setup.config();
    config.check = "pwd; echo \"$YARD_WORKTREE\"".to_string();
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let lines: Vec<&str> = without_unread_note(&log).lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert!(Path::new(lines[1]).ends_with("worktree"), "{log}");
    // `/tmp` is a link on macOS: compare the directories, not the spellings.
    assert_eq!(
        fs::canonicalize(lines[0]).unwrap(),
        fs::canonicalize(lines[1]).unwrap(),
        "{log}"
    );
}

/// The same as `the_check_is_told_its_worktree`, with the root behind a link
/// as `/tmp` is on macOS.
#[test]
fn the_check_worktree_compares_equal_behind_a_link() {
    let base = crate::testing::temp_path("live-link-base");
    let _ = fs::remove_dir_all(&base);
    crate::testing::remove_at_exit(&base);
    fs::create_dir_all(base.join("real")).unwrap();
    std::os::unix::fs::symlink(base.join("real"), base.join("link")).unwrap();
    let setup = Setup::at(base.join("link/root"));
    let mut config = setup.config();
    config.check = "pwd; echo \"$YARD_WORKTREE\"".to_string();
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let lines: Vec<&str> = without_unread_note(&log).lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert_eq!(lines[0], lines[1], "{log}");
}

/// The check gets an explicit environment: the built-in names, the names in
/// config, and its own `TMPDIR`. A variable of this process that is on
/// neither list, such as the ones cargo sets for tests, is not passed.
#[test]
fn the_check_does_not_inherit_the_runners_environment() {
    let setup = Setup::new("check-env");
    let mut config = setup.config();
    config.check = "env".to_string();
    config.check_env = vec!["CARGO_PKG_NAME".to_string()];
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let names: Vec<&str> = log
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|l| l.0)
        .collect();
    // hermetic: cargo sets it for every test process; the check must not see it.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert!(!names.contains(&"CARGO_MANIFEST_DIR"), "{names:?}");
    assert!(names.contains(&"CARGO_PKG_NAME"), "{names:?}");
    assert!(names.contains(&"TMPDIR"), "{names:?}");
    assert!(names.contains(&"PATH"), "{names:?}");
    let listed = ["PATH", "HOME", "USER", "LANG", "CARGO_HOME", "RUSTUP_HOME"];
    // What every git process yard starts gets (identities.md, ticket 7).
    let git = [
        "GIT_CONFIG_NOSYSTEM",
        "GIT_CONFIG_GLOBAL",
        "GIT_ALLOW_PROTOCOL",
    ];
    let shell = [
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
        "CARGO_PKG_NAME",
        "TMPDIR",
        "YARD_WORKTREE",
        "YARD_CHECK_ID",
    ];
    for name in names {
        assert!(
            listed.contains(&name) || shell.contains(&name) || git.contains(&name),
            "{name}"
        );
    }
}

/// A check runs with a cleared environment, yet git in the lane's worktree
/// still reaches `yard credential` with the client config.
#[test]
fn a_check_reaches_the_credential_helper_with_its_config() {
    let setup = Setup::new("check-credential");
    let lane = setup.repo();
    let config = setup.root.join("yard.toml");
    let mut git = LiveGit::new(setup.root.join("clones"), setup.root.join("worktrees"));
    git.credential_config = Some(config.clone());
    crate::ports::git::Git::worktree(&git, "example/widgets", TicketId(3)).unwrap();
    // A `yard` that answers only when given a config, as the real one does.
    // It is the running yard here, so it hands `supervise` to the real one.
    let yard = setup.bin("yard");
    fs::write(
        &yard,
        format!(
            "#!/bin/sh\n[ \"$1\" = supervise ] && exec {} \"$@\"\n",
            crate::testing::yard_binary().display()
        ) + "cat >/dev/null\n[ \"$1\" = --config ] || { echo 'no config' >&2; exit 2; }\n\
         echo \"config=$2\" >&2\nprintf 'username=x-access-token\\npassword=tok\\n'\n",
    )
    .unwrap();
    fs::set_permissions(&yard, fs::Permissions::from_mode(0o755)).unwrap();

    let mut live = setup.config();
    // The `yard` the runner puts first on a check's PATH is this one.
    live.yard = yard.clone();
    live.check = "printf 'protocol=https\\nhost=github.com\\npath=example/widgets.git\\n\\n' \
                  | GIT_TERMINAL_PROMPT=0 git credential fill"
        .to_string();
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert!(log.contains("password=tok"), "{log}");
    assert!(
        log.contains(&format!("config={}", config.display())),
        "{log}"
    );
}

/// Finding 4: a check that leaves its temp dir unreadable (mode 000), the
/// dir itself and one inside it, still has it removed and still passes.
#[test]
fn a_temp_dir_the_check_locked_is_still_removed() {
    let setup = Setup::new("check-tmp-locked");
    let mut config = setup.config();
    config.check = "mkdir -p \"$TMPDIR/sub\" && : > \"$TMPDIR/sub/file\" \
        && chmod 000 \"$TMPDIR/sub\" \"$TMPDIR\""
        .to_string();
    let key = "t-3-check-1-1";
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(!temp_dir(&setup.root.join("tmp"), key).exists());
}

/// Runs `unlock <path>` when dropped, so a panic or an early error cannot
/// leave a locked dir behind. Ignores the command's own failure: the dir may
/// never have been locked.
struct Unlock {
    command: [&'static str; 2],
    path: PathBuf,
}

impl Drop for Unlock {
    fn drop(&mut self) {
        let _ = crate::testing::command(self.command[0])
            .arg(self.command[1])
            .arg(&self.path)
            .status();
    }
}

/// The guard unlocks on a panic, which is how a failed `wait` unwinds.
#[test]
fn a_locked_dir_is_unlocked_when_the_test_panics() {
    let setup = Setup::new("unlock-guard");
    let dir = setup.root.join("locked");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let guard = Unlock {
        command: ["chmod", "755"],
        path: dir.clone(),
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = guard;
        panic!("wait failed");
    }));
    assert!(result.is_err());
    let mode = fs::metadata(&dir).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
}

/// Finding 4: when the temp dir still cannot be removed, here because the
/// check locked the dir that holds it, the job fails and says why.
///
/// macOS's immutable flag stops root too. Elsewhere the lock is mode 555,
/// which root ignores, so as root the test skips.
#[test]
fn a_temp_dir_that_cannot_be_removed_fails_the_check() {
    let (lock, unlock) = if cfg!(target_os = "macos") {
        ("chflags uchg \"$TMPDIR/..\"", ["chflags", "nouchg"])
    } else {
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            eprintln!(
                "skipped: root removes a dir under mode 555, and this platform has no lock that stops root"
            );
            return;
        }
        ("chmod 555 \"$TMPDIR/..\"", ["chmod", "755"])
    };
    let setup = Setup::new("check-tmp-stuck");
    let mut config = setup.config();
    config.check = lock.to_string();
    let key = "t-3-check-1-1";
    let tmp_root = setup.root.join("tmp");
    // Held until the end: unlocks even if `start` or `wait` fails.
    let guard = Unlock {
        command: unlock,
        path: tmp_root.clone(),
    };
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    let state = runner.wait(&job).unwrap();
    drop(guard);
    assert_eq!(state, JobState::Failed);
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "cleanup");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let tmp = temp_dir(&tmp_root, key);
    assert!(
        log.contains(&format!("yard: could not remove {}: ", tmp.display())),
        "{log}"
    );
}

/// repos.md section 5: a host's `check_env` entry `NAME=value` sets the
/// variable, and as it comes after the repo's it wins; a bare name passes
/// on the worker's own.
#[test]
fn a_check_env_assignment_sets_the_variable_and_a_later_one_overrides_it() {
    let entries = [
        "CARGO_BUILD_JOBS=8",
        "YARD_TEST_UNSET_BY_NO_ONE",
        "PATH",
        "CARGO_BUILD_JOBS=2",
    ];
    let path = OsString::from("/pinned");
    let values = super::super::check_env_values(entries.into_iter(), &path);
    assert_eq!(
        values,
        [
            ("PATH", OsString::from("/pinned")),
            ("CARGO_BUILD_JOBS", OsString::from("2"))
        ]
    );
}

/// settings.md: `PATH` is `[jobs] path` alone; a `PATH=...` entry does not move it.
#[test]
fn a_check_env_path_assignment_does_not_override_the_jobs_path() {
    let path = OsString::from("/pinned");
    let values = super::super::check_env_values(["PATH", "PATH=/other/bin"].into_iter(), &path);
    assert_eq!(values, [("PATH", OsString::from("/pinned"))]);
}

/// repos.md section 5: with a build cap the check gets `RUST_TEST_THREADS`
/// and `CARGO_BUILD_JOBS` of the cores over it, rounded down and at least 1;
/// with none, neither. A `check_env` entry naming one, an inherit entry
/// included, keeps it from being set.
#[test]
fn a_check_gets_its_share_of_the_cores_unless_check_env_names_it() {
    let order = |builds: Option<u32>, check_env: &[&str]| CheckOrder {
        first: None,
        builds,
        check: "true".to_string(),
        check_tests: None,
        base_branch: "main".to_string(),
        check_timeout_ms: 1,
        check_env: check_env.iter().map(|entry| entry.to_string()).collect(),
        base_timeout_ms: None,
        failed_test_pattern: None,
        passed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        cache_max_gb: None,
        build_threads: None,
        split: None,
        phase: None,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let share =
        |builds, check_env, cores| super::super::build_share(&order(builds, check_env), cores);
    let both = |n: &str| {
        [
            ("RUST_TEST_THREADS", n.to_string()),
            ("CARGO_BUILD_JOBS", n.to_string()),
        ]
    };
    assert_eq!(share(Some(5), &[], 24), both("4"));
    assert_eq!(share(Some(48), &[], 24), both("1"));
    assert!(share(None, &[], 24).is_empty());
    assert!(share(Some(0), &[], 24).is_empty());
    assert_eq!(
        share(Some(2), &["CI", "CARGO_BUILD_JOBS=12"], 24),
        [("RUST_TEST_THREADS", "12".to_string())]
    );
    assert_eq!(
        share(Some(2), &["RUST_TEST_THREADS"], 24),
        [("CARGO_BUILD_JOBS", "12".to_string())]
    );
}

/// A check started with a build cap runs with both variables in its
/// environment, and a `check_env` value wins over the computed one.
#[test]
fn a_started_check_runs_with_its_share_and_a_check_env_value_wins() {
    let setup = Setup::new("check-share");
    let mut config = setup.config();
    config.check = "env".to_string();
    config.check_env = vec!["CARGO_BUILD_JOBS=3".to_string()];
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        builds: Some(1),
        ..setup.spec(JobKind::Check)
    };
    assert_eq!(
        runner.prepare(&spec).unwrap().check.unwrap().builds,
        Some(1)
    );
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);

    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let cores = std::thread::available_parallelism().unwrap().get();
    let threads = format!("RUST_TEST_THREADS={cores}");
    assert!(log.lines().any(|l| l == threads), "{log}");
    assert!(log.lines().any(|l| l == "CARGO_BUILD_JOBS=3"), "{log}");
}

/// On an in-process host the runner's config carries no cap: a failed
/// check's base rerun takes the cap its order recorded, so it runs with the
/// same share as the check did.
#[test]
fn a_base_rerun_gets_the_share_its_checks_order_recorded() {
    let setup = Setup::new("base-share");
    let lane = setup.repo();
    let seen = setup.root.join("base-env");
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        &format!(
            "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then env > {}; fi\n\
             echo 'test widgets::a ... FAILED'\n\
             exit 101\n",
            p(&seen)
        ),
    );
    config.check_tests = Some(config.check.clone());
    assert_eq!(config.builds, None);
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        builds: Some(1),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);

    let env = fs::read_to_string(&seen).unwrap();
    let cores = std::thread::available_parallelism().unwrap().get();
    assert!(
        env.lines()
            .any(|l| l == format!("RUST_TEST_THREADS={cores}")),
        "{env}"
    );
    assert!(
        env.lines()
            .any(|l| l == format!("CARGO_BUILD_JOBS={cores}")),
        "{env}"
    );
}

#[test]
fn a_check_with_a_command_runs_it_under_the_checks_settings_with_no_base_run() {
    let setup = Setup::new("merge-check-order");
    let mut config = setup.config();
    config.check = "cargo test".to_string();
    config.check_tests = Some("cargo test --".to_string());
    config.check_env = vec!["CARGO_TARGET_DIR".to_string()];
    let runner = LiveJobRunner::new(config);
    let plain = runner.prepare(&setup.spec(JobKind::Check)).unwrap();
    let spec = JobSpec {
        models: None,
        command: Some(crate::ports::job_runner::CheckCommand::new(
            "scripts/merge-check.sh",
        )),
        ..setup.spec(JobKind::Check)
    };

    let order = runner.prepare(&spec).unwrap();

    let check = order.check.unwrap();
    let plain = plain.check.unwrap();
    assert_eq!(check.check, "scripts/merge-check.sh");
    assert_eq!(check.check_tests, None);
    assert_eq!(check.check_timeout_ms, plain.check_timeout_ms);
    assert_eq!(check.check_env, plain.check_env);
    assert_eq!(plain.check, "cargo test");
}

/// Tests open Unix sockets under a check's `TMPDIR`, and a socket path holds
/// at most 103 bytes on macOS, 107 on Linux: the temp dir's name is short,
/// whatever the job's key (t-1442).
#[test]
fn a_checks_temp_dir_is_at_most_12_bytes_below_check_tmp() {
    let setup = Setup::new("check-tmp-short");
    let mut config = setup.config();
    config.check = "echo \"$TMPDIR\"".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-1434-check-1797972435443-28113";

    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let below = below_check_tmp(&log, &setup.root.join("tmp"));
    assert!(below.as_os_str().len() <= 12, "{}", below.display());
}

/// The part below `tmp` of the one path a check printed, read from its `log`.
fn below_check_tmp<'a>(log: &'a str, tmp: &Path) -> &'a Path {
    Path::new(without_unread_note(log).trim())
        .strip_prefix(tmp)
        .unwrap()
}

/// The note the supervisor appends off Linux for an unrelated orphan it could
/// not read.
const NOTE: &str = "yard: could not tell whether processes [35823] belong to the check: they began while it ran and their environment is hidden";

/// The note is no part of the path a check printed. The log is made here: a
/// live check can get a real note of its own at any time.
#[test]
fn a_checks_temp_dir_is_read_without_the_unread_orphans_note() {
    let tmp = Path::new("/check/tmp");
    for log in [
        "/check/tmp/c-1\n".to_string(),
        format!("/check/tmp/c-1\n\n{NOTE}\n"),
    ] {
        assert_eq!(below_check_tmp(&log, tmp), Path::new("c-1"), "{log:?}");
    }
}

/// The note a check's log ends with off Linux for an unrelated orphan it could
/// not read is taken off with its blank line; any other text is kept, the
/// note for processes the check started that still run and any extra line. Of
/// two notes only the last, the supervisor's own, is taken off: one before it
/// is text the check printed.
#[test]
fn the_unread_orphans_note_is_taken_off_a_check_log_and_nothing_else() {
    let lines = "one\ntwo\nthree\n";
    assert_eq!(without_unread_note(&format!("{lines}\n{NOTE}\n")), lines);
    let two = NOTE.replace("[35823]", "[1, 22]");
    assert_eq!(without_unread_note(&format!("{lines}\n{two}\n")), lines);
    assert_eq!(without_unread_note(&format!("\n{NOTE}\n")), "");
    let printed = format!("{lines}\n{NOTE}\n");
    assert_eq!(without_unread_note(&format!("{printed}\n{two}\n")), printed);
    let running = "yard: processes [7] the check started still run";
    let both = format!("processes [7] the check started still run; {}", &NOTE[6..]);
    for log in [
        format!("{lines}\n{running}\n"),
        format!("{lines}\nyard: {both}\n"),
        format!("{lines}\n{NOTE}\nextra\n"),
        format!("{lines}\n{NOTE}\n{running}\n"),
        format!("{lines}\nyard: could not tell whether processes [x] belong to the check\n"),
        String::new(),
    ] {
        assert_eq!(without_unread_note(&log), log, "{log:?}");
    }
}
