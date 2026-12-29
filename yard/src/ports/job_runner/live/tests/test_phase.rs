//! A split check launched to build alone, whose `check_test` then runs as a
//! job of its own in a test slot (ci-throughput.md section 5; D-862-1). The
//! commands are fakes that write and read a file at `{archive}`.

use super::*;
use crate::ports::job_runner::CheckSplit;

const KEY: &str = "t-3-check-1-1";

/// A runner whose check is split into `build` and `test`, and the spec of a
/// check launched to build alone in build slot 1 of the lane `setup` holds.
fn build_alone(setup: &Setup, build: &str, test: &str) -> (LiveJobRunner, JobSpec) {
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    let split = CheckSplit {
        build: build.to_string(),
        test: test.to_string(),
    };
    config.check = split.line();
    config.check_split = Some(split);
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head)),
        worktree: lane,
        slot: Some(1),
        build_only: true,
        ..setup.spec(JobKind::Check)
    };
    (LiveJobRunner::new(config), spec)
}

fn archive(setup: &Setup) -> PathBuf {
    setup.root.join(format!("tmp/{KEY}-archive"))
}

/// The build ends alone and its wait says so; the archive outlives it.
/// The tests then run in test slot 1's own checkout with the threads they
/// were given, read the archive, and end the check, which drops it.
#[test]
fn a_build_alone_ends_and_its_tests_run_in_a_test_slot_from_its_archive() {
    let setup = Setup::new("phase-passes");
    let (runner, spec) = build_alone(
        &setup,
        "echo building; echo built > {archive}",
        "test \"$(cat {archive})\" = built && test \"$(pwd -P)\" = {source} \
         && echo \"tested in $(pwd -P) with $NEXTEST_TEST_THREADS\"",
    );
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(runner.awaits_test(&job), "the check waits for its tests");
    let build_log = fs::read_to_string(setup.root.join(format!("state/{KEY}/stdout"))).unwrap();
    assert!(build_log.contains("building"), "{build_log}");
    assert!(archive(&setup).exists(), "the archive outlives the build");

    runner.start_test(&job, 1, Some(2)).unwrap();
    assert!(!runner.awaits_test(&job));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let checkout =
        fs::canonicalize(setup.root.join("worktrees/.slots/example/widgets/test-1")).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(
        log.contains(&format!("tested in {} with 2", checkout.display())),
        "{log}"
    );
    assert!(!log.contains("building"), "{log}");
    let JobOutput::Check { exit, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert_eq!(exit, "0");
    assert!(!archive(&setup).exists(), "the archive goes with the check");
}

/// A restarted yardd asks the runner which test slot a surviving test half
/// runs in: none before the tests start or after they end, the slot they
/// were given while they run.
#[test]
fn a_running_test_half_names_its_test_slot() {
    let setup = Setup::new("phase-test-slot");
    let go = setup.root.join("go");
    let (runner, spec) = build_alone(
        &setup,
        "echo built > {archive}",
        &format!("while [ ! -e '{}' ]; do sleep 0.05; done", go.display()),
    );
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(runner.test_slot_of(&job), None, "no tests have started");
    runner.start_test(&job, 2, None).unwrap();
    assert_eq!(runner.test_slot_of(&job), Some(2));
    fs::write(&go, "").unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(runner.test_slot_of(&job), None, "the tests ended");
}

/// The runner restarts while a split check's tests run: the new one still
/// names their test slot, so it stays held, and collects their own result
/// once they end, building and testing nothing again.
#[test]
fn a_test_half_outlives_its_runner_and_keeps_its_slot() {
    let setup = Setup::new("phase-restart");
    let (go, runs) = (setup.root.join("go"), setup.root.join("runs"));
    let (before, spec) = build_alone(
        &setup,
        &format!(
            "echo build >> '{}'; echo built > {{archive}}",
            runs.display()
        ),
        &format!(
            "echo test >> '{}'; while [ ! -e '{}' ]; do sleep 0.05; done; cat {{archive}}",
            runs.display(),
            go.display()
        ),
    );
    let job = before.start(KEY, &spec).unwrap();
    assert_eq!(
        before.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    before.start_test(&job, 2, None).unwrap();
    let config = (*before.config).clone();
    drop(before);
    let restarted = LiveJobRunner::new(config);
    assert_eq!(restarted.find(KEY).unwrap(), Some(job.clone()));
    assert_eq!(restarted.test_slot_of(&job), Some(2));
    assert_eq!(
        restarted
            .wait_for(&job, Duration::from_millis(300))
            .unwrap(),
        None
    );
    fs::write(&go, "").unwrap();
    assert_eq!(
        restarted.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let log = fs::read_to_string(restarted.result(&job).unwrap().log).unwrap();
    assert!(log.contains("built"), "{log}");
    assert_eq!(restarted.test_slot_of(&job), None, "the tests ended");
    assert_eq!(fs::read_to_string(&runs).unwrap(), "build\ntest\n");
}

/// A failed test half whose runner restarted keeps its test slot named while
/// it waits for a new lane token for its rerun, and frees it at its end.
#[test]
fn a_test_half_waiting_for_a_new_token_keeps_its_slot() {
    let setup = Setup::new("phase-restart-token");
    let (runner, mut spec) = build_alone(&setup, "echo built > {archive}", "exit 101");
    spec.token = Some(LaneToken("yard_lane_gone".to_string()));
    let config = (*runner.config).clone();
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    runner.start_test(&job, 1, None).unwrap();
    drop(runner);
    let restarted = LiveJobRunner::new(config);
    assert_eq!(
        restarted.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert!(restarted.needs_token(&job));
    assert_eq!(restarted.test_slot_of(&job), Some(1), "the check goes on");
    restarted
        .give_token(&job, LaneToken("yard_lane_new".to_string()))
        .unwrap();
    assert_eq!(
        restarted.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert!(!restarted.needs_token(&job));
    assert_eq!(restarted.test_slot_of(&job), None, "the check is over");
    assert!(
        setup
            .root
            .join(format!("state/{KEY}-test-rerun/exit"))
            .exists()
    );
}

/// A build that passed before its runner restarted starts its tests only with
/// a new token, and nothing of them is written before.
#[test]
fn a_built_check_starts_its_tests_with_the_new_token() {
    let setup = Setup::new("phase-restart-built");
    let (runner, mut spec) = build_alone(
        &setup,
        "echo built > {archive}",
        "test \"$YARD_TOKEN\" = yard_lane_new && echo token=new",
    );
    spec.token = Some(LaneToken("yard_lane_gone".to_string()));
    let config = (*runner.config).clone();
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    drop(runner);
    let restarted = LiveJobRunner::new(config);
    assert!(restarted.awaits_test(&job));
    assert!(restarted.needs_token(&job));
    assert!(restarted.start_test(&job, 1, None).is_err());
    assert!(!setup.root.join(format!("state/{KEY}-test")).exists());
    restarted
        .give_token(&job, LaneToken("yard_lane_new".to_string()))
        .unwrap();
    restarted.start_test(&job, 1, None).unwrap();
    assert_eq!(
        restarted.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let log = fs::read_to_string(restarted.result(&job).unwrap().log).unwrap();
    assert!(log.contains("token=new"), "{log}");
}

/// A restarted yardd asks for the test slot while the test job's rerun runs,
/// though the first run's `exit` is written: its checkout is still in use,
/// and no other check may be given it.
#[test]
fn a_test_slot_stays_named_while_its_rerun_runs() {
    let setup = Setup::new("phase-rerun-slot");
    let once = setup.root.join("failed-once");
    let go = setup.root.join("go");
    let (runner, spec) = build_alone(
        &setup,
        "echo built > {archive}",
        &format!(
            "if [ ! -e '{0}' ]; then touch '{0}'; exit 101; fi; \
             while [ ! -e '{1}' ]; do sleep 0.05; done",
            once.display(),
            go.display()
        ),
    );
    let runner = Arc::new(runner);
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    runner.start_test(&job, 1, None).unwrap();
    let waiter = {
        let (runner, job) = (runner.clone(), job.clone());
        std::thread::spawn(move || runner.wait_for(&job, MINUTE))
    };
    let state = setup.root.join("state");
    let test = state.join(format!("{KEY}-test"));
    let rerun = state.join(format!("{KEY}-test-rerun"));
    wait_until("the rerun to run past the first run's exit", || {
        test.join("exit").exists() && rerun.join("lock").exists()
    });
    assert_eq!(runner.test_slot_of(&job), Some(1));
    fs::write(&go, "").unwrap();
    assert_eq!(waiter.join().unwrap().unwrap(), Some(JobState::Succeeded));
    assert_eq!(runner.test_slot_of(&job), None, "the rerun ended");
}

/// A failed test with no test named reruns `check_test` alone, from the
/// archive the build left: the build does not run again.
#[test]
fn a_test_slots_rerun_runs_only_check_test() {
    let setup = Setup::new("phase-rerun");
    let once = setup.root.join("failed-once");
    let builds = setup.root.join("builds");
    let (runner, spec) = build_alone(
        &setup,
        &format!(
            "echo building >> '{}'; echo built > {{archive}}",
            builds.display()
        ),
        &format!(
            "cat {{archive}}; if [ ! -e '{0}' ]; then touch '{0}'; exit 101; fi; echo passed",
            once.display()
        ),
    );
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    runner.start_test(&job, 1, None).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let JobOutput::Check { exit, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert_eq!(exit, "exit 101");
    let log = rerun_log(&setup, &format!("{KEY}-test"));
    assert!(log.contains("built\npassed"), "{log}");
    assert_eq!(fs::read_to_string(&builds).unwrap(), "building\n");
}

/// A split check's tests that still fail on the rerun get a base run that
/// builds its own archive and then runs `check_test` at the base: the test
/// reads the archive, which only a base build makes there.
#[test]
fn a_split_check_s_base_run_builds_and_tests_from_its_own_archive() {
    let setup = Setup::new("phase-base");
    let builds = setup.root.join("builds");
    let (runner, spec) = build_alone(
        &setup,
        &format!(
            "echo building >> '{}'; echo \"built $(pwd -P)\" > {{archive}}",
            builds.display()
        ),
        "cat {archive}; echo 'test widgets::a ... FAILED'; exit 101",
    );
    let mut config = (*runner.config).clone();
    config.check_tests = Some("echo no archive here; exit 7".to_string());
    let runner = LiveJobRunner::new(config);
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    runner.start_test(&job, 1, None).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    // The branch's build, then the base run's own.
    assert_eq!(fs::read_to_string(&builds).unwrap(), "building\nbuilding\n");
    let base =
        fs::read_to_string(setup.root.join(format!("state/{KEY}-test-base/stdout"))).unwrap();
    assert!(base.contains("built "), "{base}");
    assert!(!base.contains("no archive here"), "{base}");
}

/// A failed build ends the check: no rerun, nothing waits for tests, and
/// the archive's directory is dropped.
#[test]
fn a_failed_build_alone_ends_the_check_with_no_rerun() {
    let setup = Setup::new("phase-build-fails");
    let (runner, spec) = build_alone(&setup, "echo broken; exit 3", "exit 4");
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert!(!runner.awaits_test(&job));
    assert!(!setup.root.join(format!("state/{KEY}-rerun")).exists());
    assert!(!archive(&setup).exists());
}

/// The tests the ticket's last failed check named reach the check's command
/// as `YARD_FAILED_FIRST`, one per line, for it to run first.
#[test]
fn a_check_gets_the_tests_that_failed_last_to_run_first() {
    let setup = Setup::new("phase-failed-first");
    let (runner, spec) = build_alone(
        &setup,
        "printf 'first: %s\\n' \"$YARD_FAILED_FIRST\"; echo built > {archive}",
        "exit 0",
    );
    let spec = JobSpec {
        build_only: false,
        failed_first: vec!["widgets::a".to_string(), "widgets::b".to_string()],
        compare_base: false,
        ..spec
    };
    let job = runner.start(KEY, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("first: widgets::a\nwidgets::b\n"), "{log}");
}
