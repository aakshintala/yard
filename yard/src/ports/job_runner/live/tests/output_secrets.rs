//! Saved model output and repair briefs must not expose credentials.

use super::*;

#[test]
fn recovery_refuses_an_unreadable_current_credential_inventory() {
    let setup = Setup::new("recovery-inventory");
    let mut config = setup.config();
    config.credential_config = Some(setup.root.join("missing-config"));
    let runner = LiveJobRunner::new(config);
    assert!(runner.output_secrets_checked().is_err());
}

/// Inventory input belongs to one supervisor, never to its model or formatter.
#[test]
fn model_and_formatter_children_can_run_a_supervisor_without_inventory_input() {
    let setup = Setup::new("inventory-not-inherited");
    let lane = setup.repo();
    setup.record("DONE", "built");
    let mut config = setup.config();
    let nested = |name: &str| {
        let dir = setup.root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("kind"), "check").unwrap();
        fs::write(dir.join("findings"), "").unwrap();
        format!(
            "{yard:?} supervise --dir {dir:?} -- /bin/sh -c 'echo nested-check' < /dev/null; echo $? > {status:?}",
            yard = config.yard,
            status = dir.join("status")
        )
    };
    fs::write(setup.bin("claude.pre"), nested("model-child")).unwrap();
    let format = nested("formatter-child");
    config.format = Some(format);
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        worktree: lane,
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    for name in ["model-child", "formatter-child"] {
        let dir = setup.root.join(name);
        assert_eq!(
            fs::read_to_string(dir.join("status")).unwrap().trim(),
            "0",
            "{name}"
        );
        assert_eq!(
            fs::read_to_string(dir.join("stdout")).unwrap(),
            "nested-check\n",
            "{name}"
        );
    }
}

/// A failed model's final form and stderr must not leak into a later brief.
#[test]
fn failed_model_output_is_scrubbed_before_saving_and_repair() {
    let setup = Setup::new("model-output-secrets");
    let key = "ghs_abcdefghijklmnopqrstuvwxyz1234567890";
    let known = "made-up-password-with-no-token-shape";
    let form = serde_json::json!({"error": format!("example FAILED: {key}; {known}")});
    let stream = serde_json::json!({"type":"result", "subtype":"success",
        "is_error":false, "result":form.to_string(), "session_id":"s-1",
        "usage":{"input_tokens":1,"output_tokens":1}});
    fs::write(setup.bin("claude.stdout"), format!("{stream}\n")).unwrap();
    fs::write(setup.bin("claude.exit"), "1").unwrap();
    fs::write(
        setup.bin("claude.stderr"),
        format!("example FAILED: {key}; {known}\n"),
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let mut order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    order.env.push(("EXAMPLE_PASSWORD".into(), known.into()));
    let job = runner.launch("t-3-build-1-1", &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    runner.result(&job).unwrap();
    let dir = setup.job_dir("t-3-build-1-1");
    for file in ["stderr", "record.json", "text"] {
        let saved = fs::read_to_string(dir.join(file)).unwrap();
        assert!(!saved.contains(key), "{file}: {saved}");
        assert!(!saved.contains(known), "{file}: {saved}");
        assert!(saved.contains("example FAILED"), "{file}: {saved}");
    }
    let record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join("record.json")).unwrap()).unwrap();
    let decoded: serde_json::Value =
        serde_json::from_str(record["result"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        decoded["error"],
        "example FAILED: [secret removed]; [secret removed]"
    );
    let mut repair = setup.spec(JobKind::Build);
    repair.repair = Some(CheckFailure {
        tests: vec!["example".into()],
        log: dir.join("stderr").display().to_string(),
        running: None,
    });
    let order = runner.prepare(&repair).unwrap();
    let prompt = order.prompt.unwrap();
    assert!(prompt.contains("example FAILED"), "{prompt}");
    assert!(!prompt.contains(key), "{prompt}");
    assert!(!prompt.contains(known), "{prompt}");
}

/// A supervisor that could not build the remover can log nothing: its job's
/// result is the error yardd alerts the chief on, not an ordinary failure.
#[test]
fn a_supervisor_without_a_remover_makes_the_result_say_so() {
    use crate::values::redact::RemoverFailed;
    let setup = Setup::new("supervisor-remover-failed");
    let runner = LiveJobRunner::new(setup.config());
    for (kind, key) in [("check", "t-3-check-1-1"), ("build", "t-3-build-1-1")] {
        let dir = setup.job_dir(key);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("kind"), kind).unwrap();
        let ran = Err(std::io::Error::other(RemoverFailed));
        let ended = super::super::super::supervise::ended_of(&dir, ran);
        fs::write(dir.join("exit"), ended).unwrap();
        let error = runner.result(&JobHandle(key.to_string())).unwrap_err();
        assert!(
            error.to_string().contains(&RemoverFailed.to_string()),
            "{error}"
        );
    }
}
