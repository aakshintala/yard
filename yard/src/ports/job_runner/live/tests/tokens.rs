//! A job's lane token, `YARD_URL` and `YARD_CONFIG`: where each reaches and
//! where none does.

use super::*;

/// A model job gets its lane token as `YARD_TOKEN`, and the job dir never
/// holds it; a job with no token has no `YARD_TOKEN`.
#[test]
fn a_model_job_gets_its_lane_token_in_its_environment_only() {
    let setup = Setup::new("lane-token-model");
    let runner = setup.runner();
    setup.record("DONE", "Looked.\n");
    let mut spec = setup.spec(JobKind::Review);
    spec.token = Some(LaneToken("yard_lane_secret".to_string()));
    let job = runner.start("t-3-review-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(
        fs::read_to_string(setup.bin("run-1.token")).unwrap(),
        "yard_lane_secret"
    );
    assert!(nowhere_under(&setup.root.join("state"), "yard_lane_secret"));
    assert!(!format!("{spec:?}").contains("yard_lane_secret"));
    // Nothing in memory keeps a model job's token once it has ended.
    assert!(runner.tokens.lock().unwrap().is_empty());

    let job = runner
        .start("t-3-review-1-2", &setup.spec(JobKind::Review))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(
        fs::read_to_string(setup.bin("run-2.token")).unwrap(),
        "unset"
    );
}

/// What [`in_process_job_gets_yard_url_and_no_yard_config`] sets in the
/// child it starts: the `YARD_CONFIG` a `yardd` would have in its own
/// environment.
const YARD_CONFIG_CHILD: &str = "YARD_TEST_RUNNER_YARD_CONFIG_CHILD";

/// A model job and an activation started in process reach `yardd` at its
/// network API (`YARD_URL`) and are never given a `YARD_CONFIG`, though the
/// runner's own environment holds one: with it, the job's `yard` would reach
/// the socket, where `yardd`'s own user is admin. The environment is
/// process-wide and tests run in threads, so the runner runs in a process
/// of its own: this test starts the test binary on
/// [`in_process_jobs_under_a_yard_config`] with `YARD_CONFIG` set.
#[test]
fn in_process_job_gets_yard_url_and_no_yard_config() {
    let exe = std::env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let child = format!("{module}::in_process_jobs_under_a_yard_config");
    let out = crate::testing::command(&exe)
        .args(["--exact", child.as_str(), "--test-threads=1"])
        .env(YARD_CONFIG_CHILD, "1")
        .env("YARD_CONFIG", "/etc/yard/yard.toml")
        .env(
            crate::testing::YARD_TEST_BINARY,
            crate::testing::handed(yard_binary()),
        )
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("1 passed"), "the child ran nothing: {text}");
}

/// The child of the test above. Without [`YARD_CONFIG_CHILD`] it passes at
/// once.
#[test]
fn in_process_jobs_under_a_yard_config() {
    // hermetic: the test above sets both for this child.
    if std::env::var_os(YARD_CONFIG_CHILD).is_none() {
        return;
    }
    assert_eq!(
        // hermetic: set by the test above.
        std::env::var_os("YARD_CONFIG").as_deref(),
        Some(std::ffi::OsStr::new("/etc/yard/yard.toml"))
    );
    let setup = Setup::new("in-process-url");
    let url = "http://127.0.0.1:7878";
    let runner = LiveJobRunner::new(LiveConfig {
        api_url: Some(Ok(url.to_string())),
        ..setup.config()
    });
    setup.record("DONE", "Built.");
    let mut spec = setup.spec(JobKind::Build);
    spec.token = Some(LaneToken("yard_lane_inprocess".to_string()));
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);

    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 150_000,
            permission_wait_secs: None,
            auto_mode_settings: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let job = runner.start("t-0-activation-1000-9", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    for (n, token) in [(1, "yard_lane_inprocess"), (2, "role-token-for-9")] {
        let read = |what: &str| fs::read_to_string(setup.bin(&format!("run-{n}.{what}"))).unwrap();
        assert_eq!(read("token"), token);
        assert_eq!(read("url"), url, "run {n}");
        assert_eq!(read("config"), "unset", "run {n}");
    }
}

/// With no address for `yardd`'s network API in the config, a job that
/// carries a token does not start: its `yard` would otherwise reach the
/// socket as admin. The refusal names the settings that are missing, and
/// nothing of the job is left behind. A job with no token starts as before.
#[test]
fn a_job_with_a_token_does_not_start_when_the_config_gives_no_api_address() {
    let setup = Setup::new("no-api-url");
    let runner = LiveJobRunner::new(LiveConfig {
        api_url: Some(Err(crate::config::NO_JOB_API_URL.to_string())),
        ..setup.config()
    });
    setup.record("DONE", "Built.");
    let mut spec = setup.spec(JobKind::Build);
    spec.token = Some(LaneToken("yard_lane_nourl".to_string()));
    let error = runner
        .start("t-3-build-1-1", &spec)
        .unwrap_err()
        .to_string();
    assert!(error.contains("[client] url"), "{error}");
    assert!(error.contains("[console] listen"), "{error}");
    assert!(!setup.root.join("state/t-3-build-1-1").exists());
    assert_eq!(setup.runs(), 0);

    let activation = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 150_000,
            permission_wait_secs: None,
            auto_mode_settings: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let error = runner
        .start("t-0-activation-1000-9", &activation)
        .unwrap_err()
        .to_string();
    assert!(error.contains("[console] listen"), "{error}");
    assert_eq!(setup.runs(), 0);

    let job = runner
        .start("t-3-build-1-2", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(setup.runs(), 1);
}

/// A failed check's base run gets the check's lane token, and the order
/// on disk never holds it. A check with no token has none in its base run either.
#[test]
fn a_base_run_gets_the_lane_token_of_its_check_in_its_environment_only() {
    for (name, token) in [
        ("lane-token-base", Some("yard_lane_base")),
        ("lane-token-base-none", None),
    ] {
        let setup = Setup::new(name);
        let lane = setup.repo();
        let mut config = setup.config();
        config.check = setup.script(
            "check.sh",
            "echo \"token=${YARD_TOKEN-unset}\"\n\
             echo 'test widgets::a ... FAILED'\n\
             exit 101\n",
        );
        config.check_tests = Some(config.check.clone());
        let runner = LiveJobRunner::new(config);
        let key = "t-3-check-1-1";
        let spec = JobSpec {
            models: None,
            head: None,
            token: token.map(|token| LaneToken(token.to_string())),
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let job = runner.start(key, &spec).unwrap();
        assert_eq!(
            runner.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Failed)
        );
        let want = format!("token={}", token.unwrap_or("unset"));
        for dir in [key.to_string(), base_key(key)] {
            let log =
                fs::read_to_string(setup.root.join("state").join(dir).join("stdout")).unwrap();
            assert!(log.contains(&want), "{log}");
        }
        let order = fs::read_to_string(setup.root.join("state").join(key).join(ORDER)).unwrap();
        assert!(!order.contains("yard_lane_base"), "{order}");
    }
}

/// A runner that restarted while a check ran has lost the check's lane token,
/// which is never on disk. It starts no base run, which would run with none
/// and could fail to authenticate: the check fails marked `token_lost`, so
/// the conductor runs it again with a fresh token (D-497-1). A check
/// launched with no token has nothing to lose, and its base run starts.
#[test]
fn a_restarted_runner_starts_no_base_run_for_a_check_whose_token_it_lost() {
    for (name, token, lost) in [
        ("lane-token-restart", Some("yard_lane_gone"), true),
        ("lane-token-restart-none", None, false),
    ] {
        let setup = Setup::new(name);
        let lane = setup.repo();
        let mut config = setup.config();
        config.check = setup.script(
            "check.sh",
            "echo 'test widgets::a ... FAILED'
             exit 101
",
        );
        config.check_tests = Some(config.check.clone());
        let key = "t-3-check-1-1";
        let spec = JobSpec {
            models: None,
            head: None,
            token: token.map(|token| LaneToken(token.to_string())),
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let job = LiveJobRunner::new(config.clone())
            .start(key, &spec)
            .unwrap();
        // A new runner: the first one's memory is gone.
        let restarted = LiveJobRunner::new(config);
        let waited = restarted.wait_for(&job, wait::bound());
        let base = setup.root.join("state").join(base_key(key));
        match lost {
            true => {
                assert_eq!(waited.unwrap(), Some(JobState::Failed));
                assert!(!base.join("lock").exists());
                // The rerun is stopped before it starts, not an error that
                // hides the check's own failure.
                let rerun = setup.root.join("state").join(rerun_key(key));
                assert!(!rerun.join("stdout").exists());
                assert_eq!(
                    fs::read_to_string(rerun.join("exit")).unwrap().trim(),
                    "stopped"
                );
            }
            false => {
                assert_eq!(waited.unwrap(), Some(JobState::Failed));
                assert!(base.join("lock").exists());
            }
        }
        match restarted.result(&job).unwrap().output {
            JobOutput::Check {
                token_lost, failed, ..
            } => {
                assert_eq!(token_lost, lost);
                assert_eq!(failed, vec!["widgets::a".to_string()]);
            }
            other => panic!("{other:?}"),
        }
    }
}

/// t-497: a wait on a failed check whose lane token a restart lost must not
/// be an error. Today `start_base` returns `Err` on every wait, so each pass
/// that waits on the check fails again (D-497-1: recover, never error).
#[test]
fn a_wait_on_a_check_whose_token_a_restart_lost_is_not_an_error() {
    let setup = Setup::new("lane-token-restart-no-error");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script("check.sh", "echo 'test widgets::a ... FAILED'\nexit 101\n");
    config.check_tests = Some(config.check.clone());
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        head: None,
        token: Some(LaneToken("yard_lane_gone".to_string())),
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = LiveJobRunner::new(config.clone())
        .start(key, &spec)
        .unwrap();
    let restarted = LiveJobRunner::new(config);
    for pass in 1..=2 {
        let waited = restarted.wait_for(&job, wait::bound());
        assert!(waited.is_ok(), "pass {pass} errored: {waited:?}");
    }
}

/// A check runs with a cleared environment, and its lane token is put back
/// in it; the job dir never holds the token.
#[test]
fn a_check_gets_its_lane_token_in_its_environment_only() {
    let setup = Setup::new("lane-token-check");
    let mut config = setup.config();
    config.check = "printf 'token=%s' \"$YARD_TOKEN\"".to_string();
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Check);
    spec.token = Some(LaneToken("yard_lane_check".to_string()));
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("token=yard_lane_check"), "{log}");
    let order = fs::read_to_string(setup.root.join("state/t-3-check-1-1").join(ORDER)).unwrap();
    assert!(!order.contains("yard_lane_check"), "{order}");
}
