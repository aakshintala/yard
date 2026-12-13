//! t-638: a repo that sets `test_report` has its check's failed and flaky
//! tests read from the run's JUnit report, never from its log's text.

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
    let setup = Setup::new(name);
    let lane = setup.repo();
    if let Some(stale) = stale {
        fs::create_dir_all(lane.join("target")).unwrap();
        fs::write(lane.join("target/junit.xml"), stale).unwrap();
    }
    let mut config = setup.config();
    config.check = setup.script("check.sh", script);
    config.test_report = Some("target/junit.xml".to_string());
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
