//! Saved model output and repair briefs must not expose credentials.

use super::*;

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
