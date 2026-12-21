//! Model jobs end to end: which kinds a runner reads, activations and helpers,
//! reviews and verifies, token counts, keys, and model job timeouts.

use super::*;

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
            auto_mode_settings: None,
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

/// A job the chief or an `owner` token ran outside any activation
/// (t-1211) comes with activation id 0: it is marked delegated and names no
/// activation.
#[test]
fn a_callers_job_is_delegated_and_names_no_activation() {
    assert_eq!(
        helper_env(0),
        vec![("YARD_DELEGATED".to_string(), "1".to_string())]
    );
    assert_eq!(
        helper_env(9),
        vec![
            ("YARD_ACTIVATION".to_string(), "9".to_string()),
            ("YARD_DELEGATED".to_string(), "1".to_string()),
        ]
    );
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
            auto_mode_settings: None,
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

/// A slot helper gets its own job token and build key. An isolated runner
/// without a push credential cannot push even with Git's environment cleared.
#[test]
fn a_slot_helper_runs_with_its_own_token_and_key_and_a_git_that_will_not_push() {
    let setup = Setup::new("slot-helper");
    let mut config = setup.config();
    config.token = Some("host-lane-token".to_string());
    let runner = LiveJobRunner::new(config);
    setup.record("DONE", "Walked every flow.");
    // A checkout of a bare remote, which the job pushes to and fetches.
    let git = |dir: &Path, args: &[&str]| {
        let out = crate::testing::command("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    };
    let remote = setup.root.join("remote.git");
    let checkout = setup.root.join("checkout");
    fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(&setup.root, &["clone", "-q", "remote.git", "checkout"]);
    git(
        &checkout,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
    );
    // An explicit push address, which `pushInsteadOf` alone does not touch.
    git(
        &checkout,
        &["config", "remote.origin.pushurl", remote.to_str().unwrap()],
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 4096];
        let n = stream.read(&mut request).unwrap();
        assert!(String::from_utf8_lossy(&request[..n]).contains("git-receive-pack"));
        stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"git\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    });
    let home = setup.root.join("empty-home");
    fs::create_dir_all(&home).unwrap();
    let pre = format!(
        "(cd '{}' && git push -q origin HEAD:refs/heads/qa; echo $? > \"$dir/push.code\"; \
         git fetch -q origin; echo $? > \"$dir/fetch.code\"; \
         env -i PATH=/usr/bin:/bin HOME='{}' GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0 \
         git push http://{address}/repo.git HEAD:refs/heads/qa; echo $? > \"$dir/clean-push.code\")\n",
        checkout.display(),
        home.display()
    );
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    let activation = super::super::super::ActivationJob {
        id: 9,
        model: "example/reader".to_string(),
        timeout_ms: 60_000,
        token: String::new(),
        compact_window_tokens: 0,
        auto_mode_settings: None,
    };
    let spec = JobSpec {
        models: None,
        head: None,
        kind: JobKind::Helper,
        brief: "Walk the flows.\n".to_string(),
        activation: Some(activation),
        token: Some(super::super::super::LaneToken(
            "yard_helper_own".to_string(),
        )),
        ..setup.spec(JobKind::Helper)
    };
    let order = runner.prepare(&spec).unwrap();
    assert!(slot_helper(&order), "{:?}", order.env);
    let key = "t-0-helper-1000-5";
    let job = runner.launch(key, &order).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let read = |name: &str| fs::read_to_string(setup.bin(name)).unwrap();
    assert_eq!(read("run-1.token"), "yard_helper_own");
    assert_eq!(read("run-1.job"), key);
    assert_eq!(read("run-1.delegated"), "1");
    assert_eq!(read("run-1.activation"), "9\n");
    server.join().unwrap();
    assert_ne!(
        read("clean-push.code").trim(),
        "0",
        "credential-free push is refused"
    );
    assert_ne!(read("push.code").trim(), "0", "a push from it is refused");
    assert_eq!(read("fetch.code").trim(), "0", "a fetch from it works");
    let heads = crate::testing::command("git")
        .args(["for-each-ref", "refs/heads"])
        .current_dir(&remote)
        .output()
        .unwrap();
    assert!(heads.stdout.is_empty(), "{heads:?}");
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
    assert!(prompt.starts_with("# The code-review method\n"), "{prompt}");
    assert!(prompt.contains("\n# Review a ticket\n"), "{prompt}");
    assert!(prompt.contains("## Ticket t-3\n"), "{prompt}");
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

/// Make the job `key` look started `ago`: its supervisor took the lock then.
fn started_ago(setup: &Setup, key: &str, ago: Duration) {
    let lock = setup.root.join(format!("state/{key}/lock"));
    let file = fs::File::open(lock).unwrap();
    file.set_modified(std::time::SystemTime::now() - ago)
        .unwrap();
}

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
    // t-1094: the store names its reason from how the runner says it ended.
    assert_eq!(result.usage.failure.as_deref(), Some("timeout"));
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
        config.job_timeout = Some(Duration::from_secs(2));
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
    assert!(log.contains("ran past its timeout of 2 s"), "{log}");
}
