//! The host's `test_threads` as a job's `RUST_TEST_THREADS`
//! (`docs/design/worker.md`, section 6c).

use super::*;

/// A lane's model job runs with the host's `test_threads` as
/// `RUST_TEST_THREADS`, over a value its order brings; a check run by the
/// same runner gets none, so it keeps full parallelism (worker.md section
/// 6c).
#[test]
fn a_model_job_gets_the_hosts_test_threads_and_a_check_does_not() {
    let setup = Setup::new("test-threads");
    let mut config = setup.config();
    config.test_threads = 4;
    config.check = "printf 'threads=%s' \"${RUST_TEST_THREADS-unset}\"".to_string();
    let runner = LiveJobRunner::new(config.clone());
    setup.record("DONE", "Built it.");
    let mut order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    order
        .env
        .push(("RUST_TEST_THREADS".to_string(), "11".to_string()));
    let job = runner.launch("t-3-build-1-1", &order).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(fs::read_to_string(setup.bin("run-1.threads")).unwrap(), "4");

    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("threads=unset"), "{log}");

    // 0 sets nothing: the order's own value reaches the job.
    config.test_threads = 0;
    let runner = LiveJobRunner::new(config);
    let job = runner.launch("t-3-build-1-2", &order).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(
        fs::read_to_string(setup.bin("run-2.threads")).unwrap(),
        "11"
    );
}

/// A role's activation is not a lane's job: the host's `test_threads` is
/// not set for it, so the value its order carries (which stands in for
/// whatever the environment gave it) reaches it as it is.
#[test]
fn an_activation_does_not_get_the_hosts_test_threads() {
    let setup = Setup::new("test-threads-activation");
    let mut config = setup.config();
    config.test_threads = 37;
    let runner = LiveJobRunner::new(config);
    setup.record("DONE", "Closed the topic.");
    let spec = JobSpec {
        models: None,
        head: None,
        kind: JobKind::Activation,
        activation: Some(crate::ports::job_runner::ActivationJob {
            warm_up: false,
            command_output_max_chars: None,
            outputs: None,
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 150_000,
            prompt_cache: None,
            role_tools: None,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let mut order = runner.prepare(&spec).unwrap();
    order
        .env
        .push(("RUST_TEST_THREADS".to_string(), "11".to_string()));
    let job = runner.launch("t-0-activation-1000-9", &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(
        fs::read_to_string(setup.bin("run-1.threads")).unwrap(),
        "11"
    );
}

/// A `RUST_TEST_THREADS` the repo's `check_env` names keeps the host's
/// `test_threads` off a model job: a value is set as given, and a bare
/// inherit passes on the runner's own value, or leaves the job's as it is
/// when the runner has none. Without such an entry, a value in the
/// runner's own environment does not win either: the job gets the host's
/// (worker.md section 6c).
#[test]
fn a_test_threads_the_repos_check_env_names_wins_over_the_hosts() {
    let setup = Setup::new("test-threads-named");
    let mut config = setup.config();
    config.test_threads = 4;
    config.check_env = vec!["CI".to_string(), "RUST_TEST_THREADS=7".to_string()];
    let runner = LiveJobRunner::new(config.clone());
    setup.record("DONE", "Built it.");
    let order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    assert_eq!(order.thread_env, ["RUST_TEST_THREADS=7"]);
    let job = runner.launch("t-3-build-1-1", &order).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(fs::read_to_string(setup.bin("run-1.threads")).unwrap(), "7");

    // A bare inherit: the job gets the worker's own value, 5, over the
    // order's 11 and the host's 9973.
    config.test_threads = 9973;
    config.check_env = vec!["RUST_TEST_THREADS".to_string()];
    let own: fn(&str) -> Option<OsString> =
        |name| (name == "RUST_TEST_THREADS").then(|| "5".into());
    let runner = LiveJobRunner::new(config.clone()).with_own_env(own);
    let mut order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    assert_eq!(order.thread_env, ["RUST_TEST_THREADS"]);
    order
        .env
        .push(("RUST_TEST_THREADS".to_string(), "11".to_string()));
    let job = runner.launch("t-3-build-1-2", &order).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(fs::read_to_string(setup.bin("run-2.threads")).unwrap(), "5");

    // A bare inherit the worker has no value for sets nothing: the order's
    // 11 stays.
    let runner = LiveJobRunner::new(config.clone()).with_own_env(|_| None);
    let job = runner.launch("t-3-build-1-3", &order).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(
        fs::read_to_string(setup.bin("run-3.threads")).unwrap(),
        "11"
    );

    // No entry names it: the host's 4 wins over a worker value of 5.
    config.test_threads = 4;
    config.check_env = vec!["CI".to_string()];
    let runner = LiveJobRunner::new(config).with_own_env(own);
    let order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    assert!(order.thread_env.is_empty());
    let job = runner.launch("t-3-build-1-4", &order).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(fs::read_to_string(setup.bin("run-4.threads")).unwrap(), "4");
}

/// A bare `RUST_TEST_THREADS` entry passes on the worker's own value, exactly,
/// and sets nothing when the worker has none; an assignment is as given, even
/// empty.
#[test]
fn a_bare_test_threads_entry_inherits_the_workers_own_value() {
    let path = std::ffi::OsString::from("/pinned");
    let own = |name: &str| (name == "RUST_TEST_THREADS").then(|| "6".into());
    let values = check_env_values_from(["RUST_TEST_THREADS"].into_iter(), &path, own);
    assert_eq!(
        values,
        [("RUST_TEST_THREADS", std::ffi::OsString::from("6"))]
    );
    let values = check_env_values_from(["RUST_TEST_THREADS"].into_iter(), &path, |_| None);
    assert!(values.is_empty());
    let values = check_env_values_from(["RUST_TEST_THREADS="].into_iter(), &path, own);
    assert_eq!(values, [("RUST_TEST_THREADS", std::ffi::OsString::new())]);
}
