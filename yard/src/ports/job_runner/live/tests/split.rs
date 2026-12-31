//! A split check, `check_build` then `check_test`, with no test slots
//! (`docs/design/repos.md`, section 3, "A split check"; D-862-1). The
//! commands are fakes that write and read a file at `{archive}`: no nextest.

use super::*;
use crate::ports::job_runner::CheckSplit;

const KEY: &str = "t-3-check-1-1";

/// A runner whose check is split into `build` and `test`.
fn split_runner(setup: &Setup, build: &str, test: &str, timeout: Duration) -> LiveJobRunner {
    let mut config = setup.config();
    let split = CheckSplit {
        build: build.to_string(),
        test: test.to_string(),
    };
    config.check = split.line();
    config.check_split = Some(split);
    config.check_timeout = timeout;
    LiveJobRunner::new(config)
}

fn run_check(setup: &Setup, runner: &LiveJobRunner) -> (JobState, String, String) {
    let job = runner.start(KEY, &setup.spec(JobKind::Check)).unwrap();
    let state = runner.wait_for(&job, wait::bound()).unwrap().unwrap();
    let exit = fs::read_to_string(setup.root.join(format!("state/{KEY}/exit"))).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    (state, exit, log)
}

/// The build writes the archive, the test reads it from the same path and
/// runs in the checkout `{source}` names; the check passes on the test's
/// pass, and the archive goes with the check's temp dir.
#[test]
fn a_split_check_tests_from_the_archive_its_build_wrote() {
    let setup = Setup::new("split-passes");
    let runner = split_runner(
        &setup,
        "echo building; echo built > {archive}",
        "test \"$(cat {archive})\" = built && test \"$(pwd -P)\" = {source} && echo tested",
        Duration::from_secs(60),
    );
    let (state, exit, log) = run_check(&setup, &runner);
    assert_eq!((state, exit.as_str()), (JobState::Succeeded, "0"), "{log}");
    let building = log.find("building").expect("the build's output");
    let tested = log.find("tested").expect("the test's output");
    assert!(building < tested, "{log}");
    assert!(!temp_dir(&setup.root.join("tmp"), KEY).exists());
}

/// A failed build ends the check with the build's exit: the test never runs.
#[test]
fn a_failed_build_fails_the_check_and_runs_no_test() {
    let setup = Setup::new("split-build-fails");
    let ran = setup.root.join("test-ran");
    let runner = split_runner(
        &setup,
        "echo broken; exit 3",
        &format!("touch '{}'", ran.display()),
        Duration::from_secs(60),
    );
    let (state, exit, log) = run_check(&setup, &runner);
    assert_eq!(
        (state, exit.as_str()),
        (JobState::Failed, "exit 3"),
        "{log}"
    );
    assert!(!ran.exists(), "the test ran after a failed build");
}

/// A failed test is the check's failure, with the test's exit.
#[test]
fn a_failed_test_fails_the_check_with_its_exit() {
    let setup = Setup::new("split-test-fails");
    let runner = split_runner(
        &setup,
        "echo built > {archive}",
        "cat {archive}; echo failing; exit 4",
        Duration::from_secs(60),
    );
    let (state, exit, log) = run_check(&setup, &runner);
    assert_eq!(
        (state, exit.as_str()),
        (JobState::Failed, "exit 4"),
        "{log}"
    );
    assert!(log.contains("built\nfailing"), "{log}");
}

/// A build that outlasts the check's timeout is killed and the check times
/// out: `check_test` never starts. (That each half's deadline starts over is
/// the supervisor's `a_phases_deadline_starts_over_and_the_combined_one_caps_it`,
/// on given instants, not on sleeping commands.)
#[test]
fn a_build_that_outlasts_the_timeout_ends_the_check_and_runs_no_test() {
    let setup = Setup::new("split-build-times-out");
    let ran = setup.root.join("test-ran");
    let runner = split_runner(
        &setup,
        "sleep 30 & wait",
        &format!("touch '{}'", ran.display()),
        Duration::from_millis(500),
    );
    let (state, exit, log) = run_check(&setup, &runner);
    assert_eq!(
        (state, exit.as_str()),
        (JobState::Failed, "timeout"),
        "{log}"
    );
    assert!(!ran.exists(), "the test ran after the build timed out");
}

/// A test that outlasts the check's timeout alone times out.
#[test]
fn a_test_that_outlasts_the_timeout_times_out() {
    let setup = Setup::new("split-test-times-out");
    let runner = split_runner(
        &setup,
        "echo built > {archive}",
        "sleep 30 & wait",
        Duration::from_millis(500),
    );
    let (state, exit, log) = run_check(&setup, &runner);
    assert_eq!(
        (state, exit.as_str()),
        (JobState::Failed, "timeout"),
        "{log}"
    );
    assert!(
        log.contains("yard: the check timed out after 0.5 s"),
        "{log}"
    );
}

/// The merge step's check runs `merge_check` alone, never the split.
#[test]
fn the_merge_steps_check_runs_its_own_command_not_the_split() {
    let setup = Setup::new("split-merge-check");
    let runner = split_runner(&setup, "exit 3", "exit 4", Duration::from_secs(60));
    let mut spec = setup.spec(JobKind::Check);
    spec.command = Some(crate::ports::job_runner::CheckCommand::new("echo merging"));
    let job = runner.start(KEY, &spec).unwrap();
    let state = runner.wait_for(&job, wait::bound()).unwrap().unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert!(log.contains("merging"), "{log}");
}

/// A failed split check with no test named reruns whole: both halves again,
/// the build writing a fresh archive in the rerun's own temp dir.
#[test]
fn a_split_checks_whole_rerun_builds_again_and_can_pass() {
    let setup = Setup::new("split-rerun");
    let lane = setup.repo();
    let once = setup.root.join("failed-once");
    let runner = split_runner(
        &setup,
        "echo building; echo built > {archive}",
        &format!(
            "cat {{archive}}; if [ ! -e '{0}' ]; then touch '{0}'; exit 101; fi",
            once.display()
        ),
        Duration::from_secs(60),
    );
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let JobOutput::Check { exit, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert_eq!(exit, "exit 101");
    let log = rerun_log(&setup, KEY);
    // Yard may log a line of its own between the two steps.
    let said = |text: &str| log.lines().position(|line| line == text);
    assert!(
        said("building").is_some() && said("building") < said("built"),
        "{log}"
    );
}
