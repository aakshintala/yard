//! t-638: a repo that sets `test_report` has its check's failed and flaky
//! tests read from the run's JUnit report, never from its log's text.
//! t-864: with none set, a rerun passes a test only by name: a `passed_test_pattern`
//! line (libtest's `ok` by default), or for a console name an exit of 0.

use super::*;

/// A JUnit report, as nextest writes it, with `failed` failing and
/// `passed` passing.
fn junit(failed: &[&str], passed: &[&str]) -> String {
    let cases: String = failed
        .iter()
        .map(|test| format!("<testcase name=\"{test}\"><failure message=\"boom\"/></testcase>\n"))
        .chain(
            passed
                .iter()
                .map(|test| format!("<testcase name=\"{test}\"/>\n")),
        )
        .collect();
    format!("<testsuites><testsuite name=\"widgets\">\n{cases}</testsuite></testsuites>\n")
}

/// Run a check with `script` in a fresh lane, with `test_report` set to
/// `target/junit.xml`; `stale` is put there first. Its end and its result.
fn report_check(name: &str, script: &str, stale: Option<&str>) -> (Option<JobState>, JobOutput) {
    report_check_with(name, script, stale, false)
}

/// As [`report_check`]; with `by_name` the rerun runs the failed tests by name.
fn report_check_with(
    name: &str,
    script: &str,
    stale: Option<&str>,
    by_name: bool,
) -> (Option<JobState>, JobOutput) {
    let setup = Setup::new(name);
    let lane = setup.repo();
    if let Some(stale) = stale {
        fs::create_dir_all(lane.join("target")).unwrap();
        fs::write(lane.join("target/junit.xml"), stale).unwrap();
    }
    let mut config = setup.config();
    config.check = setup.script("check.sh", script);
    config.test_report = Some("target/junit.xml".to_string());
    if by_name {
        config.check_tests = Some(format!("{} -- --exact", config.check));
    }
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    let state = runner.wait_for(&job, MINUTE).unwrap();
    (state, runner.result(&job).unwrap().output)
}

/// A shell step that writes `report` as the run's JUnit file.
fn write_report(report: &str) -> String {
    format!("mkdir -p target\ncat > target/junit.xml <<'EOF'\n{report}EOF\n")
}

/// The tests' own output prints lines that look like libtest results, the
/// opposite of what happened: the first run's says `widgets::c` failed, the
/// rerun's that `widgets::a` failed and `widgets::b` passed. The reports say
/// `widgets::a` and `widgets::b` failed, then `widgets::a` passed and
/// `widgets::b` failed again: the verdict is the reports', `widgets::a`
/// flaky and `widgets::b` failed, and nothing is said of a missing report.
#[test]
fn lookalike_result_lines_in_test_output_give_the_reports_verdict() {
    let script = format!(
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::c ... FAILED'\n{}exit 101; fi\n\
         echo 'test widgets::a ... FAILED'\necho 'test widgets::b ... ok'\n{}exit 101\n",
        write_report(&junit(&["widgets::a", "widgets::b"], &[])),
        write_report(&junit(&["widgets::b"], &["widgets::a"])),
    );
    let (state, output) = report_check("report-lookalike", &script, None);
    assert_eq!(state, Some(JobState::Failed));
    let JobOutput::Check {
        failed,
        flaky,
        test_report,
        ..
    } = output
    else {
        panic!("expected a check");
    };
    assert_eq!(failed, ["widgets::b"]);
    assert_eq!(flaky, ["widgets::a"]);
    assert_eq!(test_report, None);
}

#[test]
fn readable_report_overrules_build_marker_in_check_log() {
    let script = format!(
        "if [ ! -e .ran ]; then touch .ran\necho 'build failed'\n{}exit 101; fi\n{}exit 0\n",
        write_report(&junit(&["widgets::ordinary"], &[])),
        write_report(&junit(&[], &["widgets::ordinary"]))
    );
    let (state, output) = report_check("report-log-build-marker", &script, None);
    let JobOutput::Check { failed, flaky, .. } = output else {
        panic!("expected a check")
    };
    assert_eq!(state, Some(JobState::Succeeded));
    assert!(failed.is_empty());
    assert_eq!(flaky, ["widgets::ordinary"]);
}

#[test]
fn build_failure_is_not_a_flake_when_rerun_passes() {
    let first = "<testsuites><testsuite><testcase name=\"builds\"><failure>yard did not build: error: could not compile</failure></testcase><testcase name=\"independent\"><failure>boom</failure></testcase></testsuite></testsuites>\n";
    let script = format!(
        "if [ ! -e .ran ]; then touch .ran\n{}exit 101; fi\n{}exit 0\n",
        write_report(first),
        write_report(&junit(&[], &["builds", "independent"]))
    );
    let (state, output) = report_check("report-build-failure", &script, None);
    let JobOutput::Check { failed, flaky, .. } = output else {
        panic!("expected a check");
    };
    assert_eq!(state, Some(JobState::Failed));
    assert_eq!(failed, ["builds"]);
    assert_eq!(flaky, ["independent"]);
}

/// A run that writes no report names no test, whatever its log prints and
/// whatever an earlier run left at the path (removed before the run): no
/// test is flaky, the check fails by its exit status, and its result says
/// the report was missing.
#[test]
fn a_missing_report_names_no_test_and_is_recorded() {
    let script = "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; exit 101; fi\n\
         echo 'test widgets::a ... ok'; exit 101\n";
    let stale = junit(&["widgets::stale"], &[]);
    let (state, output) = report_check("report-missing", script, Some(&stale));
    assert_eq!(state, Some(JobState::Failed));
    let JobOutput::Check {
        failed,
        flaky,
        test_report,
        ..
    } = output
    else {
        panic!("expected a check");
    };
    assert!(failed.is_empty(), "{failed:?}");
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(test_report.as_deref(), Some("test report missing"));
}

/// A rerun whose report does not parse shows no test passing: the first
/// run's failed test stays failed, not flaky, and the result says why the
/// rerun's report could not be read.
#[test]
fn an_unreadable_rerun_report_shows_no_flake_and_is_recorded() {
    let script = format!(
        "if [ ! -e .ran ]; then touch .ran\n{}exit 101; fi\n\
         echo 'test widgets::a ... ok'\n{}exit 101\n",
        write_report(&junit(&["widgets::a"], &[])),
        write_report("test widgets::a ... ok\n"),
    );
    let (state, output) = report_check("report-unreadable", &script, None);
    assert_eq!(state, Some(JobState::Failed));
    let JobOutput::Check {
        failed,
        flaky,
        test_report,
        ..
    } = output
    else {
        panic!("expected a check");
    };
    assert_eq!(failed, ["widgets::a"]);
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(
        test_report.as_deref(),
        Some("test report unreadable: no root element")
    );
}

/// A targeted rerun that exits zero is a pass, but a first-run failure is
/// flaky only when the rerun's report shows it passing: one it shows skipped
/// or does not name stays failed (t-864, D-864-10), and no readable report at
/// all gives no flake verdict.
#[test]
fn a_successful_targeted_rerun_flakes_only_what_its_report_shows_passing() {
    let first = write_report(&junit(&["widgets::a", "widgets::b"], &[]));
    let cases = [
        ("report-ok-passes", junit(&[], &["widgets::a", "widgets::b"]), vec!["widgets::a", "widgets::b"], vec![], None),
        (
            "report-ok-partial",
            "<testsuites><testsuite><testcase name=\"widgets::a\"/><testcase name=\"widgets::b\"><skipped/></testcase></testsuite></testsuites>\n".to_string(),
            vec!["widgets::a"],
            vec!["widgets::b"],
            None,
        ),
        ("report-ok-malformed", "<testsuite><testcase name=\"widgets::a\"/></testsuite>garbage\n".to_string(), vec![], vec!["widgets::a", "widgets::b"], Some("test report unreadable: text outside the root element")),
    ];
    for (name, rerun, flaky_want, failed_want, problem) in cases {
        let script = format!(
            "if [ ! -e .ran ]; then touch .ran\n{first}exit 101; fi\n{}exit 0\n",
            write_report(&rerun)
        );
        let (_, output) = report_check_with(name, &script, None, true);
        let JobOutput::Check {
            failed,
            flaky,
            test_report,
            ..
        } = output
        else {
            panic!("expected a check");
        };
        assert_eq!(failed, failed_want, "{name}");
        assert_eq!(flaky, flaky_want, "{name}");
        assert_eq!(test_report.as_deref(), problem, "{name}");
    }
}

/// With `test_report` set, the report names a pass even for a JUnit name
/// with a space: a clean exit whose report skips it, omits it or cannot be
/// read leaves it failed (t-864, D-864-10; finding 4362).
#[test]
fn a_junit_name_with_a_space_passes_only_when_the_report_shows_it_passing() {
    let first = write_report(&junit(&["draws the card"], &[]));
    let cases = [
        ("space-passes", junit(&[], &["draws the card"]), vec!["draws the card"], vec![]),
        (
            "space-skipped",
            "<testsuites><testsuite><testcase name=\"draws the card\"><skipped/></testcase></testsuite></testsuites>\n".to_string(),
            vec![],
            vec!["draws the card"],
        ),
        ("space-omitted", junit(&[], &["other"]), vec![], vec!["draws the card"]),
        ("space-unreadable", "garbage\n".to_string(), vec![], vec!["draws the card"]),
    ];
    for (name, rerun, flaky_want, failed_want) in cases {
        let script = format!(
            "if [ ! -e .ran ]; then touch .ran\n{first}exit 101; fi\n{}exit 0\n",
            write_report(&rerun)
        );
        let (_, output) = report_check_with(name, &script, None, true);
        let JobOutput::Check { failed, flaky, .. } = output else {
            panic!("expected a check");
        };
        assert_eq!(failed, failed_want, "{name}");
        assert_eq!(flaky, flaky_want, "{name}");
    }
}

/// A rerun by name that passes without running a failed test (a
/// `check_tests` that matches none of it, as one for another directory of
/// the repo does) does not show it passing: it stays failed and the check
/// fails, and only the test the rerun shows passing is flaky (t-864).
#[test]
fn a_rerun_that_passes_without_running_a_failed_test_leaves_it_failed() {
    let setup = Setup::new("check-rerun-none");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101\n",
    );
    config.check_tests = Some(setup.script(
        "check_tests.sh",
        "echo 'running 1 test'; echo 'test widgets::a ... ok'; echo 'running 0 tests'\n",
    ));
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
    assert_eq!(flaky, ["widgets::a"]);
    assert_eq!(failed, ["widgets::b"]);
}

/// Run a check whose first run prints `first` and exits 101, with a
/// `check_tests` that prints `rerun` and exits `code`, under `patterns`
/// (failed, passed). Its `(flaky, failed)`.
fn rerun_check(
    first: &str,
    rerun: &str,
    code: i32,
    patterns: (Option<TestPatterns>, Option<TestPatterns>),
) -> (Vec<String>, Vec<String>) {
    let setup = Setup::new("check-rerun-by-name");
    let lane = setup.repo();
    let mut config = setup.config();
    (config.failed_test_pattern, config.passed_test_pattern) = patterns;
    config.check = setup.script("check.sh", &format!("{first}\nexit 101\n"));
    config.check_tests = Some(setup.script("check_tests.sh", &format!("{rerun}\nexit {code}\n")));
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    runner.wait_for(&job, MINUTE).unwrap();
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    (flaky, failed)
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn nextest() -> (Option<TestPatterns>, Option<TestPatterns>) {
    (
        Some(TestPatterns::One(
            r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$".to_string(),
        )),
        Some(TestPatterns::One(r"PASS \[.*\] \S+ (.+)".to_string())),
    )
}

/// A repo with its own `passed_test_pattern` (nextest's `PASS` line) has a
/// rerun read by it: the test the rerun names passing is flaky, and one it
/// never names stays failed even when the rerun exits 0 (t-864, D-864-10).
#[test]
fn a_rerun_passes_a_test_by_the_repos_passed_test_pattern() {
    let (flaky, failed) = rerun_check(
        "echo '        FAIL [   0.004s] widgets store::b'; echo '        FAIL [   0.004s] widgets store::c'",
        "echo '        PASS [   0.004s] widgets store::b'",
        0,
        nextest(),
    );
    assert_eq!(
        (flaky, failed),
        (names(&["store::b"]), names(&["store::c"]))
    );
}

/// A pass line of the libtest default does not stand in for a repo's own
/// pattern: with nextest's patterns set, an `ok` line passes nothing.
#[test]
fn a_rerun_line_that_is_not_the_repos_passed_pattern_passes_nothing() {
    let (flaky, failed) = rerun_check(
        "echo '        FAIL [   0.004s] widgets store::b'",
        "echo 'test store::b ... ok'",
        0,
        nextest(),
    );
    assert_eq!((flaky, failed), (names(&[]), names(&["store::b"])));
}

/// A `--quiet` rerun prints dots and a count, no line naming a test: it
/// names none passing, so the failure stays failed (t-864, D-864-10).
#[test]
fn a_quiet_rerun_that_names_no_test_leaves_the_failure_failed() {
    let (flaky, failed) = rerun_check(
        "echo 'test widgets::a ... FAILED'",
        "echo '.'; echo 'test result: ok. 1 passed; 0 failed'",
        0,
        (None, None),
    );
    assert_eq!((flaky, failed), (names(&[]), names(&["widgets::a"])));
}

/// Two passes of one name are not a pass of the other: the test the rerun
/// never ran stays failed (t-864, D-864-10; finding 4206).
#[test]
fn two_passes_of_one_name_do_not_pass_another_name_the_rerun_never_ran() {
    let (flaky, failed) = rerun_check(
        "echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'",
        "echo 'test widgets::a ... ok'; echo 'test widgets::a ... ok'; echo 'test result: ok. 2 passed; 0 failed'",
        0,
        (None, None),
    );
    assert_eq!(
        (flaky, failed),
        (names(&["widgets::a"]), names(&["widgets::b"]))
    );
}

/// A console name (one with a space) reruns with the whole console suite: it
/// passes when that run exits 0 and prints no FAIL line for it, and not when
/// the run exits non-zero or names it failing (t-864, D-864-10).
#[test]
fn a_console_name_passes_on_a_clean_exit_and_fails_on_a_fail_line_or_a_bad_exit() {
    let console = Some(TestPatterns::One(r"^app\.test\.js: FAIL (.+)$".to_string()));
    let first = "echo 'app.test.js: FAIL drawing the card'";
    let run = |rerun: &str, code| rerun_check(first, rerun, code, (console.clone(), None));
    assert_eq!(
        run("echo 'app.test.js: 12 passed'", 0),
        (names(&["drawing the card"]), names(&[]))
    );
    assert_eq!(
        run("echo 'app.test.js: FAIL drawing the card'", 1),
        (names(&[]), names(&["drawing the card"]))
    );
    assert_eq!(
        run("echo 'app.test.js: 11 passed'", 1),
        (names(&[]), names(&["drawing the card"]))
    );
}

/// A whole rerun that fails names flaky only the first run's failed tests
/// its log shows passing: one it never reached, because an earlier command
/// failed first, may still fail. A test only the rerun names failed is not
/// added: the check's log does not say it failed (t-1386).
#[test]
fn a_rerun_that_fails_early_leaves_the_tests_it_never_ran_failed() {
    let setup = Setup::new("check-rerun-early");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101; fi\n\
         echo 'test widgets::a ... ok'\n\
         echo 'test widgets::c ... FAILED'; exit 101\n",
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
    assert_eq!(flaky, ["widgets::a"]);
    assert_eq!(failed, ["widgets::b"]);
}

#[test]
fn an_unnamed_failed_build_does_not_make_the_check_flaky() {
    let setup = Setup::new("check-unnamed-build");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script("check.sh", "if [ ! -e .ran ]; then touch .ran; echo 'error: could not compile widget'; exit 101; fi\nexit 0\n");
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check")
    };
    assert!(failed.is_empty());
    assert!(flaky.is_empty());
}

#[test]
fn a_log_only_build_failure_is_not_a_flake() {
    let setup = Setup::new("check-build-failure");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script("check.sh", "if [ ! -e .ran ]; then touch .ran; echo 'error: could not compile widget'; echo 'test widgets::build ... FAILED'; exit 101; fi\necho 'test widgets::build ... ok'\n");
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check")
    };
    assert_eq!(failed, ["widgets::build"]);
    assert!(flaky.is_empty());
}

#[test]
fn a_check_rerun_whole_that_passes_is_read_by_name_when_the_first_run_named_a_test() {
    // The check has no `check_tests`, so its rerun is the whole check. A
    // first run that named no test leaves nothing to read, so the clean
    // rerun is the check's own flake (D-424-2). One that named a test is
    // read by name like any rerun (D-864-10): the test is flaky only when
    // the rerun names it passing, and a silent clean exit leaves it failed.
    type Case<'a> = (&'a str, &'a str, JobState, &'a [&'a str], &'a [&'a str]);
    let cases: [Case; 3] = [
        ("exit 101", "", JobState::Succeeded, &[], &[]),
        (
            "echo 'test widgets::a ... FAILED'; exit 101",
            "echo 'test widgets::a ... ok'",
            JobState::Succeeded,
            &[],
            &["widgets::a"],
        ),
        (
            "echo 'test widgets::a ... FAILED'; exit 101",
            "",
            JobState::Failed,
            &["widgets::a"],
            &[],
        ),
    ];
    for (first, second, state, failed_want, flaky_want) in cases {
        let setup = Setup::new("check-rerun-whole");
        let lane = setup.repo();
        let mut config = setup.config();
        config.check = setup.script(
            "check.sh",
            &format!(
                "echo \"args: $*\"\nif [ ! -e .ran ]; then touch .ran; {first}; fi\n{second}\n"
            ),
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
            Some(state),
            "{first} / {second}"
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
        assert_eq!(failed, failed_want, "{first} / {second}");
        assert_eq!(flaky, flaky_want, "{first} / {second}");
        assert_eq!(exit, "exit 101");
        assert!(rerun_log(&setup, key).contains("args: \n"), "{first}");
    }
}

/// t-864 (D-864-11): the base run runs the branch's copy of the script that
/// `check_tests` names, not the base branch's older one, so a change to the
/// rerun script governs the base run too. Here the script exists only in the
/// lane, never on main.
#[test]
fn a_base_run_runs_the_branchs_copy_of_the_rerun_script() {
    let setup = Setup::new("base-branch-script");
    let lane = setup.repo();
    fs::create_dir_all(lane.join("scripts")).unwrap();
    fs::write(
        lane.join("scripts/rerun.sh"),
        "echo \"branch copy: $*\"\necho 'test widgets::a ... FAILED'\nexit 101\n",
    )
    .unwrap();
    let mut config = setup.config();
    config.check = flaky_check(&setup, &["widgets::a"], &["widgets::a"]);
    config.check_tests = Some("sh scripts/rerun.sh".to_string());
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
    let base = setup.root.join(format!("state/{key}-base/stdout"));
    let log = fs::read_to_string(base).unwrap();
    assert!(log.contains("branch copy: widgets::a\n"), "{log}");
}

/// A file the `check_tests` command only names as an argument (a manifest) is
/// not the rerun script: the base run sees main's copy of it, or none.
#[test]
fn a_base_run_gets_no_branch_copy_of_a_manifest_the_command_names() {
    let setup = Setup::new("base-branch-manifest");
    let lane = setup.repo();
    fs::create_dir_all(lane.join("scripts")).unwrap();
    fs::write(lane.join("Cargo.toml"), "branch manifest\n").unwrap();
    fs::write(
        lane.join("scripts/rerun.sh"),
        "echo \"manifest: $(cat Cargo.toml 2>/dev/null || echo none)\"\n\
         echo 'test widgets::a ... FAILED'\nexit 101\n",
    )
    .unwrap();
    let mut config = setup.config();
    config.check = flaky_check(&setup, &["widgets::a"], &["widgets::a"]);
    config.check_tests = Some("sh scripts/rerun.sh --manifest-path Cargo.toml".to_string());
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
    let log = fs::read_to_string(setup.root.join(format!("state/{key}-base/stdout"))).unwrap();
    assert!(log.contains("manifest: none\n"), "{log}");
}

/// Which file of a `check_tests` command is its rerun script.
#[test]
fn the_rerun_script_is_the_path_or_the_shells_first_file() {
    let cases = [
        (
            "bash yard/scripts/check-tests.sh",
            Some("yard/scripts/check-tests.sh"),
        ),
        (
            "sh -e scripts/rerun.sh -- --exact",
            Some("scripts/rerun.sh"),
        ),
        ("scripts/rerun.sh --exact", Some("scripts/rerun.sh")),
        ("cargo test --manifest-path Cargo.toml", None),
        ("sh -c 'cargo test'", None),
        ("bash", None),
        ("", None),
    ];
    for (command, want) in cases {
        assert_eq!(
            super::super::runner::rerun_script(command),
            want,
            "{command}"
        );
    }
}

/// The base checkout's copy of the rerun script is written inside the
/// checkout: a symlinked directory on its path, pointing outside, is not
/// written through, and a symlink at the script is replaced, not followed
/// (t-864; finding 4390).
#[test]
fn the_branch_copy_of_the_rerun_script_never_writes_through_a_symlink() {
    use std::os::unix::fs::symlink;
    let setup = Setup::new("overlay-symlinks");
    let lane = setup.root.join("overlay-lane");
    let outside = setup.root.join("overlay-outside");
    fs::create_dir_all(lane.join("scripts")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(lane.join("scripts/rerun.sh"), "branch\n").unwrap();
    let copy = super::super::runner::overlay_check_files;

    // A directory of the path that is a symlink out of the checkout.
    let checkout = setup.root.join("overlay-dir-link");
    fs::create_dir_all(&checkout).unwrap();
    fs::write(outside.join("rerun.sh"), "untouched\n").unwrap();
    symlink(&outside, checkout.join("scripts")).unwrap();
    copy("sh scripts/rerun.sh", &lane, &checkout).unwrap();
    assert_eq!(
        fs::read_to_string(outside.join("rerun.sh")).unwrap(),
        "untouched\n"
    );

    // The script itself a symlink to a file outside the checkout.
    let checkout = setup.root.join("overlay-file-link");
    fs::create_dir_all(checkout.join("scripts")).unwrap();
    fs::write(outside.join("target.txt"), "untouched\n").unwrap();
    symlink(
        outside.join("target.txt"),
        checkout.join("scripts/rerun.sh"),
    )
    .unwrap();
    copy("sh scripts/rerun.sh", &lane, &checkout).unwrap();
    assert_eq!(
        fs::read_to_string(outside.join("target.txt")).unwrap(),
        "untouched\n"
    );
    assert_eq!(
        fs::read_to_string(checkout.join("scripts/rerun.sh")).unwrap(),
        "branch\n"
    );

    // A plain checkout gets the branch's copy, its directory made.
    let checkout = setup.root.join("overlay-plain");
    fs::create_dir_all(&checkout).unwrap();
    copy("sh scripts/rerun.sh", &lane, &checkout).unwrap();
    assert_eq!(
        fs::read_to_string(checkout.join("scripts/rerun.sh")).unwrap(),
        "branch\n"
    );
}
