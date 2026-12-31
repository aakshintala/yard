//! A split check on a worker host (ci-throughput.md section 5, D-874-1): the
//! build runs alone under the check's key, and yardd starts the test half in
//! a test slot of the same worker with the `test` call.

use super::*;
use crate::ports::git::Git;
use crate::types::CommitSha;

const KEY: &str = "t-1-check-1000-1";

/// The build ends alone and the worker says the check waits for its tests.
/// Once started, the tests run in test slot 1's own checkout from the build's
/// archive, the check is not over while they run, and its end and result are
/// the test job's.
#[test]
fn a_worker_runs_a_checks_tests_in_a_test_slot_after_its_build_ends_alone() {
    let go = crate::testing::temp_path("hand-off-go");
    let _ = fs::remove_file(&go);
    let lane = Lane::open_split(
        "hand-off",
        "unused",
        Some((
            "echo building; echo built > {archive}",
            &format!(
                "while [ ! -e '{}' ]; do sleep 0.05; done; \
                 test \"$(cat {{archive}})\" = built && echo \"tested in $(pwd -P)\"",
                go.display()
            ),
        )),
        FAKE_CLAUDE,
        false,
        None,
    );
    assert!(lane.jobs.splits_checks(), "the host's check splits");
    let worktree = lane.git.worktree("example/widgets", lane.ticket).unwrap();
    let head = crate::testing::command("git")
        .arg("-C")
        .arg(&worktree.path)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let head = String::from_utf8(head.stdout).unwrap().trim().to_string();
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: Some(CommitSha(head)),
        builds: None,
        ticket: lane.ticket,
        ticket_kind: TicketKind::Task,
        kind: JobKind::Check,
        worktree: worktree.path.clone(),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        token: None,
        lane: Default::default(),
        token_limit: None,
        slot: Some(1),
        build_only: true,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let job = lane.jobs.start(KEY, &spec).unwrap();
    let minute = Duration::from_secs(60);
    assert_eq!(
        lane.jobs.wait_for(&job, minute).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(lane.jobs.awaits_test(&job), "the check waits for its tests");
    assert_eq!(lane.jobs.test_slot_of(&job), None);

    lane.jobs.start_test(&job, 1, Some(2)).unwrap();
    assert!(!lane.jobs.awaits_test(&job));
    assert_eq!(lane.jobs.test_slot_of(&job), Some(1));
    // The build's end, which yardd took in, is not the check's: it goes on
    // while the tests run.
    assert_eq!(
        lane.jobs
            .wait_for(&job, Duration::from_millis(300))
            .unwrap(),
        None,
        "the check ended with its build"
    );

    fs::write(&go, "").unwrap();
    assert_eq!(
        lane.jobs.wait_for(&job, minute).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(lane.jobs.test_slot_of(&job), None);
    let log = fs::read_to_string(lane.jobs.result(&job).unwrap().log).unwrap();
    assert!(log.contains("tested in "), "{log}");
    assert!(log.contains("/test-1"), "the test slot's checkout: {log}");
    assert!(!log.contains("building"), "{log}");
    let test_dir = lane.state.join(format!("{KEY}-test"));
    assert!(
        !test_dir.join("base-wait").exists(),
        "test wait marker remains"
    );
    let runner = runner::Runner::new(worker_config(&lane.dir, "127.0.0.1:1", RIGHT));
    runner.remove(KEY).unwrap();
    assert!(!lane.state.join(KEY).exists());
    assert!(!test_dir.exists());
    let _ = fs::remove_file(&go);
}

/// An ended test half with a failed post-exit wait still releases both
/// markers, so the worker can remove the split check.
#[test]
fn a_split_check_whose_post_exit_wait_fails_can_be_removed() {
    let dir = temp_dir("split-wait-failed");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let parent = config.state.join(KEY);
    let test = config.state.join(format!("{KEY}-test"));
    for job in [&parent, &test] {
        fs::create_dir_all(job).unwrap();
        fs::write(job.join("kind"), "check").unwrap();
        let order = r#"{"kind":"check","worktree":"/","findings":[]}"#;
        fs::write(job.join("order.json"), order).unwrap();
        fs::write(job.join("lock"), "1").unwrap();
        fs::write(job.join("base-wait"), "").unwrap();
    }
    fs::write(parent.join("exit"), "0").unwrap();
    fs::write(test.join("exit"), "exit 1").unwrap();
    fs::write(test.join("stdout"), "failed\n").unwrap();
    // A non-directory at the rerun path prevents its setup after the test exits.
    fs::write(config.state.join(format!("{KEY}-test-rerun")), "blocked").unwrap();
    let runner = runner::Runner::new(config);
    let runner::Answer::Value(result) = runner.result(KEY).unwrap() else {
        panic!("result failed");
    };
    assert_eq!(result["state"], "failed");
    assert!(
        fs::read_to_string(test.join("stdout"))
            .unwrap()
            .contains("waiting on it after failed")
    );
    assert!(!parent.join("base-wait").exists());
    assert!(!test.join("base-wait").exists());
    runner.remove(KEY).unwrap();
    assert!(!parent.exists() && !test.exists());
}

/// A check whose own supervisor could not build the remover is an error to
/// yardd, not a failed check, so that the chief is alerted.
#[test]
fn a_checks_failed_remover_is_the_results_error() {
    let dir = temp_dir("remover-failed-result");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let job = config.state.join(KEY);
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("kind"), "check").unwrap();
    let order = r#"{"kind":"check","worktree":"/","findings":[]}"#;
    fs::write(job.join("order.json"), order).unwrap();
    fs::write(job.join("lock"), "1").unwrap();
    fs::write(job.join("exit"), "exit 127").unwrap();
    fs::write(job.join("remover-failed"), "").unwrap();
    let runner = runner::Runner::new(config);
    let error = runner.result(KEY).err().expect("an error, not a result");
    let failed = crate::values::redact::RemoverFailed.to_string();
    assert!(error.to_string().contains(&failed), "{error}");
}

/// On restart, an ended test half's marker alone causes the parent to be
/// watched again and both directories become removable.
#[test]
fn a_restarted_runner_finishes_a_split_checks_leftover_test_wait() {
    let dir = temp_dir("split-wait-restart");
    let config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    let parent = config.state.join(KEY);
    let test = config.state.join(format!("{KEY}-test"));
    for job in [&parent, &test] {
        fs::create_dir_all(job).unwrap();
        fs::write(job.join("kind"), "check").unwrap();
        fs::write(job.join("lock"), "1").unwrap();
        fs::write(job.join("exit"), "0").unwrap();
    }
    fs::write(test.join("base-wait"), "").unwrap();
    let runner = runner_for(&config);
    wait_until("the restarted check wait to finish", || {
        !test.join("base-wait").exists() && runner.lock_watching().is_empty()
    });
    runner.remove(KEY).unwrap();
    assert!(!parent.exists() && !test.exists());
}
