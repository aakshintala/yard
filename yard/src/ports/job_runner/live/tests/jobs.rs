use super::*;

/// An entry made after the watch is taken wakes it; with none, it times out.
#[test]
fn a_dir_watch_wakes_for_an_entry_made_after_it_was_taken() {
    let setup = Setup::new("dir-watch");
    let watch = DirWatch::new(&setup.root);
    assert!(!watch.wait(Duration::from_millis(20)));

    fs::write(setup.root.join("made"), "").unwrap();

    assert!(watch.wait(wait::bound()));
}

/// A file in a directory that does not exist yet is waited for too.
#[test]
fn wait_for_file_finds_a_file_in_a_directory_made_later() {
    let setup = Setup::new("wait-nested");
    let path = setup.root.join("later/deeper/file");
    let made = path.clone();
    let (ready, go) = mpsc::channel::<()>();
    let maker = thread::spawn(move || {
        go.recv().unwrap();
        fs::create_dir_all(made.parent().unwrap()).unwrap();
        fs::write(&made, "").unwrap();
    });
    ready.send(()).unwrap();
    wait_for_file(&path);
    maker.join().unwrap();
}

/// D-474-1: without `yard job end` (a `--direct` run), a review, verify or
/// diagnose gives no result, so the conductor starts none; yardd's runner,
/// whose jobs run the tool, reads every kind.
#[test]
fn a_runner_without_the_tool_reads_no_review_verify_or_diagnose() {
    let setup = Setup::new("reads-result");
    let direct = setup.runner();
    for kind in [
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Verify,
        JobKind::Diagnose,
    ] {
        assert!(!direct.reads_result(kind), "{kind:?}");
        assert!(setup.runner().through_tool().reads_result(kind), "{kind:?}");
    }
    for kind in [
        JobKind::Build,
        JobKind::Fix,
        JobKind::Check,
        JobKind::Questions,
    ] {
        assert!(direct.reads_result(kind), "{kind:?}");
    }
}

#[test]
fn an_activation_job_runs_its_brief_on_the_roles_model_with_yard_activation_set() {
    let setup = Setup::new("activation");
    let runner = setup.runner();
    let text = setup.record("DONE", "Closed the topic.");
    let spec = JobSpec {
        models: None,
        head: None,
        kind: JobKind::Activation,
        brief: "## How an activation works\n\nThe brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 120_000,
            permission_wait_secs: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let key = "t-0-activation-1000-9";
    let job = runner.start(key, &spec).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(fs::read_to_string(&result.log).unwrap(), text);
    let prompt = setup.root.join(format!("state/{key}/prompt.md"));
    assert_eq!(fs::read_to_string(&prompt).unwrap(), spec.brief);
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(
        argv.contains("--model\nexample/role\n--permission-mode\nauto\n--effort\nhigh\n"),
        "{argv}"
    );
    let activation = fs::read_to_string(setup.bin("run-1.activation")).unwrap();
    assert_eq!(activation, "9\n");
    let token = fs::read_to_string(setup.bin("run-1.token")).unwrap();
    assert_eq!(token, "role-token-for-9");
    // The harness compacts at the role's window (roles.md section 10).
    let window = fs::read_to_string(setup.bin("run-1.window")).unwrap();
    assert_eq!(window, "120000");
}

/// A helper job (`docs/design/harness.md`, section 1) runs its prompt on
/// the model its activation chose, with `YARD_ACTIVATION` and
/// `YARD_DELEGATED=1`, and with no `YARD_TOKEN`: not the host's lane token,
/// and not one its order's environment names.
#[test]
fn a_helper_job_runs_delegated_with_its_activation_and_no_token() {
    let setup = Setup::new("helper");
    let mut config = setup.config();
    config.token = Some("host-lane-token".to_string());
    let runner = LiveJobRunner::new(config);
    let text = setup.record("DONE", "The diff renames one field.");
    let spec = JobSpec {
        models: None,
        head: None,
        kind: JobKind::Helper,
        brief: "Read the diff and say what it renames.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/reader".to_string(),
            timeout_ms: 60_000,
            token: String::new(),
            compact_window_tokens: 0,
            permission_wait_secs: None,
        }),
        ..setup.spec(JobKind::Helper)
    };
    let mut order = runner.prepare(&spec).unwrap();
    assert_eq!(order.env, helper_env(9));
    assert_eq!(order.token, None);
    // An order that names a token anyway does not pass it on.
    order
        .env
        .push(("YARD_TOKEN".to_string(), "smuggled".to_string()));
    let key = "t-0-helper-1000-4";
    let job = runner.launch(key, &order).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(fs::read_to_string(&result.log).unwrap(), text);
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(argv.contains("--model\nexample/reader\n"), "{argv}");
    let read = |name: &str| fs::read_to_string(setup.bin(name)).unwrap();
    assert_eq!(read("run-1.activation"), "9\n");
    assert_eq!(read("run-1.delegated"), "1");
    assert_eq!(read("run-1.token"), "unset");
    // It ends with no `yard job end`: no job key is set for one.
    assert_eq!(read("run-1.job"), "unset");
}

#[test]
fn a_review_job_runs_in_its_harness_and_its_text_gives_no_findings() {
    let setup = Setup::new("review");
    let runner = setup.runner();
    let text = "Looked at it.\n\n```yard-review\n{\"findings\": [\
        {\"text\": \"a.rs:1: wrong\", \"cause\": \"implementation\"}, \
        {\"text\": \"a.rs:2: untested\", \"cause\": \"test_gap\"}]}\n```\n";
    let text = setup.record("DONE", text);

    let job = runner
        .start("t-3-review-1-1", &setup.spec(JobKind::Review))
        .unwrap();
    assert_eq!(job, JobHandle("t-3-review-1-1".to_string()));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    // Its findings are in its `yard job end` form, never in its text.
    let result = runner.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
    assert_eq!(result.tokens, Some(1200));
    assert_eq!(fs::read_to_string(&result.log).unwrap(), text);

    // The model and effort come from config; the prompt is the review brief
    // filled with the ticket.
    let state = setup.root.join("state");
    let prompt = state.join("t-3-review-1-1/prompt.md");
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(
        argv.contains("--model\nexample/reviewer\n--permission-mode\nauto\n--effort\nmedium\n"),
        "{argv}"
    );
    let cwd = fs::read_to_string(setup.bin("run-1.cwd")).unwrap();
    let worktree = setup.root.join("worktree").canonicalize().unwrap();
    assert_eq!(Path::new(cwd.trim()).canonicalize().unwrap(), worktree);
    let prompt = fs::read_to_string(prompt).unwrap();
    assert!(prompt.starts_with("# Review t-3\n"));
    assert!(prompt.contains("It should hold three items."));
    assert!(!prompt.contains("{{"));
}

/// `docs/design/pipeline.md`, P4: a verify's open ids are in its form, not
/// its text; the runner gives the reading of the host that ran it.
#[test]
fn a_verify_job_lists_the_findings_in_its_prompt_and_returns_its_host_reading() {
    let setup = Setup::new("verify");
    let runner = setup.runner();
    setup.record("DONE", "Checked it.");

    let job = runner
        .start("t-3-verify-1-1", &setup.spec(JobKind::Verify))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(
        matches!(
            runner.result(&job).unwrap().output,
            JobOutput::Reading { ref reading } if !reading.is_empty()
        ),
        "a verify that ended well carries the host's reading"
    );
    let prompt = fs::read_to_string(setup.root.join("state/t-3-verify-1-1/prompt.md")).unwrap();
    assert!(prompt.contains("- [7] (test_gap) The widget drops its fourth item.\n"));
}

#[test]
fn a_finding_that_quotes_a_placeholder_reaches_the_job_as_written() {
    let setup = Setup::new("quoted-placeholder");
    let runner = setup.runner();
    let mut spec = setup.spec(JobKind::Verify);
    spec.findings[0].body = "The brief shows `{{docs}}` and `{{ticket}}` unfilled.".to_string();
    spec.docs = "## Repo docs\n\n- `AGENTS.md`\n".to_string();
    let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(
        prompt.contains("- [7] (test_gap) The brief shows `{{docs}}` and `{{ticket}}` unfilled.\n"),
        "{prompt}"
    );
    spec.docs = String::new();
    let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(prompt.contains("shows `{{docs}}` and"), "{prompt}");
}

#[test]
fn a_job_delegate_does_not_call_done_fails_and_keeps_its_text() {
    let setup = Setup::new("failure");
    let runner = setup.runner();
    let text = setup.record("BLOCKED", "The tests need a database.");

    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
    let kept = fs::read_to_string(&result.log).unwrap();
    assert_eq!(kept, text);
}

#[test]
fn a_job_still_running_when_the_wait_times_out_is_none() {
    let setup = Setup::new("running");
    let runner = setup.runner();
    setup.record("DONE", "Done.");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    // The harness has started and holds.
    wait_for_file(&setup.bin("claude-1.stdin"));

    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(10)).unwrap(),
        None
    );

    fs::remove_file(setup.bin("claude.hold")).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
}

/// An activation's cap counts the tokens a running job has used so far
/// (roles.md section 3): the live runner reads them from the usage events
/// its supervisor has written.
#[test]
fn a_running_job_reports_its_tokens_so_far_and_an_ended_one_its_total() {
    let setup = Setup::new("running-tokens");
    let runner = setup.runner();
    setup.record("DONE", "Done.");
    // A turn that reports its usage, then the harness holds until `go`.
    fs::write(
        setup.bin("claude.pre"),
        r#"while [ ! -f "$dir/turn" ]; do sleep 0.02; done
printf '%s\n' '{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":30000,"output_tokens":584}}}'
while [ ! -f "$dir/go" ]; do sleep 0.02; done
"#,
    )
    .unwrap();
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("claude-1.stdin"));

    // No figure yet: none, not zero.
    assert_eq!(runner.reported_tokens(&job).unwrap(), None);
    fs::write(setup.bin("turn"), "").unwrap();
    wait_until("a token figure", || {
        runner.reported_tokens(&job).unwrap().is_some()
    });
    assert_eq!(runner.reported_tokens(&job).unwrap(), Some(30_584));

    // Ended: the record's input plus output.
    fs::write(setup.bin("go"), "").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(runner.reported_tokens(&job).unwrap(), Some(1_200));
}

#[test]
fn a_job_started_before_a_crash_is_found_by_its_key_and_not_started_twice() {
    let setup = Setup::new("crash");
    setup.record("DONE", "Done.");
    let key = "t-3-build-1-1";
    let started = setup
        .runner()
        .start(key, &setup.spec(JobKind::Build))
        .unwrap();
    // The process that started it is gone; a new one knows only the key.
    let runner = setup.runner();

    assert_eq!(runner.find(key).unwrap(), Some(started.clone()));
    assert_eq!(runner.find("t-3-build-1-2").unwrap(), None);
    assert_eq!(
        runner.start(key, &setup.spec(JobKind::Build)).unwrap(),
        started
    );
    assert_eq!(
        runner.wait_for(&started, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
}

#[test]
fn a_kind_with_no_model_configured_does_not_start() {
    let setup = Setup::new("no-model");
    let error = setup
        .runner()
        .start("t-3-fix-1-1", &setup.spec(JobKind::Fix))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "job_runner: no model configured for fix jobs at tier normal"
    );
    assert_eq!(setup.runs(), 0);
}

#[test]
fn a_key_that_is_not_a_plain_name_is_refused() {
    let setup = Setup::new("bad-key");
    let error = setup.runner().find("../t-3").unwrap_err();
    assert_eq!(
        error.to_string(),
        "job_runner: not a usable job key: \"../t-3\""
    );
}

#[test]
fn the_check_runs_in_the_worktree_with_its_own_temp_dir_which_is_removed_after() {
    let setup = Setup::new("check");
    let mut config = setup.config();
    config.check = "pwd; echo \"$TMPDIR\"; test -d \"$TMPDIR\"".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";

    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = runner.result(&job).unwrap();
    let log = fs::read_to_string(&result.log).unwrap();
    let tmp = setup.root.join("tmp").join(key);
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(Path::new(lines[0]).ends_with("worktree"));
    assert_eq!(lines[1], tmp.display().to_string());
    assert!(!tmp.exists());
    assert_eq!(setup.runs(), 0);

    // An ended check is found by its key, and a new runner reads how it ended.
    let runner = setup.runner();
    assert_eq!(runner.find(key).unwrap(), Some(job.clone()));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
}

/// A check whose rustc wrapper is sccache starts the shared server first,
/// under the parent of every run's `TMPDIR`, so the server's temp dir is still
/// there once the run's own is removed.
#[test]
fn a_check_starts_sccache_with_a_temp_dir_that_outlives_the_run() {
    let setup = Setup::new("check-sccache");
    setup.rustc_wrapper("sccache");
    let mut config = setup.config();
    config.check = "echo \"$TMPDIR\"".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";

    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let tmp = setup.root.join("tmp");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(log.trim(), tmp.join(key).display().to_string());
    let started = fs::read_to_string(setup.root.join("sccache.log")).unwrap();
    let shown = tmp.display();
    assert_eq!(
        started,
        format!("--start-server {shown}\n--show-stats {shown}\n")
    );
    assert!(!tmp.join(key).exists());
    assert!(tmp.is_dir());
}

/// The nearest cargo config decides: a worktree naming another wrapper starts
/// no sccache server.
#[test]
fn a_check_whose_rustc_wrapper_is_not_sccache_starts_no_server() {
    let setup = Setup::new("check-no-sccache");
    setup.rustc_wrapper("ccache");
    let runner = setup.runner();
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(!setup.root.join("sccache.log").exists());
}

/// The check's shell may `cd` before it runs cargo, so a `.cargo` below the
/// worktree root counts too.
#[test]
fn a_check_that_changes_directory_to_an_sccache_config_starts_the_server() {
    let setup = Setup::new("check-sccache-subdir");
    setup.cargo_config("worktree/yard", "config.toml", "sccache");
    setup.stub(&setup.bin("sccache"));
    let started = setup.check_log("cd yard && true").unwrap();
    assert!(started.starts_with("--start-server "));
}

/// Cargo reads `.cargo/config` and ignores `config.toml` beside it.
#[test]
fn a_check_follows_the_cargo_config_file_cargo_reads() {
    let setup = Setup::new("check-sccache-config-file");
    setup.cargo_config("worktree", "config", "sccache");
    setup.cargo_config("worktree", "config.toml", "");
    setup.stub(&setup.bin("sccache"));
    assert!(setup.check_log("true").is_some());

    let setup = Setup::new("check-sccache-config-toml-ignored");
    setup.cargo_config("worktree", "config", "");
    setup.cargo_config("worktree", "config.toml", "sccache");
    setup.stub(&setup.bin("sccache"));
    assert!(setup.check_log("true").is_none());
}

/// A relative wrapper path in a config file is relative to the directory above
/// that config's `.cargo`, not to the check's directory.
#[test]
fn a_check_resolves_a_relative_wrapper_against_its_config() {
    let setup = Setup::new("check-sccache-relative");
    setup.cargo_config(".", "config.toml", "tools/sccache");
    setup.stub(&setup.root.join("tools/sccache"));
    let started = setup.check_log("true").unwrap();
    assert!(started.starts_with("--start-server "));
}

#[test]
fn a_failing_check_fails() {
    let setup = Setup::new("check-fails");
    let mut config = setup.config();
    config.check = "echo broken; exit 3".to_string();
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let exit = fs::read_to_string(setup.root.join("state/t-3-check-1-1/exit")).unwrap();
    assert_eq!(exit, "exit 3");
}

#[test]
fn a_check_that_outlasts_its_timeout_is_killed_and_fails() {
    let setup = Setup::new("check-timeout");
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    config.check_timeout = Duration::from_millis(200);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();

    // A short wait while the check runs says it still runs.
    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(10)).unwrap(),
        None
    );
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "timeout");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("yard: the check timed out after 0.2 s"));
    assert!(!setup.root.join("tmp").join(key).exists());
}

/// Contract test: every record field this adapter reads is one the
/// supervisor writes to `record.json`, and the usage it reads is the
/// harness's.
#[test]
fn the_record_fields_read_are_these_and_the_supervisors_record_has_them() {
    assert_eq!(
        RECORD_FIELDS,
        [
            "/status",
            "/result/text",
            "/result/usage/inputTokens",
            "/result/usage/outputTokens",
            "/result/usage/cacheReadTokens",
            "/result/usage/cacheWriteTokens",
            "/result/costUsd",
            "/result/costEstimated",
        ]
    );
    let setup = Setup::new("contract");
    let line = serde_json::json!({
        "type": "result", "is_error": false, "session_id": "s-1",
        "result": "Renamed the helper in 4 files.\n\nSTATUS: DONE",
        "total_cost_usd": 0.0148,
        "usage": {"input_tokens": 18_234, "output_tokens": 1_207,
                  "cache_read_input_tokens": 9_100, "cache_creation_input_tokens": 0},
    });
    fs::write(setup.bin("claude.stdout"), format!("{line}\n")).unwrap();
    let runner = setup.runner();
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let record: Value =
        serde_json::from_str(&fs::read_to_string(setup.job_dir(key).join("record.json")).unwrap())
            .unwrap();
    for field in RECORD_FIELDS {
        assert!(record.pointer(field).is_some(), "{field} is missing");
    }
    let result = runner.result(&job).unwrap();
    assert_eq!(result.tokens, Some(19_441));
    let usage = result.usage;
    assert_eq!(
        (
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            usage.cache_write_tokens,
            usage.cost_usd,
            usage.harness.as_deref(),
        ),
        (
            Some(18_234),
            Some(1_207),
            Some(9_100),
            Some(0),
            Some(0.0148),
            Some("claude")
        )
    );
    // `delegate`'s own fields are no longer read.
    assert_eq!((usage.cost_per_session, usage.duration_ms), (None, None));
}

#[test]
fn each_model_job_kind_has_a_brief_and_the_examples_in_them_parse() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for kind in [
        JobKind::Diagnose,
        JobKind::Build,
        JobKind::Questions,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Fix,
        JobKind::Verify,
    ] {
        let brief = fs::read_to_string(briefs.join(format!("{kind}.md"))).unwrap();
        assert!(brief.contains("{{brief}}"), "{kind}");
        assert!(brief.contains("Do not delegate further."), "{kind}");
        // A reviewer's example is its `yard job end` form, which the form's
        // own checks take.
        if crate::store::node_of(kind).is_some_and(|node| matches!(node, "review" | "verify")) {
            let example = brief.split("```json\n").nth(1).unwrap();
            let example = example.split("\n```").next().unwrap();
            let form: serde_json::Value = serde_json::from_str(example).unwrap();
            let sent = [FindingId(12), FindingId(14)];
            let node = crate::store::node_of(kind).unwrap();
            let faults = crate::store::reviewer_forms::faults(node, "findings", &form, &sent);
            assert!(faults.is_empty(), "{kind}: {faults:?}");
            assert!(!brief.contains("STATUS:"), "{kind}");
        }
    }
}

/// `docs/design/pipeline.md`, P3: every author brief ends through `yard job
/// end` with its three outcomes, asks for no `STATUS:` line, and each JSON
/// example in it passes its node's form for `done`.
#[test]
fn every_author_brief_ends_through_the_tool_and_its_examples_pass_its_form() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for (name, node) in [
        ("build", "build"),
        ("fix", "fix"),
        ("diagnose", "diagnose"),
        ("questions", "questions"),
        ("merge", "merge"),
    ] {
        let brief = fs::read_to_string(briefs.join(format!("{name}.md"))).unwrap();
        // The questions pass only answers: its form goes on stdin, so it
        // writes no file.
        let end = match name {
            "questions" => "`yard job end <outcome> --form - <<'EOF'`",
            _ => "`yard job end <outcome> --form <file>`",
        };
        assert!(brief.contains(end), "{name}");
        for outcome in ["`done`", "`question`", "`blocked`", "`checked`"] {
            assert!(brief.contains(outcome), "{name}: {outcome}");
        }
        for kind in ["`environment`", "`denied`", "`other`"] {
            assert!(brief.contains(kind), "{name}: {kind}");
        }
        assert!(!brief.contains("STATUS:"), "{name}");
        assert!(!brief.contains("EVIDENCE"), "{name}");
        let examples: Vec<&str> = brief
            .split("```json\n")
            .skip(1)
            .map(|rest| &rest[..rest.find("```").unwrap()])
            .collect();
        assert!(examples.len() <= 2, "{name}");
        for example in examples {
            let checked = crate::store::validate(node, "done", example.trim());
            assert!(checked.is_ok(), "{name}: {example}: {checked:?}");
        }
    }
    for (name, brief) in [
        (
            REPAIR_BRIEF,
            fs::read_to_string(briefs.join(REPAIR_BRIEF)).unwrap(),
        ),
        (
            TASK_QUESTIONS_BRIEF,
            fs::read_to_string(briefs.join(TASK_QUESTIONS_BRIEF)).unwrap(),
        ),
    ] {
        assert!(!brief.contains("STATUS:"), "{name}");
        assert!(!brief.contains("DESCRIPTION:"), "{name}");
    }
}

/// The first sentence of `text` that names `yard job end` and the word
/// "once". A soft-wrapped Markdown line is part of its sentence; a blank
/// line, a list item, a heading or a code fence starts a new one.
fn sentence_with_once_about_job_end(text: &str) -> Option<String> {
    let mut blocks = vec![String::new()];
    for line in text.lines() {
        let trimmed = line.trim_start();
        let starts_block = trimmed.is_empty()
            || trimmed.starts_with(['#', '-', '*', '>'])
            || trimmed.starts_with("```")
            || trimmed
                .split_once(". ")
                .is_some_and(|(n, _)| n.parse::<u32>().is_ok());
        if starts_block {
            blocks.push(String::new());
        }
        let block = blocks.last_mut().unwrap();
        if !block.is_empty() {
            block.push(' ');
        }
        block.push_str(trimmed);
    }
    blocks
        .iter()
        .flat_map(|block| block.split(". "))
        .find(|sentence| {
            sentence.contains("`yard job end")
                && sentence
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|word| word.eq_ignore_ascii_case("once"))
        })
        .map(str::to_string)
}

/// t-507: no brief says "once" about `yard job end`. yard already refuses a
/// second end after `recorded`, and the word led a harness's command
/// reviewer to refuse the agent's first, or a corrected, closing call.
#[test]
fn no_brief_says_once_about_yard_job_end() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for entry in fs::read_dir(&briefs).unwrap() {
        let path = entry.unwrap().path();
        let brief = fs::read_to_string(&path).unwrap();
        assert_eq!(
            sentence_with_once_about_job_end(&brief),
            None,
            "{}",
            path.display()
        );
    }
}

/// The check catches "once" on the same line as `yard job end`, and on the
/// next line of the same sentence, and leaves a separate sentence, list item
/// or paragraph alone.
#[test]
fn the_once_check_follows_sentences_across_soft_line_breaks() {
    let same_line =
        "End by running `yard job end <outcome> --form <file>` once, where it holds JSON.";
    let wrapped =
        "End by running `yard job end <outcome> --form <file>`\nonce, where the file holds JSON.";
    let wrapped_earlier = "End with\n`yard job end`. Then, once\nthe file is ready, stop.";
    for text in [same_line, wrapped] {
        assert!(sentence_with_once_about_job_end(text).is_some(), "{text}");
    }
    let other_sentence = "End with `yard job end`. Run the tests once.";
    let other_paragraph = "End with `yard job end`.\n\nRun the tests once.";
    let other_item = "- End with `yard job end`\n- Run the tests once";
    for text in [wrapped_earlier, other_sentence, other_paragraph, other_item] {
        assert_eq!(sentence_with_once_about_job_end(text), None, "{text}");
    }
}

/// Every brief that carries the ticket names the repo docs: `{{docs}}` is
/// filled with the section the conductor built, and left empty when there
/// is none.
#[test]
fn every_brief_with_the_ticket_fills_the_docs_section() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for entry in fs::read_dir(&briefs).unwrap() {
        let path = entry.unwrap().path();
        let brief = fs::read_to_string(&path).unwrap();
        if brief.contains("{{brief}}") {
            assert!(brief.contains("{{docs}}"), "{}", path.display());
        }
    }

    let setup = Setup::new("docs");
    let runner = LiveJobRunner::new(setup.config());
    let docs = "## Repo docs\n\nRead these files of the repo before you start:\n\n- `AGENTS.md`\n";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        docs: docs.to_string(),
        ..setup.spec(JobKind::Build)
    };
    let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(prompt.contains(&format!("{docs}\n## Ticket\n")), "{prompt}");
    let prompt = runner
        .prepare(&setup.spec(JobKind::Build))
        .unwrap()
        .prompt
        .unwrap();
    assert!(
        !prompt.contains("{{") && !prompt.contains("Repo docs"),
        "{prompt}"
    );
}

/// Both review briefs read the diff against the repo's own base branch.
#[test]
fn a_review_for_a_repo_on_develop_names_origin_develop() {
    let setup = Setup::new("base-branch");
    let mut config = LiveConfig {
        base_branch: "develop".to_string(),
        ..setup.config()
    };
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), reviewer);
    let runner = LiveJobRunner::new(config);
    for kind in [JobKind::Review, JobKind::Behaviour] {
        let prompt = runner.prepare(&setup.spec(kind)).unwrap().prompt.unwrap();
        assert!(
            prompt.contains("`git diff origin/develop...HEAD`"),
            "{kind}: {prompt}"
        );
        assert!(!prompt.contains("{{"), "{kind}: {prompt}");
    }
}

/// A review of a branch behind main (t-506): the diff its brief names is
/// run on a branch whose main gained a config key after the branch's base.
/// The key is not in that diff; the two-end diff against main's tip, which
/// the brief used to name, shows it as removed.
#[test]
fn a_review_of_a_branch_behind_main_does_not_see_mains_later_key_as_removed() {
    let setup = Setup::new("review-merge-base");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), reviewer);
    let runner = LiveJobRunner::new(config);

    let repo = crate::testing::temp_path("review-behind-main");
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = crate::testing::command("git")
            .current_dir(&repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let commit = |file: &str, text: &str, message: &str| {
        std::fs::write(repo.join(file), text).unwrap();
        git(&["add", file]);
        git(&["commit", "--quiet", "-m", message]);
    };
    git(&["init", "--quiet", "-b", "main"]);
    commit("worker.toml", "path = \"/bin\"\n", "base");
    git(&["checkout", "--quiet", "-b", "branch"]);
    commit("feature.txt", "the branch's change\n", "branch");
    git(&["checkout", "--quiet", "main"]);
    commit(
        "worker.toml",
        "path = \"/bin\"\ntest_threads = 2\n",
        "main moves",
    );
    git(&["update-ref", "refs/remotes/origin/main", "main"]);
    git(&["checkout", "--quiet", "branch"]);

    // The tip-of-main diff reads main's key as the branch's removal.
    assert!(git(&["diff", "origin/main", "HEAD"]).contains("-test_threads = 2"));

    for kind in [JobKind::Review, JobKind::Behaviour] {
        let prompt = runner.prepare(&setup.spec(kind)).unwrap().prompt.unwrap();
        let named: Vec<&str> = prompt
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|span| span.starts_with("git diff "))
            .collect();
        assert_eq!(named.len(), 1, "{kind}: the diff the brief names: {prompt}");
        let args: Vec<&str> = named[0].split_whitespace().skip(1).collect();
        let diff = git(&args);
        assert!(diff.contains("+the branch's change"), "{kind}: {diff}");
        assert!(!diff.contains("test_threads"), "{kind}: {diff}");
    }
    let _ = std::fs::remove_dir_all(&repo);
}

/// A check's failed tests are read with the repo's `failed_test_pattern`.
#[test]
fn a_check_reads_its_failed_tests_with_the_repos_pattern() {
    let setup = Setup::new("failed-pattern");
    let runner = LiveJobRunner::new(LiveConfig {
        failed_test_pattern: Some(TestPatterns::One(
            r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$".to_string(),
        )),
        ..setup.config()
    });
    let dir = setup.root.join("state").join("t-3-check-1-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("stdout"),
        "        PASS [   0.003s] widgets store::a\n        FAIL [   0.004s] widgets store::b\n",
    )
    .unwrap();
    let (failed, running) = runner.check_named("t-3-check-1-1").unwrap();
    assert_eq!(failed, ["store::b"]);
    assert!(running.is_empty());
}

/// A check killed at its timeout names the tests still running then, read
/// with the repo's `running_test_pattern`; one that ended on its own names
/// none, whatever its log says.
#[test]
fn a_timed_out_check_reads_its_running_tests_with_the_repos_pattern() {
    let setup = Setup::new("running-pattern");
    let runner = LiveJobRunner::new(LiveConfig {
        running_test_pattern: Some(r"^SLOW (\S+)$".to_string()),
        test_report: None,
        ..setup.config()
    });
    let dir = setup.root.join("state").join("t-3-check-1-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("stdout"),
        "test store::a ... FAILED\nSLOW store::b\ntest store::c has been running for over 60 seconds\n",
    )
    .unwrap();
    fs::write(dir.join("exit"), "exit 101").unwrap();
    let (_, running) = runner.check_named("t-3-check-1-1").unwrap();
    assert!(running.is_empty());
    fs::write(dir.join("exit"), "timeout").unwrap();
    let (failed, running) = runner.check_named("t-3-check-1-1").unwrap();
    assert_eq!(failed, ["store::a"]);
    assert_eq!(running, ["store::b"]);
}

/// The question pass runs after every claim and usually finds nothing, so its
/// brief, as `prepare` assembles it, stays short around the ticket: under 360
/// words for a `task`, which gets the two more checks and the description
/// check again, and under 220 for a `bug` or `sweep`. The description check
/// (`docs/design/descriptions.md`, section 3) is about 90 of them. The
/// `## How to end` section, the form every author brief ends with, is counted
/// on its own: under 280 words.
#[test]
fn the_question_brief_is_short() {
    for (kind, limit) in [
        (TicketKind::Task, 360),
        (TicketKind::Bug, 220),
        (TicketKind::Sweep, 220),
    ] {
        let prompt = question_prompt(kind);
        let ticket = "Add the widget\n\nIt should hold three items.";
        assert!(prompt.contains(ticket), "{prompt}");
        let prompt = prompt.replace(ticket, "");
        let (body, end) = prompt
            .split_once("## How to end")
            .expect("the question brief ends through the tool");
        let words = body.split_whitespace().count();
        assert!(words < limit, "{kind:?}: {words} words");
        let words = end.split_whitespace().count();
        assert!(words < 280, "{kind:?}: how to end: {words} words");
    }
}

/// Only a `task` ticket's question brief asks for the two more checks.
#[test]
fn only_a_task_question_brief_holds_the_two_more_checks() {
    let section =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/questions-task.md"))
            .unwrap();
    assert!(question_prompt(TicketKind::Task).contains(section.trim_end()));
    for kind in [TicketKind::Bug, TicketKind::Sweep] {
        assert!(
            !question_prompt(kind).contains("Two more checks"),
            "{kind:?}"
        );
    }
}

/// A merge repair is a rare job with one narrow instruction: its brief
/// stays under 120 words around the ticket and names every placeholder. The
/// way to end every author brief shares is not counted.
#[test]
fn the_merge_brief_is_short_and_names_main_and_the_files() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/merge.md");
    let brief = fs::read_to_string(path).unwrap();
    for placeholder in ["{{brief}}", "{{main}}", "{{files}}", "{{ticket}}"] {
        assert!(brief.contains(placeholder), "{placeholder}");
    }
    assert!(brief.contains("Do not delegate further."));
    // The way to end, which every author brief shares, is not counted.
    let own = &brief[..brief.find("## How to end").unwrap()];
    // Nor is t-507's open-file limit line, which every brief that runs
    // tests shares until the harness raises its own limit.
    let words = own
        .lines()
        .filter(|line| !line.starts_with("<!-- t-507") && !line.starts_with("On macOS, raise"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("{{brief}}", "")
        .replace("{{docs}}", "")
        .split_whitespace()
        .count();
    assert!(words < 150, "{words} words");
}

/// t-553: a merge repair runs fmt and clippy and the tests of the files the
/// conflict touched, not the whole suite, and leaves main's own failures to
/// main.
#[test]
fn the_merge_brief_runs_the_check_and_the_touched_files_tests() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/merge.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains(
        "Run the repo's check (fmt and clippy) and the tests for the files the conflict touched, through `yard slot run --`. A failure in code identical to main's is main's, not yours: name it in `traps` and finish."
    ));
    assert!(!brief.contains("until it passes"));
    assert!(!brief.contains("committed and the check passes."));
    assert!(brief.contains(
        "the check (fmt and clippy) and the tests for the files the conflict touched pass, or fail only in code identical to main's, named in `traps`."
    ));
}

/// t-553: `reproduce.local` means reproduced on the job's own host, and
/// `ci_job` names the CI job whose environment it fails in.
#[test]
fn the_diagnose_brief_reads_local_as_reproduced_here() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/diagnose.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains(
        "`local` (`true` when the failure reproduces on the host you ran on) and `ci_job` (when `local` is `false`, the CI job in this repo's workflow files whose environment it fails in, or `null` when none does)"
    ));
    assert!(!brief.contains("local check runs"));
}

/// t-553: the reviewer reads the tests the author's `check` names against
/// the diff, and a missing or weak test for a claim is a finding.
#[test]
fn the_review_brief_checks_the_named_tests_against_the_diff() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/review.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains(
        "The author's `check` names the tests it ran: read each against the diff. A claim with no test, or with a test that would pass on broken code, is a `test_gap` finding."
    ));
}

/// A job that builds runs each build through `yard slot run`, so it holds
/// a build slot only while it builds (repos.md section 3).
#[test]
fn the_build_fix_and_merge_briefs_name_yard_slot_run() {
    for brief in ["build", "fix", "merge"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("briefs/{brief}.md"));
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("`yard slot run --"), "{brief}");
    }
}

/// Both question briefs carry the description check of
/// `docs/design/descriptions.md` section 3 word for word, and the brief
/// asks for it in the form's `description`.
#[test]
fn the_question_briefs_carry_the_description_check_word_for_word() {
    let doc = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/design/descriptions.md");
    let doc = fs::read_to_string(doc).unwrap();
    let check = doc
        .lines()
        .find_map(|line| line.strip_prefix("> Does the ticket say"))
        .map(|rest| format!("Does the ticket say{rest}"))
        .unwrap();
    for name in ["questions.md", TASK_QUESTIONS_BRIEF] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("briefs")
            .join(name);
        let brief = fs::read_to_string(path).unwrap();
        assert!(brief.contains(&check), "{name}");
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/questions.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains("`description`: `ok`, `problem`, `after` or `problem,after`"));
}

/// A check names the checkout it runs in as its worktree, for the form check
/// of a `yard job end` it runs.
#[test]
fn the_check_is_told_its_worktree() {
    let setup = Setup::new("check-worktree");
    let mut config = setup.config();
    config.check = "pwd; echo \"$YARD_WORKTREE\"".to_string();
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert!(Path::new(lines[1]).ends_with("worktree"), "{log}");
    // `/tmp` is a link on macOS: compare the directories, not the spellings.
    assert_eq!(
        fs::canonicalize(lines[0]).unwrap(),
        fs::canonicalize(lines[1]).unwrap(),
        "{log}"
    );
}

/// The same as `the_check_is_told_its_worktree`, with the root behind a link
/// as `/tmp` is on macOS.
#[test]
fn the_check_worktree_compares_equal_behind_a_link() {
    let base = crate::testing::temp_path("live-link-base");
    let _ = fs::remove_dir_all(&base);
    crate::testing::remove_at_exit(&base);
    fs::create_dir_all(base.join("real")).unwrap();
    std::os::unix::fs::symlink(base.join("real"), base.join("link")).unwrap();
    let setup = Setup::at(base.join("link/root"));
    let mut config = setup.config();
    config.check = "pwd; echo \"$YARD_WORKTREE\"".to_string();
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert_eq!(lines[0], lines[1], "{log}");
}

/// The check gets an explicit environment: the built-in names, the names in
/// config, and its own `TMPDIR`. A variable of this process that is on
/// neither list, such as the ones cargo sets for tests, is not passed.
#[test]
fn the_check_does_not_inherit_the_runners_environment() {
    let setup = Setup::new("check-env");
    let mut config = setup.config();
    config.check = "env".to_string();
    config.check_env = vec!["CARGO_PKG_NAME".to_string()];
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);

    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let names: Vec<&str> = log
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|l| l.0)
        .collect();
    // hermetic: cargo sets it for every test process; the check must not see it.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert!(!names.contains(&"CARGO_MANIFEST_DIR"), "{names:?}");
    assert!(names.contains(&"CARGO_PKG_NAME"), "{names:?}");
    assert!(names.contains(&"TMPDIR"), "{names:?}");
    assert!(names.contains(&"PATH"), "{names:?}");
    let listed = ["PATH", "HOME", "USER", "LANG", "CARGO_HOME", "RUSTUP_HOME"];
    // What every git process yard starts gets (identities.md, ticket 7).
    let git = [
        "GIT_CONFIG_NOSYSTEM",
        "GIT_CONFIG_GLOBAL",
        "GIT_ALLOW_PROTOCOL",
    ];
    let shell = [
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
        "CARGO_PKG_NAME",
        "TMPDIR",
        "YARD_WORKTREE",
    ];
    for name in names {
        assert!(
            listed.contains(&name) || shell.contains(&name) || git.contains(&name),
            "{name}"
        );
    }
}

/// A check runs with a cleared environment, yet git in the lane's worktree
/// still reaches `yard credential` with the client config.
#[test]
fn a_check_reaches_the_credential_helper_with_its_config() {
    let setup = Setup::new("check-credential");
    let lane = setup.repo();
    let config = setup.root.join("yard.toml");
    let mut git = LiveGit::new(setup.root.join("clones"), setup.root.join("worktrees"));
    git.credential_config = Some(config.clone());
    crate::ports::git::Git::worktree(&git, "example/widgets", TicketId(3)).unwrap();
    // A `yard` that answers only when given a config, as the real one does.
    let yard = setup.bin("yard");
    fs::write(
        &yard,
        "#!/bin/sh\ncat >/dev/null\n[ \"$1\" = --config ] || { echo 'no config' >&2; exit 2; }\n\
         echo \"config=$2\" >&2\nprintf 'username=x-access-token\\npassword=tok\\n'\n",
    )
    .unwrap();
    fs::set_permissions(&yard, fs::Permissions::from_mode(0o755)).unwrap();

    let mut live = setup.config();
    live.check = "printf 'protocol=https\\nhost=github.com\\npath=example/widgets.git\\n\\n' \
                  | GIT_TERMINAL_PROMPT=0 git credential fill"
        .to_string();
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert!(log.contains("password=tok"), "{log}");
    assert!(
        log.contains(&format!("config={}", config.display())),
        "{log}"
    );
}

/// Finding 1: the runner dies after `delegate run` started a job and before
/// its id is recorded. A retry finds the job by its key and starts no second.
#[test]
fn a_runner_dying_before_the_job_id_is_recorded_does_not_start_a_second_job() {
    let setup = Setup::new("id-crash");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let job = setup
        .runner()
        .start(key, &setup.spec(JobKind::Build))
        .unwrap();
    // `delegate run` has begun and printed no id; the runner that started it
    // is gone.
    wait_for_file(&setup.bin("run-started"));
    assert!(!setup.root.join(format!("state/{key}/exit")).exists());

    let runner = setup.runner();
    assert_eq!(runner.find(key).unwrap(), Some(job.clone()));
    assert_eq!(runner.start(key, &setup.spec(JobKind::Build)).unwrap(), job);
    second_supervisor_is_refused(&setup, key);
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);

    fs::write(setup.bin("release"), "").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
}

/// Findings 2 and 4: the runner dies after the check was spawned and before
/// anything of it was recorded. A retry starts no second check, and a new
/// runner reports the check's success from the exit file.
#[test]
fn a_check_whose_runner_died_runs_once_and_its_success_is_recovered() {
    let setup = Setup::new("check-recover");
    let mut config = setup.config();
    let (started, ready) = (setup.root.join("started"), setup.root.join("ready"));
    let release = setup.root.join("release");
    config.check = format!(
        "echo x >> {}; : > {}; while [ ! -f {} ] && [ -d {} ]; do sleep 0.01; done",
        started.display(),
        ready.display(),
        release.display(),
        setup.root.display()
    );
    let key = "t-3-check-1-1";
    let job = LiveJobRunner::new(config.clone())
        .start(key, &setup.spec(JobKind::Check))
        .unwrap();
    wait_for_file(&ready);

    let runner = LiveJobRunner::new(config);
    assert_eq!(runner.find(key).unwrap(), Some(job.clone()));
    assert_eq!(runner.start(key, &setup.spec(JobKind::Check)).unwrap(), job);
    second_supervisor_is_refused(&setup, key);
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);
    assert!(setup.root.join("tmp").join(key).exists());

    fs::write(&release, "").unwrap();
    let runner = setup.runner();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "0");
    assert_eq!(fs::read_to_string(&started).unwrap(), "x\n");
    assert!(!setup.root.join("tmp").join(key).exists());
}

/// Finding 3: with no runner waiting, the supervisor still kills a check
/// that outlasts its timeout and removes its temp dir.
#[test]
fn a_check_times_out_and_its_temp_dir_goes_with_no_runner_waiting() {
    let setup = Setup::new("check-timeout-alone");
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    config.check_timeout = Duration::from_millis(200);
    let key = "t-3-check-1-1";
    let job = LiveJobRunner::new(config)
        .start(key, &setup.spec(JobKind::Check))
        .unwrap();
    // The runner is gone at once; nothing waits on the job.
    let exit = setup.root.join(format!("state/{key}/exit"));
    wait_for_file(&exit);
    assert_eq!(fs::read_to_string(&exit).unwrap(), "timeout");
    assert!(!setup.root.join("tmp").join(key).exists());
    let runner = setup.runner();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("yard: the check timed out after 0.2 s"));
}

/// `wait_gone` blocks while the process runs and returns once it ends.
#[test]
fn wait_gone_returns_only_once_the_process_has_ended() {
    let mut child = crate::testing::command("/bin/sh")
        .args(["-c", "read line"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    assert!(!super::super::wait_gone(pid, Duration::from_millis(50)).unwrap());

    drop(child.stdin.take());
    assert!(super::super::wait_gone(pid, wait::bound()).unwrap());
    child.wait().unwrap();
    assert!(super::super::wait_gone(pid, wait::bound()).unwrap());
}

/// A supervisor killed before it recorded an exit leaves a failed job, and
/// `delegate run`, which it started, does not outlive the recovery.
#[test]
fn a_job_whose_supervisor_died_without_an_exit_is_lost() {
    let setup = Setup::new("supervisor-killed");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    let run = fs::read_to_string(setup.bin("run-started")).unwrap();
    kill_supervisor(&setup, key);
    assert!(running(&run));

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert!(!running(&run));
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "lost");
    assert_eq!(runner.start(key, &setup.spec(JobKind::Build)).unwrap(), job);
    assert_eq!(setup.runs(), 1);
}

/// t-456: a job whose supervisor died before it wrote `record.json` takes
/// its usage from the usage lines of its session log, priced at its model,
/// and is recorded under its order's harness. That each runner writes such
/// lines from its recorded stream is `tests/job_cost.rs`.
#[test]
fn a_lost_job_takes_its_usage_from_its_session_log() {
    let name = "claude";
    let setup = Setup::new("lost-usage");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    // The order as yardd would write it for a priced model on `name`.
    let dir = setup.job_dir(key);
    let mut order: Order =
        serde_json::from_str(&fs::read_to_string(dir.join(ORDER)).unwrap()).unwrap();
    let picked = order.harness.as_mut().unwrap();
    picked.name = name.to_string();
    picked.model = "claude-sonnet-5-5".to_string();
    fs::write(dir.join(ORDER), serde_json::to_string(&order).unwrap()).unwrap();
    let line = |input, output| {
        serde_json::json!({"kind": "usage", "at": 1, "input": input, "output": output,
            "cache_read": 1_000_000, "cache_write": 0})
        .to_string()
    };
    fs::write(
        dir.join(builtin::EVENTS),
        format!("{}\n{}\n", line(400_000, 50_000), line(600_000, 50_000)),
    )
    .unwrap();

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let result = runner.result(&job).unwrap();
    assert_eq!(result.tokens, Some(1_100_000), "{name}");
    let usage = result.usage;
    assert_eq!(usage.harness.as_deref(), Some(name));
    assert_eq!(
        (
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens
        ),
        (Some(1_000_000), Some(100_000), Some(2_000_000))
    );
    // $2 input, $1 output, $0.40 cache reads, per million at Sonnet's price.
    assert_eq!(usage.cost_usd, Some(3.4), "{name}");
    assert_eq!(usage.cost_source(), "estimated");
}

/// t-456: a job that reported no usage has no cost, says so, and still
/// names the runner its order picked.
#[test]
fn a_lost_job_with_no_usage_names_its_runner_and_no_cost() {
    let setup = Setup::new("lost-no-usage");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    let _ = fs::remove_file(setup.job_dir(key).join(builtin::EVENTS));

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let usage = runner.result(&job).unwrap().usage;
    assert_eq!(usage.harness.as_deref(), Some("claude"));
    assert_eq!(usage.cost_usd, None);
    assert_eq!(usage.cost_source(), "none");
}

/// A model job's supervisor killed before it removed the token file: while
/// the file cannot be removed the job is not recorded ended and is not an
/// error either, only still running; a wait already blocked on it retries
/// the removal by itself, and once it works the job is `lost` and the file
/// is gone.
#[test]
fn a_lost_job_whose_token_file_cannot_be_removed_is_not_recorded_ended() {
    let setup = Setup::new("lost-token-held");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    let dir = setup.root.join(format!("state/{key}"));
    let token = dir.join(super::super::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();

    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(300)).unwrap(),
        None
    );
    assert!(!dir.join("exit").exists());

    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| runner.wait(&job));
        let failed = super::super::builtin::failed_removals(&dir);
        wait_until("a retried removal", || {
            super::super::builtin::failed_removals(&dir) > failed
        });
        fs::remove_dir_all(&token).unwrap();
        fs::write(&token, "yard_lane_left").unwrap();
        assert_eq!(waiting.join().unwrap().unwrap(), JobState::Failed);
    });
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "lost");
    assert!(!token.exists());
}

/// A token file the supervisor could not remove when its run ended holds
/// the job: each wait tries the removal again and reads the job as still
/// running, not as an error, and the job is taken as ended, with the end the
/// supervisor recorded, only once the file is gone.
#[test]
fn a_token_file_left_at_the_end_is_removed_on_a_later_wait_before_the_job_ends() {
    let setup = Setup::new("token-retry");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    let dir = setup.root.join(format!("state/{key}"));
    let token = dir.join(super::super::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();
    fs::write(setup.bin("release"), "").unwrap();
    wait_for_file(&dir.join("exit"));

    for _ in 0..2 {
        let failed = super::super::builtin::failed_removals(&dir);
        assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);
        assert!(super::super::builtin::failed_removals(&dir) > failed);
    }

    fs::remove_dir_all(&token).unwrap();
    fs::write(&token, "yard_lane_left").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(!token.exists());
}

/// Finding 2: the supervisor of a check is killed mid-check. Recovery kills
/// the check's whole process group, a background child too, before it
/// reports the job failed, and removes the temp dir.
#[test]
fn a_check_whose_supervisor_died_is_killed_before_it_is_reported_failed() {
    let setup = Setup::new("check-supervisor-killed");
    let mut config = setup.config();
    let pids = setup.root.join("pids");
    config.check = format!(
        "sleep 300 & echo \"$$ $!\" > {pids}.tmp && mv {pids}.tmp {pids}; wait",
        pids = pids.display()
    );
    let key = "t-3-check-1-1";
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    wait_for_file(&pids);
    let pids = fs::read_to_string(&pids).unwrap();
    let pids: Vec<&str> = pids.split_whitespace().collect();
    kill_supervisor(&setup, key);
    assert!(pids.iter().all(|pid| running(pid)));

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    for pid in &pids {
        assert!(!running(pid), "{pid} still runs");
    }
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "lost");
    assert!(!setup.root.join("tmp").join(key).exists());
}

/// Round 4: the supervisor is killed right after it spawns the check, before
/// anything else about the check could be recorded. It was not started by
/// `command`, so it also takes its own session first. Recovery stops what is
/// left in that session, by the pid in `lock` alone, and reports failure.
#[cfg(debug_assertions)]
#[test]
fn a_supervisor_killed_right_after_the_spawn_leaves_nothing_running() {
    use std::os::unix::process::ExitStatusExt;

    let setup = Setup::new("killed-after-spawn");
    let key = "t-3-check-1-1";
    let dir = setup.root.join("state").join(key);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "check").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    let status = crate::testing::command(yard_binary())
        .args(["supervise", "--dir"])
        .arg(&dir)
        .args(["--", "/bin/sh", "-c", "sleep 300"])
        .env(super::super::supervise::DIE_AFTER_SPAWN, "1")
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9));

    let lock = fs::read_to_string(dir.join("lock")).unwrap();
    let sid: i32 = lock.split(' ').next().unwrap().parse().unwrap();
    let in_session = || session_members(sid).unwrap();
    assert!(!in_session().is_empty(), "the check should still run");

    let runner = setup.runner();
    let job = JobHandle(key.to_string());
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert_eq!(in_session(), Vec::<i32>::new());
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "lost");
    // The result carries it, so the conductor reruns the check.
    let JobOutput::Check { exit, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check's output");
    };
    assert_eq!(exit, "lost");
}

/// Finding 3: a job dir that already exists keeps its inputs. A start with
/// another spec, here after a runner died between writing the inputs and
/// launching the supervisor, only reads them.
#[test]
fn an_existing_job_dirs_inputs_are_never_rewritten() {
    let setup = Setup::new("inputs-kept");
    setup.record("DONE", "Checked it.");
    let key = "t-3-verify-1-1";
    let runner = setup.runner();
    runner
        .write_inputs(key, &setup.spec(JobKind::Verify))
        .unwrap();
    let dir = setup.root.join("state").join(key);
    let prompt = fs::read_to_string(dir.join("prompt.md")).unwrap();

    let mut other = setup.spec(JobKind::Verify);
    other.findings[0].id = FindingId(8);
    other.brief = "Something else.".to_string();
    let job = runner.start(key, &other).unwrap();
    assert_eq!(fs::read_to_string(dir.join("findings")).unwrap(), "[7]");
    assert_eq!(fs::read_to_string(dir.join("prompt.md")).unwrap(), prompt);
    assert_eq!(fs::read_to_string(dir.join("kind")).unwrap(), "verify");
    // The job runs with the inputs first written.
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    // No temp dir is left beside the job dirs.
    let left: Vec<_> = fs::read_dir(setup.root.join("state")).unwrap().collect();
    assert_eq!(left.len(), 1);
}

/// Finding 3: a supervisor started on a job dir without its inputs refuses
/// to run, and takes no lock.
#[test]
fn a_supervisor_refuses_a_job_dir_without_its_inputs() {
    let setup = Setup::new("inputs-missing");
    let dir = setup.root.join("state/t-3-build-1-1");
    let marker = setup.root.join("ran");
    for inputs in [
        &[][..],
        &["kind", "findings"][..],
        &["kind", "prompt.md"][..],
    ] {
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for name in inputs {
            let text = if *name == "kind" { "build" } else { "[]" };
            fs::write(dir.join(name), text).unwrap();
        }
        let status = crate::testing::command(yard_binary())
            .args(["supervise", "--dir"])
            .arg(&dir)
            .args(["--", "/bin/sh", "-c"])
            .arg(format!(": > {}", marker.display()))
            .status()
            .unwrap();
        assert_eq!(
            status.code(),
            Some(super::super::supervise::BROKEN),
            "{inputs:?}"
        );
        assert!(!marker.exists());
        assert!(!dir.join("lock").exists());
    }
}

/// Finding 4: a check that leaves its temp dir unreadable (mode 000), the
/// dir itself and one inside it, still has it removed and still passes.
#[test]
fn a_temp_dir_the_check_locked_is_still_removed() {
    let setup = Setup::new("check-tmp-locked");
    let mut config = setup.config();
    config.check = "mkdir -p \"$TMPDIR/sub\" && : > \"$TMPDIR/sub/file\" \
        && chmod 000 \"$TMPDIR/sub\" \"$TMPDIR\""
        .to_string();
    let key = "t-3-check-1-1";
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(!setup.root.join("tmp").join(key).exists());
}

/// The guard unlocks on a panic, which is how a failed `wait` unwinds.
#[test]
fn a_locked_dir_is_unlocked_when_the_test_panics() {
    let setup = Setup::new("unlock-guard");
    let dir = setup.root.join("locked");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let guard = Unlock {
        command: ["chmod", "755"],
        path: dir.clone(),
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = guard;
        panic!("wait failed");
    }));
    assert!(result.is_err());
    let mode = fs::metadata(&dir).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
}

/// Finding 4: when the temp dir still cannot be removed, here because the
/// check locked the dir that holds it, the job fails and says why.
///
/// macOS's immutable flag stops root too. Elsewhere the lock is mode 555,
/// which root ignores, so as root the test skips.
#[test]
fn a_temp_dir_that_cannot_be_removed_fails_the_check() {
    let (lock, unlock) = if cfg!(target_os = "macos") {
        ("chflags uchg \"$TMPDIR/..\"", ["chflags", "nouchg"])
    } else {
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            eprintln!(
                "skipped: root removes a dir under mode 555, and this platform has no lock that stops root"
            );
            return;
        }
        ("chmod 555 \"$TMPDIR/..\"", ["chmod", "755"])
    };
    let setup = Setup::new("check-tmp-stuck");
    let mut config = setup.config();
    config.check = lock.to_string();
    let key = "t-3-check-1-1";
    let tmp_root = setup.root.join("tmp");
    // Held until the end: unlocks even if `start` or `wait` fails.
    let guard = Unlock {
        command: unlock,
        path: tmp_root.clone(),
    };
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    let state = runner.wait(&job).unwrap();
    drop(guard);
    assert_eq!(state, JobState::Failed);
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "cleanup");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let tmp = tmp_root.join(key);
    assert!(
        log.contains(&format!("yard: could not remove {}: ", tmp.display())),
        "{log}"
    );
}

#[test]
fn an_unknown_token_count_is_none_and_a_malformed_one_fails_the_job() {
    let cases = [
        // No usage at all, or only half of it: unknown, the job still counts.
        (
            r#"{"status":"DONE","result":{"text":"ok"}}"#,
            JobState::Succeeded,
            None,
        ),
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":5}}}"#,
            JobState::Succeeded,
            None,
        ),
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":5,"outputTokens":null}}}"#,
            JobState::Succeeded,
            None,
        ),
        // Present and not a whole number: the job failed.
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":"5","outputTokens":2}}}"#,
            JobState::Failed,
            None,
        ),
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":-5,"outputTokens":2}}}"#,
            JobState::Failed,
            None,
        ),
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":1.5,"outputTokens":2}}}"#,
            JobState::Failed,
            None,
        ),
    ];
    // Read as the runner reads the record its supervisor kept.
    for (record, state, tokens) in cases {
        let record: Value = serde_json::from_str(record).unwrap();
        assert_eq!(
            record_state(JobKind::Build, Some(&record)),
            state,
            "{record}"
        );
        assert_eq!(
            super::super::tokens(&record).ok().flatten(),
            tokens,
            "{record}"
        );
    }
}

/// Findings 6 and 7: a `DONE` record with no string text, or no record at
/// all, is a failed job; and a failed job with valid usage keeps its token
/// count.
#[test]
fn a_record_with_no_text_or_none_at_all_fails() {
    for (record, tokens) in [
        (
            r#"{"status":"DONE","result":{"usage":{"inputTokens":3,"outputTokens":4}}}"#,
            Some(7),
        ),
        (
            r#"{"status":"DONE","result":{"text":42,"usage":{"inputTokens":3,"outputTokens":4}}}"#,
            Some(7),
        ),
    ] {
        let record: Value = serde_json::from_str(record).unwrap();
        assert_eq!(
            record_state(JobKind::Build, Some(&record)),
            JobState::Failed
        );
        assert_eq!(
            super::super::tokens(&record).ok().flatten(),
            tokens,
            "{record}"
        );
    }
    assert_eq!(record_state(JobKind::Build, None), JobState::Failed);

    // A harness that ends with no result line leaves a failed job whose
    // log holds no text.
    let setup = Setup::new("bad-record");
    fs::write(setup.bin("claude.stdout"), "not a stream line\n").unwrap();
    let runner = setup.runner();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let result = runner.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
}

#[test]
fn a_failed_job_keeps_its_token_count() {
    let setup = Setup::new("failed-tokens");
    setup.record("BLOCKED", "Stuck.");
    let runner = setup.runner();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert_eq!(runner.result(&job).unwrap().tokens, Some(1200));
}

/// The family rules read the families recorded on the ticket's build and
/// fix jobs, not the config's build list now: a config changed since the
/// build neither blocks a review on another family nor lets one through on
/// the family that wrote the change.
#[test]
fn the_family_rules_are_against_the_recorded_authors() {
    let setup = Setup::new("authors");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Build, Tier::Normal), reviewer.clone());
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Review);
    spec.authors = vec!["example/builder".to_string()];
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "example/reviewer:medium");

    let runner = LiveJobRunner::new(setup.config());
    let mut spec = setup.spec(JobKind::Verify);
    spec.authors = vec![reviewer[0].family.clone()];
    let error = runner.prepare(&spec).unwrap_err();
    assert!(
        error.to_string().contains(
            "no entry of the verify list at tier normal is usable: \
             example/reviewer:medium (family example/reviewer wrote the change)"
        ),
        "{error}"
    );

    // Every tier holds the rule: a deep verify on the builder's family is refused.
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Verify, Tier::Deep), builder.clone());
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Verify);
    (spec.tier, spec.authors) = (Tier::Deep, vec![builder[0].family.clone()]);
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen, None);
}
