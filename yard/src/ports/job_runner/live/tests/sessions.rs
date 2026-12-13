use super::*;

/// #181: a model job whose harness never ends is stopped at the timeout
/// its order carries and fails, so the conductor parks the ticket. A
/// worker's runner sets no timeout of its own and still holds the job to the
/// order's.
#[test]
fn a_model_job_past_its_timeout_is_cancelled_and_fails() {
    let setup = Setup::new("job-timeout");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut config = setup.config();
    config.job_timeout = Some(MINUTE);
    let order = LiveJobRunner::new(config)
        .prepare(&setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(order.job_timeout_ms, Some(60_000));
    let worker = setup.runner();
    let key = "t-3-build-1-1";
    let job = worker.launch(key, &order).unwrap();
    wait_for_file(&setup.bin("claude-1.stdin"));

    // Within the limit it runs on.
    let short = Duration::from_millis(10);
    assert_eq!(worker.wait_for(&job, short).unwrap(), None);
    assert!(!setup.job_dir(key).join("exit").exists());

    started_ago(&setup, key, 2 * MINUTE);
    assert_eq!(
        worker.wait_for(&job, short).unwrap(),
        Some(JobState::Failed)
    );
    assert!(setup.job_dir(key).join("exit").exists());
    assert_eq!(
        worker.wait_for(&job, short).unwrap(),
        Some(JobState::Failed)
    );
    let result = worker.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
    let log = fs::read_to_string(&result.log).unwrap();
    assert!(log.contains("ran past its timeout of 60 s"), "{log}");
}

/// Verify finding: a job that ended well within its limit keeps its end,
/// however late a waiter first sees it, as after a restart.
#[test]
fn a_model_job_that_ended_within_its_limit_keeps_its_end_however_late_it_is_seen() {
    let setup = Setup::new("job-timeout-ended");
    setup.record("DONE", "Done.");
    let mut config = setup.config();
    config.job_timeout = Some(MINUTE);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    // The supervisor saw the job end within its limit and has gone.
    let lock = fs::read_to_string(setup.root.join(format!("state/{key}/lock"))).unwrap();
    let pid = lock.split_whitespace().next().unwrap().parse().unwrap();
    assert!(
        super::super::wait_gone(pid, wait::bound()).unwrap(),
        "the supervisor did not end"
    );
    started_ago(&setup, key, 2 * MINUTE);

    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(!setup.job_dir(key).join("timeout").exists());
}

/// Review finding: the supervisor holds the job to its limit with no waiter
/// at all, as while the conductor is down.
#[test]
fn the_supervisor_cancels_a_model_job_past_its_limit_with_nobody_waiting() {
    // Nobody waits: the supervisor stops the held harness at the limit. The
    // limit counts from before the harness runs, so on a loaded host it can
    // pass before the stub writes its stdin, and that job proves nothing
    // about stopping a running harness. Such a job is tried again in a fresh
    // setup (so a late write of the first cannot count for the next), up to a
    // few times; the checks below run only on a job whose harness started.
    let key = "t-3-build-1-1";
    let mut tried = None;
    for _ in 0..4 {
        let setup = Setup::new("job-timeout-unwatched");
        setup.record("DONE", "Done.");
        fs::write(setup.bin("claude.hold"), "").unwrap();
        let mut config = setup.config();
        config.job_timeout = Some(Duration::from_secs(10));
        let runner = LiveJobRunner::new(config);
        let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
        wait_for_file(&setup.job_dir(key).join("exit"));
        if setup.bin("claude-1.stdin").exists() {
            tried = Some((setup, runner, job));
            break;
        }
    }
    let (setup, runner, job) =
        tried.expect("the harness never started before the limit in 4 tries");
    assert!(setup.job_dir(key).join("timeout").exists());
    assert_eq!(
        fs::read_to_string(setup.job_dir(key).join("exit")).unwrap(),
        "timeout"
    );
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("ran past its timeout of 10 s"), "{log}");
}

/// H2: the `no_block` retry resumes the first job's harness session with
/// the short ask, as a new job under its own key. A job with no session to
/// resume fails the resume before any job dir exists, so the fresh start under
/// that key starts a new session.
#[test]
fn a_resume_continues_the_first_jobs_harness_session() {
    let setup = Setup::new("resume");
    let runner = setup.runner();
    setup.record("DONE", "I read the diff and found nothing.\n");
    let spec = setup.spec(JobKind::Review);

    let first = runner.start("t-3-review-1-1", &spec).unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert!(runner.can_resume(&first));

    setup.record("DONE", "Recorded it.\n");
    let second = runner
        .resume("t-3-review-1-2", &first, &spec, "Reply with the block.")
        .unwrap();
    assert_eq!(second, JobHandle("t-3-review-1-2".to_string()));
    wait_for_file(&setup.root.join("state/t-3-review-1-2/exit"));
    let argv = fs::read_to_string(setup.bin("claude-2.argv")).unwrap();
    assert!(argv.contains("--resume\nsession-1\n"), "{argv}");
    assert!(argv.contains("--model\nexample/reviewer\n"), "{argv}");
    let stdin = fs::read_to_string(setup.bin("claude-2.stdin")).unwrap();
    assert!(stdin.contains("Reply with the block."), "{stdin}");
    let prompt = setup.root.join("state/t-3-review-1-2/prompt.md");
    assert_eq!(fs::read_to_string(prompt).unwrap(), "Reply with the block.");
    assert_eq!(
        runner.wait_for(&second, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(runner.result(&second).unwrap().output, JobOutput::None);

    // A job that never started has no session: the resume fails and leaves no
    // job dir, so a start under the same key is a fresh session.
    let gone = JobHandle("t-3-review-1-7".to_string());
    assert!(!runner.can_resume(&gone));
    assert!(
        runner
            .resume("t-3-review-1-8", &gone, &spec, "ask")
            .is_err()
    );
    assert!(!setup.root.join("state/t-3-review-1-8").exists());
    runner.start("t-3-review-1-8", &spec).unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-8/exit"));
    let argv = fs::read_to_string(setup.bin("claude-3.argv")).unwrap();
    assert!(!argv.contains("--resume"), "{argv}");
    assert!(argv.contains("--session-id\n"), "{argv}");
}

/// A reviewer now reports an unsettled behaviour as a `spec_gap` finding with
/// no `UNDECIDED:` prefix. Until RR4 the fix and verify briefs treat it as an
/// undecided finding, so a fix proposes a doc line and a verify holds a
/// user-visible one for surveyor.
#[test]
fn the_fix_and_verify_briefs_treat_a_spec_gap_finding_as_undecided() {
    for name in ["fix.md", "verify.md"] {
        let brief = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("briefs")
                .join(name),
        )
        .unwrap();
        assert!(
            brief.contains("UNDECIDED") && brief.contains("`spec_gap`"),
            "{name}"
        );
    }
}

/// `docs/design/pipeline.md`, P2: the build brief ends through `yard job
/// end` with its three outcomes and asks for no `STATUS:` line.
#[test]
fn the_build_brief_ends_through_the_tool() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/build.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains("`yard job end <outcome> --form <file>`"));
    for outcome in ["`done`", "`question`", "`blocked`"] {
        assert!(brief.contains(outcome), "{outcome}");
    }
    for field in ["`changed`", "`check`", "`left_out`", "`weakened`"] {
        assert!(brief.contains(field), "{field}");
    }
    assert!(!brief.contains("STATUS:"));
}

/// `docs/design/pipeline.md` section 5: the build and fix briefs ask for only
/// the tests of the changed code and leave the whole suite to the local check
/// and CI.
#[test]
fn the_build_and_fix_briefs_ask_for_only_the_changed_code_s_tests() {
    for name in ["build", "fix"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("briefs/{name}.md"));
        let brief = fs::read_to_string(path).unwrap();
        assert!(
            brief.contains("Run only the tests for the code you changed"),
            "{name}"
        );
        assert!(
            brief.contains(
                "The whole suite runs on main after merge, not before: the tests you run are the only tests this change gets before it merges. Do not run the whole suite."
            ),
            "{name}"
        );
        assert!(!brief.contains("CI run after you finish"), "{name}");
        // t-553: the handoff's `check`, which becomes the PR body's How to
        // check, names each test run and the test for new behaviour, and a
        // test that also fails on main is named, not fixed.
        for part in [
            "New behaviour gets a new or changed test.",
            "If a test for your change also fails on main, say so in `check` and do not try to fix it.",
            "It names each test you ran, with its command and result, and the test for any new behaviour",
            "or fail only in a test that also fails on main, named in `check`.",
        ] {
            assert!(brief.contains(part), "{name}: {part}");
        }
        for part in [
            "as evidence it works",
            "one test file or one named test",
            "When you change a test file, run every test in that file, not a filtered subset.",
        ] {
            assert!(brief.contains(part), "{name}: {part}");
        }
        assert!(!brief.contains("runs the full suite"), "{name}");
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
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 150_000,
            permission_wait_secs: None,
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

/// A host that refuses a harness starts no job on it, and its pick passes
/// the harness's entries over.
#[test]
fn a_refused_harness_runs_no_job() {
    {
        let setup = Setup::new("refused");
        let runner = LiveJobRunner::new(setup.harnessed(&["claude"]));
        let spec = setup.spec(JobKind::Build);
        let pick = runner.pick(&spec).unwrap();
        assert_eq!(pick.chosen, None);
        assert_eq!(
            pick.skipped,
            vec![(
                "example/builder".to_string(),
                "this host refuses harness claude".to_string()
            )]
        );
        let error = runner.start("t-3-build-1-1", &spec).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("this host refuses harness claude"),
            "{error}"
        );
        assert_eq!(setup.runs(), 0);

        // An order prepared where nothing is refused is refused at launch.
        let order = LiveJobRunner::new(setup.harnessed(&[]))
            .prepare(&spec)
            .unwrap();
        assert_eq!(order.harness.as_ref().unwrap().name, "claude");
        let error = runner.launch("t-3-build-1-2", &order).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("this host refuses harness claude"),
            "{error}"
        );
        assert!(!setup.job_dir("t-3-build-1-2").exists());
        assert_eq!(setup.runs(), 0);
    }
}

/// Refusing another harness leaves this one's jobs alone, and a check
/// never has a harness to refuse.
#[test]
fn a_host_refusing_another_harness_runs_this_one() {
    let setup = Setup::new("other");
    setup.record("DONE", "built");
    let runner = LiveJobRunner::new(setup.harnessed(&["codex"]));
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
}

/// `yard supervise` holds the harness itself, and the job dir gets the
/// session, the events and the record.
#[test]
fn a_builtin_job_is_held_by_the_supervisor() {
    let setup = Setup::new("builtin");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);

    let env = fs::read_to_string(setup.bin("claude-1.env")).unwrap();
    assert_eq!(env, format!("{key} {key}"));
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(argv.contains("--model\nexample/builder\n"), "{argv}");
    assert!(!argv.contains("--effort"), "{argv}");
    let stdin = fs::read_to_string(setup.bin("claude-1.stdin")).unwrap();
    assert!(stdin.contains("STATUS: NEEDS_CONTEXT."), "{stdin}");

    let dir = setup.job_dir(key);
    let session = "4aa8b2ac-3012-4e9c-aa62-f2bdd8cde647";
    assert_eq!(fs::read_to_string(dir.join("session")).unwrap(), session);
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let kinds: Vec<String> = events
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["kind"].to_string())
        .collect();
    assert_eq!(
        kinds,
        [
            "\"told\"",
            "\"usage\"",
            "\"tool\"",
            "\"said\"",
            "\"usage\"",
            "\"end\""
        ]
    );
    let lines: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        lines[0]["text"]
            .as_str()
            .unwrap()
            .contains("STATUS: NEEDS_CONTEXT.")
    );
    assert_eq!(lines[2]["name"], "Bash");
    assert_eq!(lines[2]["result"], "hello-yard");
    assert_eq!(lines[3]["text"], "hello-yard\n\nSTATUS: DONE");
    assert_eq!(lines[5]["status"], "DONE");

    let result = runner.result(&job).unwrap();
    assert_eq!(result.tokens, Some(100));
    assert_eq!(
        result.usage,
        Usage {
            input_tokens: Some(4),
            output_tokens: Some(96),
            cache_read_tokens: Some(37_766),
            cache_write_tokens: Some(20_197),
            cost_usd: Some(0.00446546),
            cost_estimated: Some(false),
            session_id: Some(session.to_string()),
            harness: Some("claude".to_string()),
            harness_version: Some("2.1.337".to_string()),
            model_reported: Some("claude-haiku-5-5".to_string()),
            retries: Some(0),
            sends_refused: Some(0),
            // No compaction; the last turn's input, cache read and write.
            compactions: Some(0),
            last_context: Some(30_094),
            ..Usage::default()
        }
    );
    assert!(runner.can_resume(&job));

    // The resume continues the session and counts only its own turns.
    fs::write(setup.bin("claude.stdout"), recorded("resumed.stdout")).unwrap();
    let next = runner
        .resume("t-3-build-1-2", &job, &setup.spec(JobKind::Build), "go on")
        .unwrap();
    assert_eq!(
        runner.wait_for(&next, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let argv = fs::read_to_string(setup.bin("claude-2.argv")).unwrap();
    assert!(argv.contains(&format!("--resume\n{session}\n")), "{argv}");
    let usage = runner.result(&next).unwrap().usage;
    assert_eq!(
        (usage.input_tokens, usage.output_tokens, usage.cost_usd),
        (Some(2), Some(16), Some(0.00043372))
    );
}

/// The idle watchdog kills a harness that went quiet after its closing text
/// began, and the job fails with the note the conductor reads: a handoff
/// recorded before the kill is what then decides the job
/// (`tests/job_end.rs`, which scripts this very note).
#[test]
fn the_idle_watchdog_kills_a_quiet_harness_and_ends_the_job_failed_with_its_note() {
    let setup = Setup::new("idle-watchdog");
    let line = |value: serde_json::Value| value.to_string() + "\n";
    let mut stream = line(serde_json::json!({"type": "system", "subtype": "init",
        "session_id": "s-1", "model": "m", "claude_code_version": "1"}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m1",
        "content": [{"type": "text", "text": "Writing my closing text."}]}}),
    );
    fs::write(setup.bin("claude.stdout"), stream).unwrap();
    // The stand-in then holds, writing nothing, until it is killed.
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut config = setup.harnessed(&[]);
    config.harness.idle_secs = 1;
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(
        stderr.contains("yard: the harness gave no output for 1 s and was stopped"),
        "{stderr}"
    );
}

/// parks.md section 1: a harness process killed with no result line, while
/// its supervisor survives, is a cut job. One that exits clean with no
/// result line, and one that reported an error, are not.
#[test]
fn a_killed_harness_is_a_cut_job_and_a_reported_error_is_not() {
    let cut_of = |name: &str, stdout: &str, stderr: &str, exit: &str| {
        let setup = Setup::new(name);
        fs::write(setup.bin("claude.stdout"), stdout).unwrap();
        fs::write(setup.bin("claude.stderr"), stderr).unwrap();
        fs::write(setup.bin("claude.exit"), exit).unwrap();
        let runner = LiveJobRunner::new(setup.harnessed(&[]));
        let job = runner
            .start("t-3-build-1-1", &setup.spec(JobKind::Build))
            .unwrap();
        assert_eq!(
            runner.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Failed)
        );
        runner.result(&job).unwrap().cut
    };
    assert!(cut_of("cut-killed", "not a stream line\n", "", "137"));
    assert!(!cut_of("cut-clean", "not a stream line\n", "", "0"));
    assert!(!cut_of(
        "cut-error",
        &recorded("harness-error.stdout"),
        &recorded("harness-error.stderr"),
        "1"
    ));
}

/// The harness's own error message is kept in `stderr` and nowhere else
/// in the job dir.
#[test]
fn a_harness_error_is_kept_to_stderr() {
    let setup = Setup::new("harness-error");
    fs::write(setup.bin("claude.stdout"), recorded("harness-error.stdout")).unwrap();
    fs::write(setup.bin("claude.stderr"), recorded("harness-error.stderr")).unwrap();
    fs::write(setup.bin("claude.exit"), "1").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let error = "There's an issue with the selected model";
    let dir = setup.job_dir(key);
    let mut seen = Vec::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if text.contains(error) {
            seen.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    // The session log's `end` holds it too, with its secrets removed.
    seen.sort();
    assert_eq!(seen, ["events.jsonl", "stderr"]);
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let end: serde_json::Value = serde_json::from_str(events.lines().last().unwrap()).unwrap();
    assert_eq!(end["kind"], "end");
    assert!(end["text"].as_str().unwrap().contains(error), "{end}");
    let result = runner.result(&job).unwrap();
    assert!(!format!("{result:?}").contains(error));
}

/// The supervisor removes secrets before it writes an event: the lane's
/// token and a GitHub token placed in a tool's input, a tool's result and
/// the model's text are in no file of the job dir, each left a marker and is
/// counted, and the home directory is `~` and counted as nothing.
#[test]
fn a_builtin_jobs_events_are_written_with_secrets_removed() {
    let setup = Setup::new("removed");
    let lane = format!("lane-{}", "q7".repeat(16));
    let github = format!("ghp_{}", "Zx9Yw8".repeat(7));
    // The supervisor removes the home its own environment names: the order
    // gives it this one, not the host's.
    let home = crate::testing::temp_path("removed-home")
        .display()
        .to_string();
    let line = |value: serde_json::Value| value.to_string() + "\n";
    let mut stream = String::new();
    stream += &line(serde_json::json!({"type": "system", "subtype": "init",
        "session_id": "s-1", "model": "m", "claude_code_version": "1"}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m1",
        "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command":
            format!("curl -H 'Authorization: Bearer {lane}' {home}/a {home}/b")}}]}}),
    );
    stream += &line(serde_json::json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "t1", "is_error": false,
         "content": format!("{home}/c\n{github}\n{home}/d {home}/e")}]}}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m2",
        "content": [{"type": "text", "text": format!("pushed with {github} as corp-4242")}]}}),
    );
    stream += &line(serde_json::json!({"type": "result", "subtype": "success",
        "is_error": false, "result": "done\n\nSTATUS: DONE", "session_id": "s-1",
        "usage": {"input_tokens": 1, "output_tokens": 1}}));
    fs::write(setup.bin("claude.stdout"), stream).unwrap();
    let mut config = setup.harnessed(&[]);
    config.harness.session_log.remove = vec![r"corp-\d+".to_string()];
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let mut spec = setup.spec(JobKind::Build);
    spec.token = Some(LaneToken(lane.clone()));
    let mut order = runner.prepare(&spec).unwrap();
    order.env.push(("HOME".to_string(), home.clone()));
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let dir = setup.job_dir(key);
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        assert!(!text.contains(&lane), "{}", path.display());
        assert!(!text.contains(&github[..20]), "{}", path.display());
    }
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let lines: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let tool = lines.iter().find(|l| l["kind"] == "tool").unwrap();
    assert_eq!(tool["removed"], 2, "{tool}");
    assert!(
        tool["text"]
            .as_str()
            .unwrap()
            .contains("Bearer [removed:secret]"),
        "{tool}"
    );
    assert!(tool["text"].as_str().unwrap().contains("~/a ~/b"), "{tool}");
    assert_eq!(tool["result"], "~/c\n[removed:github]\n~/d ~/e");
    let said = lines.iter().find(|l| l["kind"] == "said").unwrap();
    assert_eq!(
        said["text"],
        "pushed with [removed:github] as [removed:pattern]"
    );
    assert_eq!(said["removed"], 2);
    assert!(!events.contains(&home), "{events}");
}

/// An entry's effort reaches the harness: the model alone is `--model`'s
/// value and the effort is `--effort`'s, and the order carries both.
#[test]
fn a_builtin_job_starts_with_the_entrys_effort() {
    let setup = Setup::new("effort");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let spec = setup.spec(JobKind::Review);
    let order = runner.prepare(&spec).unwrap();
    let harness = order.harness.unwrap();
    assert_eq!(harness.model, "example/reviewer");
    assert_eq!(harness.effort.as_deref(), Some("medium"));
    let job = runner.start("t-3-review-1-1", &spec).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(argv.contains("--model\nexample/reviewer\n"), "{argv}");
    assert!(argv.contains("--effort\nmedium\n"), "{argv}");
}

/// A stopped job fails, and still gives the usage its turns ran up.
#[test]
fn a_stopped_builtin_job_keeps_its_usage() {
    let setup = Setup::new("su");
    let stream = recorded("clean-end.stdout");
    let turns: Vec<&str> = stream
        .lines()
        .filter(|line| line.contains("\"type\":\"assistant\"") || line.contains("\"init\""))
        .collect();
    fs::write(setup.bin("claude.stdout"), turns.join("\n") + "\n").unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_until("usage", || builtin::tokens_so_far(&dir).is_some());
    runner.stop(key).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert!(result.tokens.unwrap() > 0, "{result:?}");
    assert!(result.usage.output_tokens.unwrap() > 0, "{result:?}");
    assert_eq!(
        result.usage.session_id.as_deref(),
        Some("4aa8b2ac-3012-4e9c-aa62-f2bdd8cde647")
    );
    assert!(result.log.ends_with("stderr"), "{}", result.log);
}

/// A job given a token limit is stopped by its supervisor once its turns
/// reach it, though its harness would run on: it fails, keeps its usage and
/// says why (a summary job's reserve, console-api.md).
#[test]
fn a_builtin_job_that_overruns_its_token_limit_is_stopped_there() {
    let setup = Setup::new("limit");
    let stream = recorded("clean-end.stdout");
    let turns: Vec<&str> = stream
        .lines()
        .filter(|line| line.contains("\"type\":\"assistant\"") || line.contains("\"init\""))
        .collect();
    fs::write(setup.bin("claude.stdout"), turns.join("\n") + "\n").unwrap();
    // The harness holds after its turns: only the limit ends it.
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let spec = JobSpec {
        token_limit: Some(1),
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert!(result.tokens.unwrap() >= 1, "{result:?}");
    let log = fs::read_to_string(&result.log).unwrap();
    assert!(
        log.contains("reaching its limit of 1, and was stopped"),
        "{log}"
    );
}

/// A write the supervisor cannot make fails the job, rather than leaving a
/// success a resume cannot continue.
#[test]
fn a_builtin_job_whose_session_cannot_be_written_fails() {
    let setup = Setup::new("session-unwritable");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let key = "t-3-build-1-1";
    // A directory where the file goes: the write cannot be made.
    let blocker = setup.job_dir(key).join("session");
    fs::write(
        setup.bin("claude.pre"),
        format!("mkdir '{}'\n", blocker.display()),
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(stderr.contains("could not be written"), "{stderr}");
    assert!(!runner.can_resume(&job));
}

/// A job dir a `delegate`-era supervisor left holds the delegate job id in
/// `stdout` and no `session`: it is not resumable (harness.md, H10), so the
/// callers start a fresh session, and a forced resume says why.
#[test]
fn a_job_dir_left_by_the_delegate_era_cannot_be_resumed() {
    let setup = Setup::new("legacy-dir");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let key = "t-3-build-1-1";
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(runner.can_resume(&job));
    let dir = setup.job_dir(key);
    fs::remove_file(dir.join("session")).unwrap();
    fs::write(dir.join("stdout"), "job-77\n").unwrap();
    assert!(!runner.can_resume(&job));
    let error = runner.resumable_id(key).unwrap_err().to_string();
    assert!(error.contains("no harness session to resume"), "{error}");
}

/// A stop reaches the supervisor on `ctl`: it stops the harness and
/// records the end.
#[test]
fn a_builtin_job_stops_through_ctl() {
    let setup = Setup::new("ctl-stop");
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.stdout"), init + "\n").unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_until("a session", || dir.join("session").exists());
    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(50)).unwrap(),
        None
    );
    runner.stop(key).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("exit")).unwrap().trim(),
        "stopped"
    );
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    assert!(events.contains("\"ended\":\"stopped\""), "{events}");
    assert!(
        fs::read_to_string(dir.join("stderr"))
            .unwrap()
            .contains("the job was stopped")
    );
    assert!(!dir.join("ctl").exists());
}
/// repos.md section 5: a host's `check_env` entry `NAME=value` sets the
/// variable, and as it comes after the repo's it wins; a bare name passes
/// on the worker's own.
#[test]
fn a_check_env_assignment_sets_the_variable_and_a_later_one_overrides_it() {
    let entries = [
        "CARGO_BUILD_JOBS=8",
        "YARD_TEST_UNSET_BY_NO_ONE",
        "PATH",
        "CARGO_BUILD_JOBS=2",
    ];
    let path = OsString::from("/pinned");
    let values = super::super::check_env_values(entries.into_iter(), &path);
    assert_eq!(
        values,
        [
            ("PATH", OsString::from("/pinned")),
            ("CARGO_BUILD_JOBS", OsString::from("2"))
        ]
    );
}

/// settings.md: `PATH` is `[jobs] path` alone; a `PATH=...` entry does not move it.
#[test]
fn a_check_env_path_assignment_does_not_override_the_jobs_path() {
    let path = OsString::from("/pinned");
    let values = super::super::check_env_values(["PATH", "PATH=/other/bin"].into_iter(), &path);
    assert_eq!(values, [("PATH", OsString::from("/pinned"))]);
}

/// repos.md section 5: with a build cap the check gets `RUST_TEST_THREADS`
/// and `CARGO_BUILD_JOBS` of the cores over it, rounded down and at least 1;
/// with none, neither. A `check_env` entry naming one, an inherit entry
/// included, keeps it from being set.
#[test]
fn a_check_gets_its_share_of_the_cores_unless_check_env_names_it() {
    let order = |builds: Option<u32>, check_env: &[&str]| CheckOrder {
        builds,
        check: "true".to_string(),
        check_tests: None,
        base_branch: "main".to_string(),
        check_timeout_ms: 1,
        check_env: check_env.iter().map(|entry| entry.to_string()).collect(),
        base_timeout_ms: None,
        failed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        cache_max_gb: None,
        build_threads: None,
    };
    let share =
        |builds, check_env, cores| super::super::build_share(&order(builds, check_env), cores);
    let both = |n: &str| {
        [
            ("RUST_TEST_THREADS", n.to_string()),
            ("CARGO_BUILD_JOBS", n.to_string()),
        ]
    };
    assert_eq!(share(Some(5), &[], 24), both("4"));
    assert_eq!(share(Some(48), &[], 24), both("1"));
    assert!(share(None, &[], 24).is_empty());
    assert!(share(Some(0), &[], 24).is_empty());
    assert_eq!(
        share(Some(2), &["CI", "CARGO_BUILD_JOBS=12"], 24),
        [("RUST_TEST_THREADS", "12".to_string())]
    );
    assert_eq!(
        share(Some(2), &["RUST_TEST_THREADS"], 24),
        [("CARGO_BUILD_JOBS", "12".to_string())]
    );
}

/// A check started with a build cap runs with both variables in its
/// environment, and a `check_env` value wins over the computed one.
#[test]
fn a_started_check_runs_with_its_share_and_a_check_env_value_wins() {
    let setup = Setup::new("check-share");
    let mut config = setup.config();
    config.check = "env".to_string();
    config.check_env = vec!["CARGO_BUILD_JOBS=3".to_string()];
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        builds: Some(1),
        ..setup.spec(JobKind::Check)
    };
    assert_eq!(
        runner.prepare(&spec).unwrap().check.unwrap().builds,
        Some(1)
    );
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);

    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let cores = std::thread::available_parallelism().unwrap().get();
    let threads = format!("RUST_TEST_THREADS={cores}");
    assert!(log.lines().any(|l| l == threads), "{log}");
    assert!(log.lines().any(|l| l == "CARGO_BUILD_JOBS=3"), "{log}");
}

/// On an in-process host the runner's config carries no cap: a failed
/// check's base rerun takes the cap its order recorded, so it runs with the
/// same share as the check did.
#[test]
fn a_base_rerun_gets_the_share_its_checks_order_recorded() {
    let setup = Setup::new("base-share");
    let lane = setup.repo();
    let seen = setup.root.join("base-env");
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        &format!(
            "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then env > {}; fi\n\
             echo 'test widgets::a ... FAILED'\n\
             exit 101\n",
            p(&seen)
        ),
    );
    config.check_tests = Some(config.check.clone());
    assert_eq!(config.builds, None);
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        builds: Some(1),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);

    let env = fs::read_to_string(&seen).unwrap();
    let cores = std::thread::available_parallelism().unwrap().get();
    assert!(
        env.lines()
            .any(|l| l == format!("RUST_TEST_THREADS={cores}")),
        "{env}"
    );
    assert!(
        env.lines()
            .any(|l| l == format!("CARGO_BUILD_JOBS={cores}")),
        "{env}"
    );
}

const DECISION: &str = "[yard] decision P-1 by surveyor, while you work:\n\
                        - P-1 by surveyor: Use the new crate.";

/// harness.md section 2: where the worker and the jobs are different users,
/// the supervisor takes a `send` only from a uid not its own. One from its
/// own uid is closed unanswered and counted, and the session reads nothing.
#[test]
fn a_send_from_the_jobs_own_uid_is_refused_and_counted() {
    let setup = Setup::new("sendown");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.before"), init + "\n").unwrap();
    // Whatever reaches standard input before the stop is kept.
    fs::write(
        setup.bin("claude.pre"),
        "cat \"$dir/claude.before\"\ncat > \"$dir/claude.read\" &\n",
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_for_session(&dir);

    let refused = runner.send(&job, DECISION);
    assert!(refused.is_err(), "{refused:?}");
    runner.stop(key).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(fs::read_to_string(setup.bin("claude.read")).unwrap(), "");
    assert_eq!(runner.result(&job).unwrap().usage.sends_refused, Some(1));
}

/// harness.md section 2: where the worker and the jobs are one user, the
/// supervisor is started to take a `send` from its own uid, and a decision
/// reaches the running session before its result.
#[test]
fn on_a_one_user_host_a_decision_reaches_the_running_session() {
    let setup = Setup::new("send1");
    reading_one_message(&setup);
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));

    assert_eq!(runner.send(&job, DECISION).unwrap(), harness::Sent::Sent);
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let read: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(setup.bin("claude.read")).unwrap()).unwrap();
    assert_eq!(read["message"]["content"][0]["text"], DECISION);
    assert_eq!(runner.result(&job).unwrap().usage.sends_refused, Some(0));
    // The run is over: a later message is not taken.
    assert_eq!(runner.send(&job, "late").unwrap(), harness::Sent::Ended);
}

/// harness.md section 2, "The path": the supervisor also listens on a socket
/// in the send directory, which the worker enters when it cannot enter the
/// job's own directory, and takes a `send` there in the order it was
/// written.
#[test]
fn a_send_through_the_send_socket_reaches_the_session_in_order() {
    let setup = Setup::new("sendsock");
    reading_two_messages(&setup);
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    let sends = setup.root.join("sends");
    config.send_dir = Some(sends.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let _witness = Witness::new(setup.job_dir(key));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));
    let socket = sends.join(key);
    assert!(socket.exists(), "no send socket at {}", socket.display());
    assert!(
        !socket.starts_with(setup.job_dir(key)),
        "the send socket is in the job's own directory"
    );

    // Both are accepted before either is answered.
    let first = builtin::post(&socket, "first").unwrap();
    let second = builtin::post(&socket, "second").unwrap();
    assert_eq!(first.answer().unwrap(), harness::Sent::Sent);
    assert_eq!(second.answer().unwrap(), harness::Sent::Sent);
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let read: Vec<String> = fs::read_to_string(setup.bin("claude.read"))
        .unwrap()
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            v["message"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(read, ["first", "second"]);
    assert!(!socket.exists(), "the send socket outlives the run");
}

/// `[hosts.<name>] send_mid_run` false: a local runner answers `ended` too,
/// and nothing reaches the session.
#[test]
fn a_local_runner_with_send_mid_run_off_answers_ended() {
    let setup = Setup::new("sendoff");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.before"), init + "\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "cat \"$dir/claude.before\"\ncat > \"$dir/claude.read\" &\n",
    )
    .unwrap();
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    let runner = LiveJobRunner::new(config).with_send_mid_run(false);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));

    assert_eq!(runner.send(&job, DECISION).unwrap(), harness::Sent::Ended);
    runner.stop(key).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    assert_eq!(fs::read_to_string(setup.bin("claude.read")).unwrap(), "");
}

/// A check given a slot runs in that slot's own checkout at the commit it
/// checks, with `{slot_dir}` filled; a later check in the same slot runs in
/// the same path. What a check left in the checkout, a new file and a
/// changed tracked one, is gone for the next, and the slot's build
/// directory, outside the checkout, is kept.
#[test]
fn a_check_runs_in_its_slots_checkout_which_is_cleaned_and_keeps_its_build_directory() {
    let setup = Setup::new("slot-checkout");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    config.check_env = vec!["CARGO_TARGET_DIR={slot_dir}/target".to_string()];
    config.check = setup.script(
        "check.sh",
        "pwd\n\
         git rev-parse HEAD\n\
         echo \"target $CARGO_TARGET_DIR\"\n\
         if [ -e left.txt ]; then echo 'saw left.txt'; fi\n\
         if ! git diff --quiet; then echo 'saw a change'; fi\n\
         if [ -e \"$CARGO_TARGET_DIR/built\" ]; then echo 'build kept'; fi\n\
         mkdir -p \"$CARGO_TARGET_DIR\" && touch \"$CARGO_TARGET_DIR/built\"\n\
         echo left > left.txt\n\
         echo changed >> lib.rs\n",
    );
    let runner = LiveJobRunner::new(config);
    let check = |key: &str, slot: u32| {
        let spec = JobSpec {
            head: Some(CommitSha(head.clone())),
            worktree: lane.clone(),
            slot: Some(slot),
            ..setup.spec(JobKind::Check)
        };
        let job = runner.start(key, &spec).unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(JobState::Succeeded)
        );
        fs::read_to_string(runner.result(&job).unwrap().log).unwrap()
    };
    let worktrees = setup.root.join("worktrees");
    let first = check("t-3-check-1-1", 1);
    let second = check("t-3-check-2-1", 2);
    let again = check("t-3-check-3-1", 1);
    let slot = |n: u32| worktrees.join(format!(".slots/example/widgets/{n}"));
    let target = |n: u32| worktrees.join(format!(".cache/example/widgets/slot-{n}/target"));
    let first: Vec<&str> = first.lines().collect();
    assert_eq!(Path::new(first[0]), fs::canonicalize(slot(1)).unwrap());
    assert_eq!(first[1], head);
    assert_eq!(first[2], format!("target {}", target(1).display()));
    assert_eq!(first.len(), 3, "{first:?}");
    let second: Vec<&str> = second.lines().collect();
    assert_eq!(Path::new(second[0]), fs::canonicalize(slot(2)).unwrap());
    let again: Vec<&str> = again.lines().collect();
    assert_eq!(again[0], first[0]);
    assert_eq!(again[1..], [head.as_str(), first[2], "build kept"]);
    // The lane's own worktree is left as it was.
    assert!(!lane.join("left.txt").exists());
}

/// Two checks that run at once, in slots 1 and 2, run in two different
/// checkouts, and a check that later reuses slot 1 runs in slot 1's, not slot
/// 2's. The directories are those the checks' commands saw, read from what
/// they printed.
#[test]
fn two_checks_at_once_run_in_their_slots_own_checkouts() {
    let setup = Setup::new("slot-concurrent");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let up = setup.root.join("up");
    let go = setup.root.join("go");
    fs::create_dir_all(&up).unwrap();
    let mut config = setup.config();
    // Each check says it runs, then waits to be let go: while one waits the
    // other is already running.
    config.check = setup.script(
        "check.sh",
        &format!(
            "pwd\ntouch {up}/$$\nwhile [ ! -e {go} ]; do sleep 0.02; done\n",
            up = up.display(),
            go = go.display()
        ),
    );
    let runner = LiveJobRunner::new(config);
    let start = |key: &str, slot: u32| {
        let spec = JobSpec {
            models: None,
            head: Some(CommitSha(head.clone())),
            worktree: lane.clone(),
            slot: Some(slot),
            ..setup.spec(JobKind::Check)
        };
        runner.start(key, &spec).unwrap()
    };
    let cwd = |job: &JobHandle| {
        assert_eq!(
            runner.wait_for(job, MINUTE).unwrap(),
            Some(JobState::Succeeded)
        );
        let log = fs::read_to_string(runner.result(job).unwrap().log).unwrap();
        PathBuf::from(log.lines().next().expect("the check printed its directory"))
    };
    let first = start("t-3-check-1-1", 1);
    let second = start("t-3-check-2-1", 2);
    wait_until("both checks run at once", || {
        fs::read_dir(&up).unwrap().count() == 2
    });
    fs::write(&go, "").unwrap();
    let (first, second) = (cwd(&first), cwd(&second));
    let again = cwd(&start("t-3-check-3-1", 1));

    let slot = |n: u32| {
        fs::canonicalize(
            setup
                .root
                .join(format!("worktrees/.slots/example/widgets/{n}")),
        )
    };
    assert_ne!(first, second, "both checks ran in one checkout");
    assert_eq!(first, slot(1).unwrap());
    assert_eq!(second, slot(2).unwrap());
    assert_eq!(
        again, first,
        "the reused slot ran in another slot's checkout"
    );
    assert_ne!(again, second);
}

/// A failed check's base run uses the same slot's checkout, at the base
/// branch's tip, and the check's own changes there are gone.
#[test]
fn a_failed_checks_base_run_uses_the_same_slot() {
    let setup = Setup::new("slot-base");
    let lane = setup.repo();
    let tip = setup.advance_main();
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo \"at $(pwd) $(git rev-parse HEAD)\"\n\
         if [ -e left.txt ]; then echo 'saw left.txt'; fi\n\
         echo left > left.txt\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head.clone())),
        worktree: lane,
        slot: Some(2),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let checkout = fs::canonicalize(setup.root.join("worktrees/.slots/example/widgets/2")).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(
        log.contains(&format!("at {} {head}", checkout.display())),
        "{log}"
    );
    let base = setup.root.join(format!("state/{key}-base"));
    let log = fs::read_to_string(base.join("stdout")).unwrap();
    assert!(
        log.contains(&format!("at {} {tip}", checkout.display())),
        "{log}"
    );
    assert!(!log.contains("saw left.txt"), "{log}");
}

/// A failed check's rerun runs in the slot's checkout too, made ready again
/// at the commit the check tested, with `{slot_dir}` filled: not in the
/// lane's worktree at its later head, and not in a literal `{slot_dir}`.
#[test]
fn a_failed_checks_rerun_uses_the_same_slot_at_the_commit_it_checked() {
    let setup = Setup::new("slot-rerun");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    // The lane moves on after the commit to check was named.
    run_git(
        &lane,
        &["commit", "--quiet", "--allow-empty", "-m", "later"],
    );
    let mut config = setup.config();
    config.check_env = vec!["CARGO_TARGET_DIR={slot_dir}/target".to_string()];
    config.check = setup.script(
        "check.sh",
        "echo \"at $(pwd) $(git rev-parse HEAD) $CARGO_TARGET_DIR\"\n\
         if [ -e left.txt ]; then echo 'saw left.txt'; fi\n\
         echo left > left.txt\n\
         mkdir -p \"$CARGO_TARGET_DIR\"\n\
         if [ ! -e \"$CARGO_TARGET_DIR/ran\" ]; then\n\
         touch \"$CARGO_TARGET_DIR/ran\"\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n\
         fi\n\
         echo 'test widgets::a ... ok'\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head.clone())),
        worktree: lane,
        slot: Some(2),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let worktrees = setup.root.join("worktrees");
    let checkout = fs::canonicalize(worktrees.join(".slots/example/widgets/2")).unwrap();
    let target = worktrees.join(".cache/example/widgets/slot-2/target");
    let log = rerun_log(&setup, key);
    assert!(
        log.contains(&format!(
            "at {} {head} {}",
            checkout.display(),
            target.display()
        )),
        "{log}"
    );
    assert!(!log.contains("saw left.txt"), "{log}");
    assert!(!log.contains("{slot_dir}"), "{log}");
}

/// A check whose checkout cannot be made ready, here because the commit
/// it names does not exist, fails to start and runs nothing.
#[test]
fn a_check_whose_slot_checkout_cannot_be_readied_runs_no_check() {
    let setup = Setup::new("slot-bad-head");
    let lane = setup.repo();
    let mut config = setup.config();
    let ran = setup.root.join("ran");
    config.check = format!("touch {}", ran.display());
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha("0".repeat(40))),
        worktree: lane,
        slot: Some(1),
        ..setup.spec(JobKind::Check)
    };
    assert!(runner.start("t-3-check-1-1", &spec).is_err());
    assert!(!ran.exists());
}

/// An activation on Claude Code gets yard's permission prompt tool. Each
/// call the harness makes is put to the owner by the ask command, its input
/// shown with its secrets removed; `allow` gives the harness the input as
/// it asked it, and `deny` the ruled message with the owner's note. Two
/// prompts are two requests, and the second is asked while the first
/// waits. The MCP client's timeout is above the wait (harness.md, H12). That
/// the wait holds the idle windows is `permission::tests` and the harness's
/// `a_hold_keeps_the_idle_windows_from_firing`, on clocks the tests move.
#[test]
fn an_activation_puts_its_permission_prompts_to_the_owner() {
    let setup = Setup::new("pm");
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    let socket = setup
        .job_dir(key)
        .join(super::super::super::permission::ASK);
    // The stand-in plays the harness's side of MCP: it starts the server
    // its argv names and makes two calls at once.
    let calls = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"permission","arguments":{"tool_name":"Bash","input":{"command":"echo role-token-for-9"},"tool_use_id":"a"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"permission","arguments":{"tool_name":"Bash","input":{"command":"rm -rf build"},"tool_use_id":"b"}}}"#,
    ];
    let pre = format!(
        "printf '%s\\n' {} | {} supervise --permission-mcp {} > \"$dir/mcp-$n.out\"\n\
         printf '%s' \"$MCP_TOOL_TIMEOUT\" > \"$dir/run-$n.mcp\"\n",
        calls.map(|call| format!("'{call}'")).join(" "),
        p(&yard_binary()),
        p(&socket),
    );
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    // The owner: allows the echo and denies the rm, with a note, each once
    // both requests have been made.
    let asked = setup.root.join("asked");
    fs::create_dir_all(&asked).unwrap();
    let ask = setup.root.join("ask.sh");
    fs::write(
        &ask,
        format!(
            "cat > {0}/$$.json\n\
             while [ \"$(ls {0} | wc -l)\" -lt 2 ]; do sleep 0.05; done\n\
             if grep -q rm {0}/$$.json; then echo '{{\"state\":\"denied\",\"note\":\"not the build\"}}'; \
             else echo '{{\"state\":\"allowed\"}}'; fi\n",
            p(&asked)
        ),
    )
    .unwrap();
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            permission_wait_secs: Some(600),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let mut order = runner.prepare(&spec).unwrap();
    let permission = order.permission.as_mut().expect("an activation's order");
    assert_eq!(permission.wait_secs, 600);
    permission.ask = Some(vec!["sh".to_string(), p(&ask).to_string()]);
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(
        argv.contains("--permission-prompt-tool\nmcp__yard__permission\n"),
        "{argv}"
    );
    assert!(argv.contains("--mcp-config\n"), "{argv}");
    let timeout = fs::read_to_string(setup.bin("run-1.mcp")).unwrap();
    assert!(timeout.parse::<u64>().unwrap() > 600_000, "{timeout}");

    let mut requests: Vec<Value> = fs::read_dir(&asked)
        .unwrap()
        .map(|entry| {
            serde_json::from_str(&fs::read_to_string(entry.unwrap().path()).unwrap()).unwrap()
        })
        .collect();
    requests.sort_by_key(|request| request["input"].as_str().unwrap().to_string());
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[0]["tool"], "Bash");
    let shown = requests[0]["input"].as_str().unwrap();
    assert!(!shown.contains("role-token-for-9"), "{shown}");
    assert_eq!(requests[0]["removed"], 1);
    assert_eq!(requests[1]["input"], r#"{"command":"rm -rf build"}"#);
    assert_eq!(requests[1]["removed"], 0);

    let out = fs::read_to_string(setup.bin("mcp-1.out")).unwrap();
    let replies: Vec<Value> = out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 3, "{out}");
    let answer = |id: i64| -> Value {
        let reply = replies.iter().find(|reply| reply["id"] == id).unwrap();
        let content = &reply["result"]["content"];
        assert_eq!(content.as_array().unwrap().len(), 1, "{reply}");
        assert_eq!(content[0]["type"], "text");
        serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap()
    };
    assert_eq!(
        answer(2),
        serde_json::json!({"behavior": "allow", "updatedInput": {"command": "echo role-token-for-9"}})
    );
    assert_eq!(
        answer(3),
        serde_json::json!({"behavior": "deny", "message": "Denied by the owner: not the build. Do not \
            retry this action in another form or in parts. Say what you could not do."})
    );
    assert!(!setup.job_dir(key).join("ask").exists());
}

/// An expired request and one over the limit are told the ruled message,
/// never the owner's deny.
#[test]
fn an_unanswered_prompt_gets_the_expiry_message() {
    let setup = Setup::new("pmx");
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    let socket = setup
        .job_dir(key)
        .join(super::super::super::permission::ASK);
    let call = |id: i64, command: &str| {
        format!(
            r#"'{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"permission","arguments":{{"tool_name":"Bash","input":{{"command":"{command}"}}}}}}}}'"#
        )
    };
    let pre = format!(
        "printf '%s\\n' {} {} | {} supervise --permission-mcp {} > \"$dir/mcp-$n.out\"\n",
        call(1, "expire"),
        call(2, "limit"),
        p(&yard_binary()),
        p(&socket),
    );
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    let ask = setup.root.join("ask.sh");
    fs::write(
        &ask,
        "if grep -q limit; then echo '{\"state\":\"over_limit\"}'; \
         else echo '{\"state\":\"expired\",\"why\":\"timeout\"}'; fi\n",
    )
    .unwrap();
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            permission_wait_secs: Some(600),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let mut order = runner.prepare(&spec).unwrap();
    order.permission.as_mut().unwrap().ask = Some(vec!["sh".to_string(), p(&ask).to_string()]);
    let _witness = Witness::new(setup.job_dir(key));
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let out = fs::read_to_string(setup.bin("mcp-1.out")).unwrap();
    let message = |id: i64| -> String {
        let reply: Value = out
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|reply| reply["id"] == id)
            .unwrap();
        let answer: Value =
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(answer["behavior"], "deny");
        answer["message"].as_str().unwrap().to_string()
    };
    assert_eq!(
        message(1),
        "The owner has not answered in 10 minutes. This is not a refusal. Do not retry it in \
         this session, in this form or another; say what you could not do. It may be asked \
         again in a later session."
    );
    assert_eq!(
        message(2),
        "Too many requests are waiting for the owner; try again later. This is not a refusal. \
         Do not retry it in this session, in this form or another; say what you could not do. \
         It may be asked again in a later session."
    );
}

/// A job dir whose path is too long for the prompt socket does not start
/// the session with no prompt tool: the activation fails, and the harness
/// never runs.
#[test]
fn an_activation_that_cannot_bind_its_prompt_socket_does_not_start() {
    // The test's own root is long, whatever the temp root is: `temp_path`
    // cuts a long name, so the length comes from a dir below it.
    let setup = Setup::at(crate::testing::temp_path("live-long").join("x".repeat(100)));
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    assert!(setup.job_dir(key).join("ask").as_os_str().len() > 120);
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            permission_wait_secs: Some(600),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let order = runner.prepare(&spec).unwrap();
    let job = runner.launch(key, &order).unwrap();
    assert_ne!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(
        !setup.bin("claude-1.argv").exists(),
        "the session started with no way to ask the owner"
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(stderr.contains("no permission prompt socket"), "{stderr}");
}

/// A lane job is started with no prompt tool: its order carries no
/// permission, so no request can be made for it (harness.md, H12).
#[test]
fn a_lane_job_gets_no_prompt_tool() {
    let setup = Setup::new("pml");
    let runner = setup.runner();
    setup.record("DONE", "Built.");
    let spec = setup.spec(JobKind::Build);
    assert_eq!(runner.prepare(&spec).unwrap().permission, None);
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(!argv.contains("--permission-prompt-tool"), "{argv}");
    assert!(!argv.contains("--mcp-config"), "{argv}");
    assert!(!setup.job_dir("t-3-build-1-1").join("ask").exists());
}

#[test]
fn a_check_with_a_command_runs_it_under_the_checks_settings_with_no_base_run() {
    let setup = Setup::new("merge-check-order");
    let mut config = setup.config();
    config.check = "cargo test".to_string();
    config.check_tests = Some("cargo test --".to_string());
    config.check_env = vec!["CARGO_TARGET_DIR".to_string()];
    let runner = LiveJobRunner::new(config);
    let plain = runner.prepare(&setup.spec(JobKind::Check)).unwrap();
    let spec = JobSpec {
        models: None,
        command: Some(crate::ports::job_runner::CheckCommand::new(
            "scripts/merge-check.sh",
        )),
        ..setup.spec(JobKind::Check)
    };

    let order = runner.prepare(&spec).unwrap();

    let check = order.check.unwrap();
    let plain = plain.check.unwrap();
    assert_eq!(check.check, "scripts/merge-check.sh");
    assert_eq!(check.check_tests, None);
    assert_eq!(check.check_timeout_ms, plain.check_timeout_ms);
    assert_eq!(check.check_env, plain.check_env);
    assert_eq!(plain.check, "cargo test");
}

/// t-424: Fiber's command reviewer read a review brief's "do not edit any
/// file" literally and refused the `yard job end` it asks for. Each brief
/// of a job that only answers (the reviews, the questions pass and the
/// verify), as rendered, states the one exception beside the rule, and ends
/// with the form on stdin so no file is written.
#[test]
fn each_review_brief_states_ending_the_job_as_the_one_exception_to_its_rule() {
    let setup = Setup::new("review-exception");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    for kind in [JobKind::Behaviour, JobKind::Questions] {
        config.models.insert((kind, Tier::Normal), reviewer.clone());
    }
    let runner = LiveJobRunner::new(config);
    let review = setup.spec(JobKind::Review);
    let merge = JobSpec {
        models: None,
        merge_review: Some("This branch (t-3): Widget".to_string()),
        ..review.clone()
    };
    for (name, spec) in [
        ("review", review),
        ("behaviour", setup.spec(JobKind::Behaviour)),
        ("merge review", merge),
        ("questions", setup.spec(JobKind::Questions)),
        ("verify", setup.spec(JobKind::Verify)),
    ] {
        let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
        let rule = prompt
            .lines()
            .find(|line| line.contains("do not edit any file"))
            .unwrap_or_else(|| panic!("{name}: no rule:\n{prompt}"));
        assert!(
            rule.contains("The one exception is ending the job")
                && rule.contains("`yard job end`")
                && rule.contains("`--form -`"),
            "{name}: {rule}"
        );
        let end = prompt.split("## How to end").nth(1).unwrap();
        assert!(
            end.contains("yard job end <outcome> --form - <<'EOF'"),
            "{name}"
        );
        assert!(!end.contains("--form <file>"), "{name}");
    }
}

/// pipeline.md section 4: a node that resumes the lane's session is sent
/// its ask, its own input (the findings) and how to end, with what is new on
/// the ticket in place of the ticket and the repo docs, which the session
/// read already. A repair resumed is sent the failure first, the same way.
#[test]
fn a_resumed_node_is_sent_its_ask_its_input_what_is_new_and_how_to_end() {
    let setup = Setup::new("resumed");
    let mut config = setup.config();
    config.models.insert(
        (JobKind::Fix, Tier::Normal),
        vec![entry("example/builder", "b")],
    );
    let runner = LiveJobRunner::new(config);
    let news = "## Amendments since your last prompt\n\n- D-3-2 by surveyor: NEWS-4c1";
    let mut fix = setup.spec(JobKind::Fix);
    fix.docs = "## Repo docs\n\nDOCS-4c2".to_string();
    fix.lane.news = Some(news.to_string());
    let prompt = runner.prepare(&fix).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("# Fix review findings on"), "{prompt}");
    assert!(
        prompt.contains("The widget drops its fourth item."),
        "{prompt}"
    );
    assert!(prompt.contains("NEWS-4c1"), "{prompt}");
    assert!(prompt.contains("from earlier in this session"), "{prompt}");
    assert!(prompt.contains("## How to end"), "{prompt}");
    assert!(prompt.contains("`claims`"), "{prompt}");
    assert!(!prompt.contains("It should hold three items."), "{prompt}");
    assert!(!prompt.contains("DOCS-4c2"), "{prompt}");

    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "line 1\nTAIL-4c3").unwrap();
    let mut repair = JobSpec {
        repair: Some(CheckFailure {
            tests: vec!["widgets::holds_three".to_string()],
            log: log.display().to_string(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    repair.lane.news = Some(news.to_string());
    let prompt = runner.prepare(&repair).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("## The local check failed"), "{prompt}");
    assert!(prompt.contains("- `widgets::holds_three`\n"), "{prompt}");
    assert!(prompt.contains("TAIL-4c3"), "{prompt}");
    assert!(prompt.contains("NEWS-4c1"), "{prompt}");
    assert!(prompt.contains("## How to end"), "{prompt}");
    assert!(!prompt.contains("# Build"), "{prompt}");
    assert!(!prompt.contains("It should hold three items."), "{prompt}");
    assert!(!prompt.contains("{{"), "{prompt}");
}

/// pipeline.md section 4: a job of the lane's session runs with its window
/// in the harness's environment, and when the harness compacts the session
/// the supervisor gives it the brief again, word for word.
#[test]
fn a_lane_job_compacts_at_its_window_and_is_given_its_brief_after_a_compaction() {
    let setup = Setup::new("restore");
    let stream = recorded("clean-end.stdout");
    let (result, before): (Vec<&str>, Vec<&str>) = stream
        .lines()
        .partition(|line| line.contains("\"type\":\"result\""));
    let compacted = recorded("compaction.stdout")
        .lines()
        .find(|line| line.contains("\"compact_boundary\""))
        .unwrap()
        .to_string();
    fs::write(
        setup.bin("claude.before"),
        before.join("\n") + "\n" + &compacted + "\n",
    )
    .unwrap();
    fs::write(setup.bin("claude.after"), result.join("\n") + "\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "printf '%s' \"${CLAUDE_CODE_AUTO_COMPACT_WINDOW-unset}\" > \"$dir/claude.window\"\n\
         printf '%s\\n' \"$@\" > \"$dir/claude.args\"\n\
         cat \"$dir/claude.before\"\n\
         IFS= read -r m\n\
         printf '%s\\n' \"$m\" > \"$dir/claude.read\"\n\
         printf '%s\\n' \"$m\" | sed 's/^{/{\"isReplay\":true,/'\n\
         cat \"$dir/claude.after\"\n\
         exit 0\n",
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let mut spec = setup.spec(JobKind::Build);
    spec.lane.restore = Some("## Ticket t-3\n\nRESTORE-5d1".to_string());
    spec.lane.compact_window_tokens = Some(120_000);
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    assert_eq!(
        fs::read_to_string(setup.bin("claude.window")).unwrap(),
        "120000"
    );
    // The harness keeps the session's file for `[jobs] session_keep_days`.
    let args = fs::read_to_string(setup.bin("claude.args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    let at = args.iter().position(|arg| *arg == "--settings").unwrap();
    assert_eq!(args[at + 1], "{\"cleanupPeriodDays\":60}", "{args:?}");
    let read: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(setup.bin("claude.read")).unwrap()).unwrap();
    let text = read["message"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("compacted"), "{text}");
    assert!(text.ends_with("## Ticket t-3\n\nRESTORE-5d1"), "{text}");
    // Given mid-run: no extra turn.
    assert_eq!(setup.runs(), 1);
}

/// pipeline.md section 4: a `continue` node's pick takes the session's
/// model ahead of the list's order while it may run, at any effort, and
/// gives the session up only when quota bars it.
#[test]
fn a_continue_node_prefers_the_sessions_model_while_it_has_quota() {
    let setup = Setup::new("session-pick");
    let list = vec![entry("example/a-1", "a"), entry("example/b-1", "b")];
    let mut spec = setup.spec(JobKind::Fix);
    spec.lane.session_model = Some("example/b-1:high".to_string());
    let pick = pick_from(&list, &spec);
    let chosen = pick.chosen.unwrap();
    assert_eq!(chosen.model, "example/b-1");
    assert_eq!(
        pick.skipped,
        [(
            "example/a-1".to_string(),
            "the lane's session runs on example/b-1".to_string()
        )]
    );

    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted until 12:00".to_string());
    let pick = pick_from(&list, &spec);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");

    // A session whose model the list does not hold: the list's order.
    spec.quota.out.clear();
    spec.lane.session_model = Some("example/c-1".to_string());
    assert_eq!(pick_from(&list, &spec).chosen.unwrap().model, "example/a-1");
}

/// A timed-out check's group is gone when `kill_group` returns, not only its
/// leader. A member that cannot go yet is forced here: a zombie in the group,
/// whose parent (this test) has not reaped it, stays a member however often it
/// is killed, so `kill_group` must still be waiting after the leader is
/// reaped, and return once the member is reaped.
#[test]
fn kill_group_waits_for_a_member_that_outlives_the_leader() {
    use std::os::unix::process::CommandExt;
    let mut leader = crate::testing::command("sleep")
        .arg("100")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = leader.id();
    let mut member = crate::testing::command("true")
        .process_group(pid as i32)
        .spawn()
        .unwrap();
    // Wait without reaping, so `member` stays a zombie in the group.
    let until = Instant::now() + Duration::from_secs(60);
    while !member_is_zombie(member.id()) {
        assert!(Instant::now() < until, "the member never exited");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(group_alive(pid as i32), "no group to kill");
    let (done, returned) = std::sync::mpsc::channel();
    let killer = thread::spawn(move || {
        kill_group(pid, Some(&mut leader));
        done.send(()).unwrap();
    });
    assert!(
        returned.recv_timeout(Duration::from_millis(1500)).is_err(),
        "kill_group returned while a member of the group remained"
    );
    member.wait().unwrap();
    returned
        .recv_timeout(Duration::from_secs(30))
        .expect("kill_group did not return once the group was empty");
    killer.join().unwrap();
    assert!(!group_alive(pid as i32), "group still alive");
}

/// The wait for a group to empty does not give up at `STOP_WAIT`: a member
/// that stays past it must still be waited for.
#[test]
fn wait_until_gone_outlasts_the_stop_wait() {
    let gone_at = Instant::now() + STOP_WAIT + Duration::from_millis(300);
    wait_until_gone(|| Instant::now() < gone_at);
    assert!(
        Instant::now() >= gone_at,
        "returned while a member remained"
    );
}

/// t-292: the fix brief asks a fixer that answers "already fixed" to quote
/// the verify's reason, shown under the finding, and say why it no longer
/// holds (D-292-1).
#[test]
fn the_fix_brief_asks_an_already_fixed_answer_to_quote_the_verify_s_why() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/fix.md");
    let brief = fs::read_to_string(path).unwrap();
    for part in [
        "Under a finding a verify kept open is that verify's file, line and reason (`why`)",
        "If you answer that it is already fixed",
        "quote the part of the verify's reason you answer, word for word, and say why it no longer holds",
        "recorded as a smell",
    ] {
        assert!(brief.contains(part), "{part}");
    }
}

/// t-540: a build job whose change is badly formatted ends with the repo's
/// `format` run in its worktree, so the commit yard makes of its work holds
/// the formatting and the check's formatter check passes on it.
#[test]
fn a_build_jobs_change_is_formatted_before_yard_commits_it() {
    let setup = Setup::new("format-uncommitted");
    let lane = format_lane(&setup, "");
    let mut live = setup.config();
    live.format = Some(STAND_IN_FORMAT.to_string());
    live.check = STAND_IN_FORMAT_CHECK.to_string();
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        ..setup.spec(JobKind::Build)
    };
    let order = runner.prepare(&spec).unwrap();
    assert_eq!(order.format.as_deref(), Some(STAND_IN_FORMAT));
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert_eq!(
        log.trim(),
        "built",
        "a format run that went well says nothing"
    );

    // As the conductor does after a build: commit what the job left.
    let git = LiveGit::new(setup.root.join("clones"), setup.root.join("worktrees"));
    let worktree = crate::ports::git::Git::worktree(&git, "example/widgets", TicketId(3)).unwrap();
    crate::ports::git::Git::commit(&git, &worktree, "t-3: Add the widget").unwrap();
    assert_eq!(
        run_git(&lane, &["show", "HEAD:lib.rs"]),
        "pub fn widget() -> u8 { 3 }"
    );

    let check = JobSpec {
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &check).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
}

/// D-540-1: a job that committed its badly formatted change itself has the
/// formatting amended into that commit, so its change stays one commit and
/// nothing is left for yard to commit.
#[test]
fn a_jobs_own_commit_is_amended_with_the_formatting() {
    let setup = Setup::new("format-committed");
    let lane = format_lane(
        &setup,
        "git add lib.rs && git commit --quiet -m 'the widget'",
    );
    let base = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut live = setup.config();
    live.format = Some(STAND_IN_FORMAT.to_string());
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert_eq!(run_git(&lane, &["status", "--porcelain"]), "");
    assert_eq!(run_git(&lane, &["rev-parse", "HEAD~1"]), base);
    assert_eq!(run_git(&lane, &["log", "-1", "--format=%s"]), "the widget");
    assert_eq!(
        run_git(&lane, &["show", "HEAD:lib.rs"]),
        "pub fn widget() -> u8 { 3 }"
    );
}

/// D-540-1: a format command that fails leaves one line in the job's log
/// and the change as the job left it; the job still succeeds.
#[test]
fn a_failed_format_is_one_line_in_the_jobs_log_and_fails_nothing() {
    let setup = Setup::new("format-failed");
    let lane = format_lane(&setup, "");
    let mut live = setup.config();
    live.format = Some("echo 'error: expected item' >&2; exit 1".to_string());
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    let last = log.trim_end().lines().next_back().unwrap();
    assert!(
        last.starts_with("yard: the repo's format command")
            && last.ends_with("exit 1: error: expected item"),
        "{log}"
    );
    assert_eq!(
        fs::read_to_string(lane.join("lib.rs")).unwrap(),
        "pub fn   widget()   -> u8 { 3 }\n"
    );
}

/// Only the author's jobs format: a review's order, and a merge repair's,
/// carry no `format`.
#[test]
fn only_build_and_fix_jobs_are_ordered_to_format() {
    let setup = Setup::new("format-kinds");
    let mut live = setup.config();
    live.format = Some(STAND_IN_FORMAT.to_string());
    live.models.insert(
        (JobKind::Fix, Tier::Normal),
        live.models[&(JobKind::Build, Tier::Normal)].clone(),
    );
    let runner = LiveJobRunner::new(live);
    let ordered = |spec: JobSpec| runner.prepare(&spec).unwrap().format;
    assert_eq!(
        ordered(setup.spec(JobKind::Fix)).as_deref(),
        Some(STAND_IN_FORMAT)
    );
    assert_eq!(ordered(setup.spec(JobKind::Review)), None);
    assert_eq!(ordered(setup.spec(JobKind::Check)), None);
    let merge = JobSpec {
        conflict: Some(super::super::super::MergeConflict {
            main: CommitSha("abc".to_string()),
            files: vec!["lib.rs".to_string()],
        }),
        ..setup.spec(JobKind::Fix)
    };
    assert_eq!(ordered(merge), None);
}

/// repos.md, "A repo's own briefs": a job of a repo whose `briefs` holds a
/// `build.md` gets that file, a repo without one gets `[jobs] briefs`', and
/// an edit to the file reaches the next job's brief with no restart.
#[test]
fn a_repo_with_its_own_build_brief_gets_it_and_an_edit_reaches_the_next_job() {
    let setup = Setup::new("own-briefs");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("build.md"), "# OWN-1 {{ticket}}\n\n{{brief}}\n").unwrap();
    let mut config = setup.config();
    let shared = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&shared, Some(&own));
    config.models.insert(
        (JobKind::Fix, Tier::Normal),
        vec![entry("example/builder", "b")],
    );
    let repo = LiveJobRunner::new(config);
    let other = setup.runner();
    let build = setup.spec(JobKind::Build);

    let prompt = repo.prepare(&build).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("# OWN-1 t-3"), "{prompt}");
    let prompt = other.prepare(&build).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("# Build t-3"), "{prompt}");
    // A file the repo's directory lacks is `[jobs] briefs`'.
    let prompt = repo
        .prepare(&setup.spec(JobKind::Fix))
        .unwrap()
        .prompt
        .unwrap();
    assert!(prompt.starts_with("# Fix review findings on"), "{prompt}");

    fs::write(own.join("build.md"), "# OWN-2 {{ticket}}\n").unwrap();
    let prompt = repo.prepare(&build).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("# OWN-2 t-3"), "{prompt}");
}

/// repos.md, "A repo's own briefs": the order of a model job carries the
/// `ending.md` brief unfilled, a repo's own winning, and an edit reaches the
/// next order with no restart; no brief text for it is written in Rust.
#[test]
fn an_order_carries_the_ending_brief_a_repo_may_own() {
    let setup = Setup::new("own-ending");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    let shared = fs::read_to_string(setup.config().briefs.shared.join("ending.md")).unwrap();
    let mut config = setup.config();
    let base = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&base, Some(&own));
    let repo = LiveJobRunner::new(config);
    let other = setup.runner();
    let build = setup.spec(JobKind::Build);
    assert_eq!(repo.prepare(&build).unwrap().ending, Some(shared.clone()));
    fs::write(own.join("ending.md"), "OWN-1 {{command}}\n").unwrap();
    assert_eq!(
        repo.prepare(&build).unwrap().ending.as_deref(),
        Some("OWN-1 {{command}}\n")
    );
    assert_eq!(other.prepare(&build).unwrap().ending, Some(shared));
    fs::write(own.join("ending.md"), "OWN-2\n").unwrap();
    assert_eq!(
        repo.prepare(&build).unwrap().ending.as_deref(),
        Some("OWN-2\n")
    );
}

/// t-649: the shipped build and fix briefs name no one repo's tools or
/// paths, and say to run every test in a changed test file; yard's own
/// copies keep its advice with the same rule.
#[test]
fn the_shipped_build_and_fix_briefs_name_no_one_repos_commands() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let rule = "When you change a test file, run every test in that file, not a filtered subset.";
    for name in ["build.md", "fix.md"] {
        let shipped = fs::read_to_string(root.join("briefs").join(name)).unwrap();
        for one_repo in [
            "`cargo test <module>`",
            "`cargo test --test",
            "console/check.sh",
        ] {
            assert!(!shipped.contains(one_repo), "{name}: {one_repo}");
        }
        assert!(!shipped.contains("cargo"), "{name}");
        assert!(shipped.contains(rule), "{name}");
        let yard = fs::read_to_string(root.join("deploy/briefs/yard").join(name)).unwrap();
        assert!(yard.contains("`cargo test <module>`"), "{name}");
        assert!(yard.contains(rule), "{name}");
    }
}

/// A first pick is no fallback because a later entry's harness is refused:
/// only an entry before the one chosen is passed over (models.md, section 3).
#[test]
fn a_refused_entry_after_the_one_chosen_is_not_passed_over() {
    let setup = Setup::new("refused-after");
    let list = vec![
        harnessed_entry("example/a-1", "a", "fiber"),
        harnessed_entry("example/b-1", "b", "claude"),
    ];
    let spec = setup.spec(JobKind::Build);
    let refuses =
        |e: &Model| (e.harness.as_deref() == Some("claude")).then(|| "claude".to_string());
    let pick = pick_refused(&list, &spec, refuses);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");
    assert_eq!(pick.skipped, vec![]);

    // The refused entry first is a fallback.
    let list = vec![list[1].clone(), list[0].clone()];
    let pick = pick_refused(&list, &spec, refuses);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");
    assert_eq!(pick.skipped.len(), 1);
}
