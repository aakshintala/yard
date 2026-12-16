//! t-638: a repo that sets `test_report` has its check's failed and flaky
//! tests read from the run's JUnit report, never from its log's text.
//! t-864: with none set, a rerun by name that runs no failed test leaves it
//! failed, and a failure of another runner is flaky when the rerun exits 0; a
//! `--quiet` rerun is read by its count of passed tests.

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
/// or does not name, or no readable report at all, gives no flake verdict.
#[test]
fn a_successful_targeted_rerun_flakes_only_what_its_report_shows_passing() {
    let first = write_report(&junit(&["widgets::a", "widgets::b"], &[]));
    let cases = [
        ("report-ok-passes", junit(&[], &["widgets::a", "widgets::b"]), vec!["widgets::a", "widgets::b"], None),
        (
            "report-ok-partial",
            "<testsuites><testsuite><testcase name=\"widgets::a\"/><testcase name=\"widgets::b\"><skipped/></testcase></testsuite></testsuites>\n".to_string(),
            vec!["widgets::a"],
            None,
        ),
        ("report-ok-malformed", "<testsuite><testcase name=\"widgets::a\"/></testsuite>garbage\n".to_string(), vec![], Some("test report unreadable: text outside the root element")),
    ];
    for (name, rerun, flaky_want, problem) in cases {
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
        assert!(failed.is_empty(), "{name}: {failed:?}");
        assert_eq!(flaky, flaky_want, "{name}");
        assert_eq!(test_report.as_deref(), problem, "{name}");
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

/// A repo whose runner prints no libtest line (its own `failed_test_pattern`:
/// nextest's `FAIL`, the console's `app.test.js: FAIL <name>`) has no `ok`
/// line to look for: a rerun by name that exits 0 makes each such failure
/// flaky, while a libtest failure beside them that the rerun never ran stays
/// failed (t-864).
#[test]
fn a_rerun_that_passes_makes_a_failure_of_another_runner_flaky() {
    let setup = Setup::new("check-rerun-other-runner");
    let lane = setup.repo();
    let mut config = setup.config();
    config.failed_test_pattern = Some(TestPatterns::Many(vec![
        r"^test (\S+) \.\.\. FAILED$".to_string(),
        r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$".to_string(),
        r"^app\.test\.js: FAIL (.+)$".to_string(),
    ]));
    config.check = setup.script(
        "check.sh",
        "echo 'test widgets::a ... FAILED'; echo '        FAIL [   0.004s] widgets store::b'; \
         echo 'app.test.js: FAIL drawing the card'; exit 101\n",
    );
    config.check_tests = Some(setup.script(
        "check_tests.sh",
        "echo 'running 0 tests'; echo '        PASS [   0.004s] widgets store::b'\n",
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
    assert_eq!(flaky, ["store::b", "drawing the card"]);
    assert_eq!(failed, ["widgets::a"]);
}

/// A rerun in libtest's `--quiet` mode prints dots, no `ok` line per test, so
/// a count of passes cannot say which test passed: with one libtest failure, a
/// `test result: ok. <n> passed` with n over 0 shows it passed; with none
/// passed, or with several failures (two passes might be one test in two
/// binaries), nothing is read (t-864).
#[test]
fn a_quiet_rerun_makes_a_failure_flaky_only_when_it_passed_that_test() {
    let two = ["widgets::a", "widgets::b"];
    for (first, rerun, flaky, failed) in [
        (
            vec!["widgets::a"],
            "echo '.'; echo 'test result: ok. 1 passed; 0 failed'",
            vec!["widgets::a"],
            vec![],
        ),
        (
            vec!["widgets::a"],
            "echo 'running 0 tests'; echo 'test result: ok. 0 passed; 0 failed'",
            vec![],
            vec!["widgets::a"],
        ),
        (
            two.to_vec(),
            "echo '..'; echo 'test result: ok. 2 passed; 0 failed'",
            vec![],
            two.to_vec(),
        ),
    ] {
        let setup = Setup::new("check-rerun-quiet");
        let lane = setup.repo();
        let mut config = setup.config();
        let lines: String = first
            .iter()
            .map(|t| format!("echo 'test {t} ... FAILED'; "))
            .collect();
        config.check = setup.script("check.sh", &format!("{lines}exit 101\n"));
        config.check_tests = Some(setup.script("check_tests.sh", &format!("{rerun}\n")));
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
        let JobOutput::Check {
            failed: got_failed,
            flaky: got_flaky,
            ..
        } = runner.result(&job).unwrap().output
        else {
            panic!("expected a check");
        };
        let owned = |names: Vec<&str>| names.into_iter().map(String::from).collect::<Vec<_>>();
        assert_eq!(
            (got_flaky, got_failed),
            (owned(flaky), owned(failed)),
            "{rerun}"
        );
    }
}
