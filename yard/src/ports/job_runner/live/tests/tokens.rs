//! A job's lane token, `YARD_URL` and `YARD_CONFIG`: where each reaches and
//! where none does.

use super::*;

/// Account-bound jobs must reach their installed relay rather than the
/// service host's socket; legacy local account jobs still use `socket`.
#[test]
fn account_jobs_keep_their_installed_relay_url() {
    for (name, url, expected) in [
        (
            "relay",
            Some("unix:///run/yard-role-example/cli.sock"),
            "unix:///run/yard-role-example/cli.sock",
        ),
        ("local", None, "socket"),
    ] {
        let setup = Setup::new(name);
        let runner = LiveJobRunner::new(LiveConfig {
            sender_uid: Some(12001),
            url: url.map(str::to_string),
            ..setup.config()
        });
        setup.record("DONE", "Built.");
        let job = runner
            .start("t-3-build-1-1", &setup.spec(JobKind::Build))
            .unwrap();
        assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
        assert_eq!(
            fs::read_to_string(setup.bin("run-1.url")).unwrap(),
            expected
        );
        assert_eq!(
            fs::read_to_string(setup.bin("run-1.config")).unwrap(),
            "unset"
        );
    }
}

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

#[test]
fn activation_token_is_only_in_child_environment() {
    let setup = Setup::new("activation-token-private");
    let runner = setup.runner();
    setup.record("DONE", "Finished.");
    let token = "synthetic-role-token";
    let spec = JobSpec {
        kind: JobKind::Activation,
        activation: Some(super::super::super::ActivationJob {
            warm_up: false,
            command_output_max_chars: None,
            outputs: None,
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: token.to_string(),
            compact_window_tokens: 120_000,
            prompt_cache: None,
            role_tools: None,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let key = "t-0-activation-1000-9";
    // A worker receives the same order over its serialized launch protocol.
    let order = runner.prepare(&spec).unwrap();
    let wire = serde_json::to_string(&order).unwrap();
    let order: Order = serde_json::from_str(&wire).unwrap();
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(fs::read_to_string(setup.bin("run-1.token")).unwrap(), token);
    assert!(
        nowhere_under(&setup.job_dir(key), token),
        "role token persisted in the job directory"
    );
    assert!(setup.job_dir(key).join(TOKENED).exists());
    assert!(setup.runner().lost_token(key));
    let saved: Order =
        serde_json::from_str(&fs::read_to_string(setup.job_dir(key).join(ORDER)).unwrap()).unwrap();
    assert!(saved.token.is_none());
    assert!(!saved.env.iter().any(|(name, _)| name == "YARD_TOKEN"));
}

#[test]
fn activation_does_not_reuse_a_token_from_an_old_order() {
    let setup = Setup::new("activation-old-order");
    let runner = setup.runner();
    setup.record("DONE", "Finished.");
    let mut order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    order.kind = JobKind::Activation;
    order
        .env
        .push(("YARD_TOKEN".into(), "old-role-token".into()));
    let key = "t-0-activation-1000-9";
    runner.write_order(key, &order).unwrap();
    order.env.clear();
    let job = setup.runner().launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(
        fs::read_to_string(setup.bin("run-1.token")).unwrap(),
        "unset"
    );
    assert!(
        fs::read_to_string(setup.job_dir(key).join(ORDER))
            .unwrap()
            .contains("old-role-token")
    );
}

#[test]
fn activation_git_uses_its_role_token_without_changing_other_helpers() {
    use crate::service::actor::{Actor, hash, resolve_bearer};
    use crate::types::Timestamp;
    use std::io::Write;
    use std::process::Stdio;

    let setup = Setup::new("activation-git-helper");
    let (store, _) = crate::store::testing::store();
    let id = crate::store::testing::running_activation(&store, "surveyor");
    let token = "activation-secret";
    store
        .issue_activation_token(id, "surveyor", &hash(token), Timestamp(i64::MAX))
        .unwrap();
    let captured = setup.root.join("presented");
    let fake_yard = setup.root.join("yard-helper");
    fs::write(&fake_yard, format!(
        "#!/bin/sh\nprintf '%s' \"$YARD_TOKEN\" > '{}'\nprintf 'username=x-access-token\\npassword=github-token\\n'\n", captured.display())).unwrap();
    fs::set_permissions(&fake_yard, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = setup.config();
    config.yard = fake_yard;
    config.credential_config = Some(setup.root.join("yard.toml"));
    config.own_uid_sends = true;
    config.api_url = Some(Ok("http://127.0.0.1:7878".into()));
    let runner = LiveJobRunner::new(config);
    let mut order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    order.env = vec![("YARD_TOKEN".into(), token.into())];
    let activation = runner
        .model_command(JobKind::Activation, &setup.root, &order)
        .unwrap();
    let lane = runner
        .model_command(JobKind::Build, &setup.root, &order)
        .unwrap();
    let global = |command: &std::process::Command| -> PathBuf {
        command
            .get_envs()
            .find(|(key, _)| *key == "GIT_CONFIG_GLOBAL")
            .unwrap()
            .1
            .unwrap()
            .into()
    };
    let activation_config = fs::read_to_string(global(&activation)).unwrap();
    assert!(
        !activation_config.contains("--socket"),
        "{activation_config}"
    );
    let lane_config = fs::read_to_string(global(&lane)).unwrap();
    assert!(lane_config.contains("credential --socket"), "{lane_config}");
    let own_env = runner.git.env().unwrap();
    let own_config = own_env
        .iter()
        .find(|(name, _)| *name == "GIT_CONFIG_GLOBAL")
        .unwrap()
        .1
        .as_ref()
        .unwrap();
    assert!(
        fs::read_to_string(PathBuf::from(own_config))
            .unwrap()
            .contains("credential --socket")
    );
    assert!(
        !fs::read_to_string(global(&activation))
            .unwrap()
            .contains("--socket")
    );

    let init = crate::testing::command("git")
        .args(["init", "--quiet"])
        .current_dir(&setup.root)
        .status()
        .unwrap();
    assert!(init.success());
    let local = crate::testing::command("git")
        .args([
            "config",
            "--local",
            "--add",
            "credential.https://github.com.helper",
            "!false --socket",
        ])
        .current_dir(&setup.root)
        .status()
        .unwrap();
    assert!(local.success());
    let mut git = crate::testing::command("git");
    git.args(["credential", "fill"])
        .current_dir(&setup.root)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    for (key, value) in activation.get_envs() {
        if let Some(value) = value {
            git.env(key, value);
        }
    }
    let mut child = git.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"protocol=https\nhost=github.com\npath=o/r\n\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let presented = fs::read_to_string(captured).unwrap();
    let caller = resolve_bearer(&store, &presented, "test").unwrap().unwrap();
    assert_eq!(caller.actor, Actor::Identity("role:surveyor".into()));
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
            "case ${YARD_TOKEN-unset} in yard_lane_base) echo token=base;; unset) echo token=unset;; *) echo token=wrong;; esac\n\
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
        let want = match token {
            Some(_) => "token=base",
            None => "token=unset",
        };
        for dir in [key.to_string(), base_key(key)] {
            let log =
                fs::read_to_string(setup.root.join("state").join(dir).join("stdout")).unwrap();
            assert!(log.contains(want), "{log}");
        }
        let order = fs::read_to_string(setup.root.join("state").join(key).join(ORDER)).unwrap();
        assert!(!order.contains("yard_lane_base"), "{order}");
    }
}

/// A runner that restarted while a check ran has lost the check's lane token,
/// which is never on disk. It starts no rerun or base run with none: the
/// wait ends with the check wanting a token. Given a new one, in memory only,
/// the next wait runs both with it and collects the check's own result
/// (t-2330). A check launched with no token has nothing to lose.
#[test]
fn a_restarted_runner_reruns_a_check_only_once_it_has_a_new_token() {
    for (name, token) in [
        ("lane-token-restart", Some("yard_lane_gone")),
        ("lane-token-restart-none", None),
    ] {
        let setup = Setup::new(name);
        let lane = setup.repo();
        let mut config = setup.config();
        config.check = setup.script(
            "check.sh",
            "case ${YARD_TOKEN-unset} in yard_lane_gone) echo token=original;; yard_lane_new) echo token=new;; unset) echo token=unset;; *) echo token=wrong;; esac\n\
             echo 'test widgets::a ... FAILED'\n\
             exit 101\n",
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
        assert_eq!(
            restarted.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Failed)
        );
        let state = setup.root.join("state");
        let (rerun, base) = (state.join(rerun_key(key)), state.join(base_key(key)));
        let lost = |runner: &LiveJobRunner| match runner.result(&job).unwrap().output {
            JobOutput::Check {
                token_lost, failed, ..
            } => {
                assert_eq!(failed, vec!["widgets::a".to_string()]);
                token_lost
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(restarted.needs_token(&job), token.is_some());
        assert_eq!(lost(&restarted), token.is_some());
        if token.is_some() {
            assert!(!rerun.join("lock").exists(), "a rerun with no token");
            assert!(!base.join("lock").exists(), "a base run with no token");
            assert!(state.join(key).join(BASE_WAIT).exists(), "it is not over");
            restarted
                .give_token(&job, LaneToken("yard_lane_new".to_string()))
                .unwrap();
            assert!(!restarted.needs_token(&job));
            assert_eq!(
                restarted.wait_for(&job, wait::bound()).unwrap(),
                Some(JobState::Failed)
            );
            assert!(!lost(&restarted));
        }
        let want = match token {
            Some(_) => "token=new",
            None => "token=unset",
        };
        for dir in [&rerun, &base] {
            let log = fs::read_to_string(dir.join("stdout")).unwrap();
            assert!(log.contains(want), "{log}");
            assert!(!dir.join(BASE_WAIT).exists());
            for file in [ORDER, "lock"] {
                let text = fs::read_to_string(dir.join(file)).unwrap_or_default();
                assert!(!text.contains("yard_lane_"), "{text}");
            }
        }
        assert!(!state.join(key).join(BASE_WAIT).exists(), "it is over");
        assert!(restarted.tokens.lock().unwrap().is_empty());
    }
}

/// The runner restarts while a check's failing tests run on the base: that
/// run starts again, with a new token, whether it still runs or its
/// supervisor died. The check itself does not run again.
#[test]
fn a_base_run_interrupted_by_a_runner_restart_starts_again() {
    for (name, died) in [("base-run-restart", false), ("base-run-died", true)] {
        let setup = Setup::new(name);
        let lane = setup.repo();
        let runs = setup.root.join("runs");
        let mut config = setup.config();
        config.check = format!(
            "echo check >> '{}'; echo 'test widgets::a ... FAILED'; exit 101",
            runs.display()
        );
        // The first run of these is the rerun on the head; the second the
        // base's, which never ends; the third the base's again.
        config.check_tests = Some(format!(
            "echo tests >> '{runs}'; \
             if [ $(grep -c tests '{runs}') = 2 ]; then sleep 600; fi; \
             echo 'test widgets::a ... FAILED'; exit 101",
            runs = runs.display(),
        ));
        let key = "t-3-check-1-1";
        let spec = JobSpec {
            head: None,
            token: Some(LaneToken("yard_lane_gone".to_string())),
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let before = LiveJobRunner::new(config.clone());
        let job = before.start(key, &spec).unwrap();
        let until = Instant::now() + wait::bound();
        // Waits that do not block, and none once the base run's start is
        // under way: its result is left uncollected, as a wait that timed
        // out leaves it.
        let base_dir = setup.root.join("state").join(base_key(key));
        while !base_dir.exists() {
            assert!(Instant::now() < until, "the base run never started");
            assert_eq!(before.wait_for(&job, Duration::ZERO).unwrap(), None);
            thread::sleep(Duration::from_millis(10));
        }
        while fs::read_to_string(&runs).map_or(0, |runs| runs.lines().count()) < 3 {
            assert!(Instant::now() < until, "the base run never ran");
            thread::sleep(Duration::from_millis(10));
        }
        drop(before);
        let restarted = LiveJobRunner::new(config);
        if died {
            let base = base_key(key);
            let lock = fs::read_to_string(setup.root.join("state").join(&base).join("lock"));
            restarted
                .end(&base, &lock.unwrap(), "lost", "its supervisor died")
                .unwrap();
        }
        assert_eq!(
            restarted.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Failed)
        );
        assert!(restarted.needs_token(&job), "the new base run needs one");
        restarted
            .give_token(&job, LaneToken("yard_lane_new".to_string()))
            .unwrap();
        assert_eq!(
            restarted.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Failed)
        );
        let JobOutput::Check {
            failed_on_base,
            token_lost,
            ..
        } = restarted.result(&job).unwrap().output
        else {
            panic!("expected a check");
        };
        assert_eq!(failed_on_base, vec!["widgets::a".to_string()]);
        assert!(!token_lost);
        assert_eq!(
            fs::read_to_string(&runs).unwrap(),
            "check\ntests\ntests\ntests\n"
        );
    }
}

/// A check whose order is gone after a restart is lost, even one that passed.
#[test]
fn a_passed_check_with_no_order_is_lost() {
    let setup = Setup::new("check-order-gone");
    let mut config = setup.config();
    config.check = "true".to_string();
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        head: None,
        worktree: setup.repo(),
        ..setup.spec(JobKind::Check)
    };
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    fs::remove_file(setup.root.join("state").join(key).join(ORDER)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(runner.result(&job).unwrap().output, JobOutput::lost_check());
}

/// An order another build of yard wrote, which this one cannot read, makes
/// the check lost, to run again, and never a failure of the change.
#[test]
fn a_check_whose_order_cannot_be_read_is_lost_and_not_failed() {
    let setup = Setup::new("check-order-unread");
    let mut config = setup.config();
    config.check = "echo 'test widgets::a ... FAILED'; exit 101".to_string();
    let key = "t-3-check-1-1";
    let job = LiveJobRunner::new(config.clone())
        .start(key, &setup.spec(JobKind::Check))
        .unwrap();
    fs::write(
        setup.root.join("state").join(key).join(ORDER),
        "{\"of\": \"another build\"}",
    )
    .unwrap();
    let restarted = LiveJobRunner::new(config);
    assert_eq!(
        restarted.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let output = restarted.result(&job).unwrap().output;
    let JobOutput::Check { exit, failed, .. } = output else {
        panic!("expected a check: {output:?}");
    };
    assert_eq!((exit.as_str(), failed.len()), ("lost", 0));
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
    config.check = setup.script(
        "check.sh",
        "test \"$YARD_TOKEN\" = yard_lane_check && printf 'token=present'",
    );
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Check);
    spec.token = Some(LaneToken("yard_lane_check".to_string()));
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("token=present"), "{log}");
    let order = fs::read_to_string(setup.root.join("state/t-3-check-1-1").join(ORDER)).unwrap();
    assert!(!order.contains("yard_lane_check"), "{order}");
}
