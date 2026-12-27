//! A failed check reruns its failing tests: a test that passes its rerun is
//! named flaky.

use super::*;

#[test]
fn a_failed_scan_is_not_cleared_by_a_test_only_rerun() {
    let setup = Setup::new("check-scan-and-flake");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo 'repo-checks.sh: failed: scan:hermetic'\necho 'test widgets::a ... FAILED'\nexit 1\n",
    );
    config.check_tests = Some(setup.script(
        "check-tests.sh",
        "echo \"args: $*\"\necho 'test widgets::a ... ok'\nexit 0\n",
    ));
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let key = "t-3-check-1-1";
    let job = runner.start(key, &spec).unwrap();
    let state = runner.wait_for(&job, MINUTE).unwrap();
    let result = runner.result(&job).unwrap();
    let log = rerun_log(&setup, key);
    assert_eq!(
        state,
        Some(JobState::Failed),
        "a test-only rerun must not clear a failed scan; rerun={log}; output={:?}",
        result.output
    );
}

#[test]
fn a_failed_check_reruns_its_failing_tests_on_the_base_tip_and_names_those_failing_there() {
    let setup = Setup::new("check-base");
    let lane = setup.repo();
    let tip = setup.advance_main();
    // The branch holds main's head: only then is the base run made.
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo \"args: $*\"\n\
         if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then\n\
         echo \"base at $(git rev-parse HEAD)\"\n\
         echo 'test widgets::b ... FAILED'\n\
         else\n\
         echo 'test widgets::a ... FAILED'\n\
         echo 'test widgets::b ... FAILED'\n\
         fi\n\
         exit 101\n",
    );
    config.check_tests = Some(format!("{} -- --exact", config.check));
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
    // From its launch until the wait that starts its base run ends, the
    // check says on disk that its tools are still wanted.
    let wait_file = setup.root.join(format!("state/{key}")).join(BASE_WAIT);
    assert!(wait_file.exists());
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert!(!wait_file.exists(), "the wait ended and its file is left");
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string(), "widgets::b".to_string()],
            failed_on_base: vec!["widgets::b".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );

    // The base run took the tests as `--exact` names, on origin/main's tip.
    let base = setup.root.join(format!("state/{key}-base"));
    let log = fs::read_to_string(base.join("stdout")).unwrap();
    assert!(
        log.contains("args: -- --exact widgets::a widgets::b"),
        "{log}"
    );
    assert!(log.contains(&format!("base at {tip}")), "{log}");
    // Its worktree is gone, and so is its entry in the clone.
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    let worktrees = run_git(&clone, &["worktree", "list"]);
    assert!(!worktrees.contains("checkout"), "{worktrees}");
}

#[test]
fn a_failed_test_that_passes_its_rerun_passes_the_check_and_is_named_flaky() {
    let setup = Setup::new("check-rerun-pass");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = flaky_check(&setup, &["widgets::a", "widgets::b"], &[]);
    config.check_tests = Some(format!("{} -- --exact", config.check));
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: vec!["widgets::a".to_string(), "widgets::b".to_string()],
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    let log = rerun_log(&setup, key);
    assert!(
        log.contains("args: -- --exact widgets::a widgets::b"),
        "{log}"
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
}

#[test]
fn a_test_that_fails_its_rerun_too_goes_on_alone_to_the_base_run() {
    let setup = Setup::new("check-rerun-again");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = flaky_check(&setup, &["widgets::a", "widgets::b"], &["widgets::b"]);
    config.check_tests = Some(format!("{} -- --exact", config.check));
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check {
        failed,
        flaky,
        exit,
        ..
    } = runner.result(&job).unwrap().output
    else {
        panic!("expected a check");
    };
    assert_eq!(failed, ["widgets::b"]);
    assert_eq!(flaky, ["widgets::a"]);
    assert_eq!(exit, "exit 101");
    let base = setup.root.join(format!("state/{key}-base/stdout"));
    let log = fs::read_to_string(base).unwrap();
    assert!(log.contains("args: -- --exact widgets::b\n"), "{log}");
}

/// A rerun that fails a test the first run did not name, beside one it did,
/// names only the first run's own, which its log shows (t-1386).
#[test]
fn a_rerun_that_fails_a_new_test_besides_the_old_one_names_the_old_one_alone() {
    let setup = Setup::new("check-rerun-new");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; exit 101; fi\n\
         echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101\n",
    );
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(failed, ["widgets::a"]);
}

/// A rerun that stops at an earlier failing command, whose log only names
/// the first run's failed tests in its error text, shows none of them
/// passing: none is a flake, and all stay in the failed list.
#[test]
fn a_rerun_that_names_a_test_without_a_pass_line_shows_no_flake() {
    let setup = Setup::new("check-rerun-named");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101; fi\n\
         echo 'lint: skipped widgets::a and widgets::b'; exit 1\n",
    );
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(failed, ["widgets::a", "widgets::b"]);
}

/// A test whose name only begins or ends another test's name in the rerun's
/// log is not shown to have passed.
#[test]
fn a_rerun_log_naming_a_longer_test_does_not_show_a_shorter_one_ran() {
    let setup = Setup::new("check-rerun-prefix");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::b ... FAILED'; echo 'test widgets::bc ... FAILED'; exit 101; fi\n\
         echo 'test widgets::bc ... FAILED'; exit 101\n",
    );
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(failed, ["widgets::b", "widgets::bc"]);
}

/// A check whose first run and rerun both fail with no test named fails as
/// it did, with its whole rerun on disk.
#[test]
fn a_check_that_fails_its_whole_rerun_too_fails() {
    let setup = Setup::new("check-rerun-whole-fails");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "echo ran; exit 101".to_string();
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert!(rerun_log(&setup, key).contains("ran"));
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(failed.is_empty() && flaky.is_empty());
}

/// A branch behind main's head is stale (D-241-1): the conductor merges main
/// in and checks again before any base verdict, so the failed check makes no
/// base run and no checkout, and `check_tests` never runs.
#[test]
fn a_failed_check_on_a_branch_behind_main_makes_no_base_run() {
    let setup = Setup::new("check-base-stale");
    let lane = setup.repo();
    setup.advance_main();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo \"ran in $(git rev-parse --abbrev-ref HEAD)\"\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(format!("{} -- --exact", config.check));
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
    let clone = setup.root.join("clones/example/widgets");
    let worktrees = run_git(&clone, &["worktree", "list"]);
    assert!(!worktrees.contains("checkout"), "{worktrees}");
}

/// A group's check runs on the base though the branch lacks main's head, and
/// merges nothing: its failure may go to a fix with findings (D-1736-1).
#[test]
fn a_groups_failed_check_on_a_branch_behind_main_runs_on_the_base() {
    let setup = Setup::new("check-base-group");
    let lane = setup.repo();
    setup.advance_main();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo 'test widgets::a ... FAILED'\n\
         [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ] || echo 'test widgets::b ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane.clone(),
        compare_base: true,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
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
    assert_eq!(failed, ["widgets::a", "widgets::b"]);
    assert_eq!(failed_on_base, ["widgets::a"]);
    assert_eq!(run_git(&lane, &["rev-parse", "HEAD"]), head);
}

#[test]
fn a_failed_check_that_names_no_test_reports_none_and_runs_no_base() {
    let setup = Setup::new("check-build-error");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "echo 'error[E0425]: cannot find value'; exit 101".to_string();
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
            failed: Vec::new(),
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

/// A host check's rerun runs its whole command. A test the check's own log
/// shows `SLOW` and then `PASS`, which fails only in that rerun, is not named
/// beside the one the log says failed (t-1386).
#[test]
fn a_test_the_check_log_says_passed_is_not_named_when_only_the_rerun_fails_it() {
    let setup = Setup::new("check-rerun-slow-pass");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "unused".to_string();
    config.check_tests = Some("unused --".to_string());
    let command = setup.script(
        "host-check.sh",
        "fail() { echo \"        FAIL [   1.000s] app $1\"; echo \"test $1 ... FAILED\"; }\n\
         slow() { echo \"        SLOW [> 60.000s] app $1\"; }\n\
         if [ ! -e .ran ]; then touch .ran\n\
         slow live_tests::b; echo '        PASS [  80.000s] app live_tests::b'\n\
         fail qa::tests::a; exit 100; fi\n\
         slow live_tests::b; fail live_tests::b; fail qa::tests::a; exit 100\n",
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        command: Some(crate::ports::job_runner::CheckCommand::new(&command)),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let log = fs::read_to_string(setup.root.join(format!("state/{key}/stdout"))).unwrap();
    assert!(log.contains("PASS [  80.000s] app live_tests::b"), "{log}");
    assert!(!log.contains("test live_tests::b ... FAILED"), "{log}");
    let JobOutput::Check { failed, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert_eq!(failed, ["qa::tests::a"]);
}

/// Run the host check `script`, which fails its first run and its rerun,
/// under `key`: its result.
fn host_check_failed_twice(setup: &Setup, key: &str, script: &str) -> JobResult {
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "unused".to_string();
    config.check_tests = Some("unused --".to_string());
    let command = setup.script("host-check.sh", script);
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        command: Some(crate::ports::job_runner::CheckCommand::new(&command)),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    runner.result(&job).unwrap()
}

/// Every first-run failure passes the whole rerun, which fails a test the
/// first run's log says passed: the rerun's test is named, and the result's
/// log is the rerun's, which says it failed (t-1386).
#[test]
fn a_test_named_from_the_rerun_comes_with_the_reruns_log() {
    let setup = Setup::new("check-rerun-swaps");
    let key = "t-3-check-1-1";
    let result = host_check_failed_twice(
        &setup,
        key,
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test live_tests::b ... ok'; echo 'test qa::tests::a ... FAILED'; exit 101; fi\n\
         echo 'test qa::tests::a ... ok'; echo 'test live_tests::b ... FAILED'; exit 101\n",
    );
    let JobOutput::Check { failed, flaky, .. } = &result.output else {
        panic!("expected a check");
    };
    assert_eq!(failed, &["live_tests::b"]);
    assert_eq!(flaky, &["qa::tests::a"]);
    let rerun = setup.root.join(format!("state/{key}-rerun/stdout"));
    assert_eq!(result.log, rerun.display().to_string());
    let log = fs::read_to_string(&result.log).unwrap();
    assert!(log.contains("test live_tests::b ... FAILED"), "{log}");
}

/// The same when the first run named no failed test; when the rerun names
/// none either, the log stays the check's own (t-1386).
#[test]
fn a_check_that_named_no_test_has_its_reruns_log_only_when_the_rerun_names_one() {
    for (name, again, tests, dir) in [
        (
            "names",
            "test live_tests::b ... FAILED",
            vec!["live_tests::b"],
            "-rerun",
        ),
        ("none", "no test named", vec![], ""),
    ] {
        let setup = Setup::new(&format!("check-rerun-first-unnamed-{name}"));
        let key = "t-3-check-1-1";
        let script = format!(
            "if [ ! -e .ran ]; then touch .ran\n\
             echo 'test live_tests::b ... ok'; echo 'setup broke'; exit 101; fi\n\
             echo '{again}'; exit 101\n"
        );
        let result = host_check_failed_twice(&setup, key, &script);
        let JobOutput::Check { failed, .. } = &result.output else {
            panic!("expected a check");
        };
        assert_eq!(failed, &tests, "{name}");
        let log = setup.root.join(format!("state/{key}{dir}/stdout"));
        assert_eq!(result.log, log.display().to_string(), "{name}");
    }
}
