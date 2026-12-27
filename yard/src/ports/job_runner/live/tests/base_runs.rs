//! A failed check's base run: its tests on the base tip, its timeouts, and
//! stopping it.

use super::*;

#[test]
fn a_base_run_is_killed_at_the_base_timeout_and_names_nothing_failing_there() {
    let setup = Setup::new("check-base-timeout");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.base_timeout = Duration::from_secs(1);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "timeout");
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: true,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!base.join("checkout").exists());
}

#[test]
fn a_base_run_gets_the_base_timeout_not_the_check_timeout() {
    let setup = Setup::new("check-base-longer");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 3; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_timeout = Duration::from_secs(1);
    config.base_timeout = Duration::from_secs(30);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
}

/// A check launched from an order runs under the order's timeouts, not the
/// runner's own: the runner here is built the way a worker builds it, from
/// the order's check settings.
fn run_check_under_order_timeouts(
    name: &str,
    script: &str,
    check_timeout_ms: u64,
    base_timeout_ms: u64,
) -> (Setup, String, JobOutput) {
    let setup = Setup::new(name);
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script("check.sh", script);
    config.check_tests = Some(config.check.clone());
    let spec = JobSpec {
        models: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let mut order = LiveJobRunner::new(config.clone()).prepare(&spec).unwrap();
    let check = order.check.as_mut().unwrap();
    check.check_timeout_ms = check_timeout_ms;
    check.base_timeout_ms = Some(base_timeout_ms);
    let runner = LiveJobRunner::new(config.with_check(order.check.as_ref().unwrap()));
    let key = "t-3-check-1-1";
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let output = runner.result(&job).unwrap().output;
    (setup, key.to_string(), output)
}

#[test]
fn a_check_launched_from_an_order_is_killed_at_the_orders_check_timeout() {
    let (setup, key, output) =
        run_check_under_order_timeouts("order-check-timeout", "sleep 30 & wait\n", 1_000, 30_000);
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "timeout");
    assert!(matches!(output, JobOutput::Check { .. }));
}

#[test]
fn a_base_run_from_an_order_is_killed_at_the_orders_base_timeout() {
    let (setup, key, output) = run_check_under_order_timeouts(
        "order-base-timeout",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
        30_000,
        1_000,
    );
    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "timeout");
    assert_eq!(
        output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: true,
            token_lost: false,
            test_report: None,
        }
    );
}

#[test]
fn stopping_a_check_during_its_base_run_stops_that_run_and_removes_its_worktree() {
    let setup = Setup::new("check-base-stop");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    // The check fails and its base run starts, and runs on.
    let base = setup.root.join(format!("state/{key}-base"));
    wait_until("the base run to start", || {
        assert_eq!(
            runner.wait_for(&job, Duration::from_millis(20)).unwrap(),
            None
        );
        base.join("lock").exists()
    });

    runner.stop(key).unwrap();
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "stopped");
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
}

#[test]
fn a_check_with_a_separator_in_an_earlier_command_reruns_its_failing_tests_on_the_base() {
    let setup = Setup::new("check-base-chained");
    let lane = setup.repo();
    let tip = setup.advance_main();
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let mut config = setup.config();
    let script = setup.script(
        "check.sh",
        "echo \"args: $*\"\n\
         if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then\n\
         echo \"base at $(git rev-parse HEAD)\"\n\
         fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    // An earlier command with its own `--`, as `cargo fmt -- --check && cargo test`.
    config.check = format!("echo 'fmt -- --check' && {script} -- --nocapture");
    config.check_tests = Some(format!("{script} -- --exact"));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    // The base run gets the names after check_tests' own arguments, on the tip.
    let base = setup.root.join(format!("state/{key}-base"));
    let log = fs::read_to_string(base.join("stdout")).unwrap();
    assert!(log.contains("args: -- --exact widgets::a"), "{log}");
    assert!(log.contains(&format!("base at {tip}")), "{log}");
}

#[test]
fn a_failed_check_with_no_check_tests_makes_no_base_run_and_names_none_failing_there() {
    let setup = Setup::new("check-no-tests");
    let lane = setup.repo();
    let mut config = setup.config();
    let script = setup.script("check.sh", "echo 'test widgets::a ... FAILED'\nexit 101\n");
    config.check = format!("echo 'fmt -- --check' && {script} -- --nocapture");
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
}

/// A restart after `check_tests` was unset finds a base run the old config
/// started. It is stopped and its checkout removed, not left running.
#[test]
fn a_base_run_left_running_when_check_tests_is_unset_is_stopped_on_wait() {
    let setup = Setup::new("check-base-unset");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config.clone());
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    let base = setup.root.join(format!("state/{key}-base"));
    wait_until("the base run to start", || {
        assert_eq!(
            runner.wait_for(&job, Duration::from_millis(20)).unwrap(),
            None
        );
        base.join("lock").exists()
    });

    // The restarted runner has `check_tests` unset.
    config.check_tests = None;
    let restarted = LiveJobRunner::new(config);
    assert_eq!(
        restarted.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "stopped");
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
}

/// A check killed at its timeout runs its failed tests and the ones still
/// running at the kill on the base (contracts.md): a pass there leaves both
/// the branch's.
#[test]
fn a_timed_out_check_runs_its_failed_and_still_running_tests_on_the_base() {
    let setup = Setup::new("check-timeout-base");
    let lane = setup.repo();
    let mut config = setup.config();
    let names = setup.root.join("base-names");
    config.check = setup.script(
        "check.sh",
        &format!(
            "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then echo \"$@\" > {}; exit 0; fi\n\
             echo 'test widgets::a ... FAILED'\n\
             echo 'test widgets::b has been running for over 60 seconds'\n\
             sleep 30 & wait\n",
            names.display()
        ),
    );
    config.check_timeout = Duration::from_secs(1);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let exit = setup.root.join(format!("state/{key}/exit"));
    assert_eq!(fs::read_to_string(exit).unwrap(), "timeout");
    assert_eq!(
        fs::read_to_string(&names).unwrap().trim(),
        "widgets::a widgets::b"
    );
    assert!(!setup.root.join(format!("state/{key}-rerun")).exists());
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "timeout".to_string(),
            flaky: Vec::new(),
            running: vec!["widgets::b".to_string()],
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
}

/// The state a finished check and its base run left under `key`: each log
/// and exit, as the supervisors wrote them. `result` reads these alone, so
/// the classification needs no clock.
fn ended_check(setup: &Setup, key: &str, check: (&str, &str), base: (&str, &str)) {
    for (dir, (log, exit)) in [(key.to_string(), check), (format!("{key}-base"), base)] {
        let dir = setup.root.join("state").join(dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("kind"), "check").unwrap();
        let order = r#"{"kind":"check","worktree":"/","findings":[]}"#;
        fs::write(dir.join("order.json"), order).unwrap();
        fs::write(dir.join("stdout"), log).unwrap();
        fs::write(dir.join("exit"), exit).unwrap();
    }
}

fn result_of_ended_check(setup: &Setup, key: &str) -> JobOutput {
    let mut config = setup.config();
    config.check_tests = Some("true".to_string());
    LiveJobRunner::new(config)
        .result(&JobHandle(key.to_string()))
        .unwrap()
        .output
}

/// A base run killed at its own timeout fails the tests it names as still
/// running there: they are the tests failing on main.
#[test]
fn a_base_run_killed_at_its_timeout_fails_the_tests_still_running_there() {
    let setup = Setup::new("check-timeout-base-hangs");
    let key = "t-3-check-1-1";
    ended_check(
        &setup,
        key,
        ("", "timeout"),
        (
            "test widgets::b has been running for over 60 seconds\n",
            "timeout",
        ),
    );
    assert_eq!(
        result_of_ended_check(&setup, key),
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: vec!["widgets::b".to_string()],
            exit: "timeout".to_string(),
            running: Vec::new(),
            base_timed_out: true,
            token_lost: false,
            flaky: Vec::new(),
            test_report: None,
        }
    );
}

/// The tests a base run killed at its timeout names are the base's whether
/// or not the branch's log named them: one the branch's log lacks is kept.
#[test]
fn a_base_run_killed_at_its_timeout_keeps_the_tests_it_names_the_branch_did_not() {
    let setup = Setup::new("check-timeout-base-other");
    let key = "t-3-check-1-1";
    ended_check(
        &setup,
        key,
        (
            "test widgets::a ... FAILED\n\
             test widgets::b has been running for over 60 seconds\n",
            "timeout",
        ),
        (
            "test widgets::a ... FAILED\n\
             test widgets::c has been running for over 60 seconds\n",
            "timeout",
        ),
    );
    assert_eq!(
        result_of_ended_check(&setup, key),
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string(), "widgets::c".to_string()],
            exit: "timeout".to_string(),
            running: vec!["widgets::b".to_string()],
            base_timed_out: true,
            token_lost: false,
            flaky: Vec::new(),
            test_report: None,
        }
    );
}

/// A test that warned it had run over 60 seconds and then finished is not
/// still running at the kill.
#[test]
fn a_test_that_warned_and_then_finished_is_not_listed_as_running() {
    let setup = Setup::new("check-timeout-finished");
    let key = "t-3-check-1-1";
    ended_check(
        &setup,
        key,
        (
            "test widgets::a has been running for over 60 seconds\n\
             test widgets::b has been running for over 60 seconds\n\
             test widgets::a ... ok\n",
            "timeout",
        ),
        ("", "exit 0"),
    );
    let JobOutput::Check { running, .. } = result_of_ended_check(&setup, key) else {
        panic!("expected a check");
    };
    assert_eq!(running, ["widgets::b"]);
}

/// The base run's start waits on the clone lock, which the test holds. The
/// call that finds the failure returns at once, and the start finishes on
/// the next call after the lock is released.
#[test]
fn a_base_run_that_waits_on_the_clone_lock_does_not_hold_the_wait_past_its_timeout() {
    let setup = Setup::new("check-base-lease");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script("check.sh", "echo 'test widgets::a ... FAILED'\nexit 101\n");
    config.check_tests = Some(config.check.clone());
    let reader = LiveJobRunner::new(config.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    let exit = setup.root.join(format!("state/{key}/exit"));
    wait_for_file(&exit);

    // The clone lock `lock_clone` takes: `.yard-locks` under the clones root.
    let lock_path = setup.root.join("clones/.yard-locks/example/widgets");
    fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    let held = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    held.lock().unwrap();

    // The first call runs on its own thread, so a call that blocks fails the
    // test rather than hanging it.
    let (answers, first) = mpsc::channel();
    let (done_tx, last) = mpsc::channel();
    let waiter = thread::spawn(move || {
        answers.send(runner.wait_for(&job, Duration::ZERO)).unwrap();
        done_tx.send(runner.wait(&job)).unwrap();
    });
    let first = first.recv_timeout(wait::bound());
    drop(held);
    assert_eq!(
        first
            .expect("the wait blocked on the base's clone lock")
            .unwrap(),
        None
    );
    assert_eq!(
        last.recv_timeout(wait::bound())
            .expect("the base run never ended")
            .unwrap(),
        JobState::Failed
    );
    waiter.join().unwrap();

    assert_eq!(
        reader.result(&JobHandle(key.to_string())).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
}

/// A stop that comes before a base run's start claims the run: the start
/// that follows leaves no checkout and runs nothing.
#[test]
fn a_base_run_started_after_its_check_was_stopped_never_runs() {
    let setup = Setup::new("check-base-stop-first");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    runner.start(key, &spec).unwrap();

    runner.stop(key).unwrap();
    runner
        .start_base(key, &base_key(key), &["widgets::a".to_string()])
        .unwrap();

    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("lock")).unwrap(), STOPPED);
    assert!(!base.join("stdout").exists());
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
}

/// A failed scan names no test, and is still run again on the base, on a
/// branch behind it too, so the result says whether main fails it (t-1531).
#[test]
fn a_failed_scan_runs_on_the_base_and_names_whether_it_fails_there() {
    for (name, on_base) in [("scan-main-fails", true), ("scan-branch-only", false)] {
        let setup = Setup::new(name);
        let lane = setup.repo();
        let mut config = setup.config();
        let guard = match on_base {
            true => "",
            false => "[ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ] && exit 0\n",
        };
        config.check = setup.script(
            "check.sh",
            &format!("{guard}echo 'repo-checks.sh: failed: scan:hermetic'\nexit 1\n"),
        );
        config.check_tests = Some(config.check.clone());
        let runner = LiveJobRunner::new(config);
        let key = "t-3-check-1-1";
        let spec = JobSpec {
            models: None,
            head: None,
            token: None,
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let job = runner.start(key, &spec).unwrap();
        assert_eq!(
            runner.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Failed)
        );
        let JobOutput::Check {
            failed,
            failed_on_base,
            ..
        } = runner.result(&job).unwrap().output
        else {
            panic!("a check's output");
        };
        assert_eq!(failed, ["scan:hermetic"], "{name}");
        assert_eq!(failed_on_base.len(), usize::from(on_base), "{name}");
    }
}

/// A base older than the `failed: scan:<name>` lines still says it fails the
/// scan: its own scan scripts run, under the branch's `check-tests.sh`, which
/// names each failure (t-1531).
#[test]
fn a_base_whose_scan_scripts_print_no_scan_name_still_fails_the_scan() {
    let setup = Setup::new("scan-old-base");
    let lane = setup.repo();
    let clone = setup.root.join("clones/example/widgets");
    let write = |root: &Path, path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write(
        &clone,
        "yard/scripts/repo-checks.sh",
        "echo 'repo-checks.sh: hermetic: FAILED (exit 1), 0.10 s'\n\
         echo 'repo-checks.sh: failed: hermetic'\nexit 1\n",
    );
    write(
        &clone,
        "yard/console/contract.sh",
        "echo 'contract.sh: a.json: missing b'\nexit 1\n",
    );
    run_git(&clone, &["add", "yard"]);
    setup.advance_main();
    write(
        &lane,
        "yard/scripts/check-tests.sh",
        include_str!("../../../../../scripts/check-tests.sh"),
    );
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo 'repo-checks.sh: failed: scan:hermetic'\n\
         echo 'contract.sh: failed: scan:contract'\nexit 1\n",
    );
    config.check_tests = Some("bash yard/scripts/check-tests.sh".to_string());
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed_on_base, .. } = runner.result(&job).unwrap().output else {
        panic!("a check's output");
    };
    assert_eq!(failed_on_base, ["scan:hermetic", "scan:contract"]);
}
