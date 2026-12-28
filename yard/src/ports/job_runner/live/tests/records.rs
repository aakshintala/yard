//! What the runner reads from a job's `record.json`: its fields, text and
//! token counts.

use super::*;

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

    let mut fiber = record;
    fiber["yard"]["deniedEnding"] =
        serde_json::json!(["yard job end question --form - <<'EOF'", "reviewer refused"]);
    fs::write(setup.job_dir(key).join("record.json"), fiber.to_string()).unwrap();
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::DeniedEnding {
            command: "yard job end question --form - <<'EOF'".into(),
            reason: "reviewer refused".into(),
            reading: None,
        }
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

/// Seen on a real run: a reviewer with findings ends on `DONE_WITH_CONCERNS`,
/// and `delegate` records that as the job's status.
#[test]
fn a_review_that_ends_with_concerns_succeeded() {
    let setup = Setup::new("review-concerns");
    let runner = setup.runner();
    let text = "Found a.rs:1: wrong.\n";
    setup.record("DONE_WITH_CONCERNS", text);

    let job = runner
        .start("t-3-review-1-1", &setup.spec(JobKind::Review))
        .unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    for status in ["BLOCKED", "NEEDS_CONTEXT", "ERROR"] {
        let record = serde_json::json!({ "status": status, "result": { "text": text } });
        assert_eq!(
            record_state(JobKind::Review, Some(&record)),
            JobState::Failed,
            "{status}"
        );
    }
}

/// `result` replaces `text` with a new file rather than truncating the old
/// one, so a reader that opened it, or a worker's `fetch` of it, never sees
/// it empty or cut short.
#[test]
fn a_second_result_replaces_text_whole_and_leaves_the_first_readable() {
    use std::os::unix::fs::MetadataExt;
    let setup = Setup::new("text-whole");
    setup.record("DONE", "Built.");
    let runner = setup.runner();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = runner.result(&job).unwrap().log;
    let first = fs::metadata(&log).unwrap().ino();
    let mut open = fs::File::open(&log).unwrap();
    assert_eq!(runner.result(&job).unwrap().log, log);
    assert_ne!(fs::metadata(&log).unwrap().ino(), first);
    let mut text = String::new();
    std::io::Read::read_to_string(&mut open, &mut text).unwrap();
    assert!(text.starts_with("Built."), "{text}");
}

/// A role activation reports no status: its harness gives `DONE` on a
/// clean exit and `ERROR` else, and a `STATUS:` line in its text, typed
/// block or not, is never read (roles.md section 3).
#[test]
fn an_activation_is_judged_by_its_exit_and_never_by_its_text() {
    let state = |kind, status: &str, text: &str| {
        let record = serde_json::json!({ "status": status, "result": { "text": text } });
        record_state(kind, Some(&record))
    };
    for text in [
        "Asked design.\nSTATUS: BLOCKED",
        "Tried.\nSTATUS: NEEDS_CONTEXT",
        "Tried.\nBLOCKED: environment: the disk is full\n",
        "Tried.\nSTATUS: BLOCKED denied: rm x | cwd: . | refused by: guard",
        "Done.",
    ] {
        assert_eq!(
            state(JobKind::Activation, "DONE", text),
            JobState::Succeeded,
            "{text}"
        );
        assert_eq!(
            state(JobKind::Activation, "ERROR", text),
            JobState::Failed,
            "{text}"
        );
    }
    assert_eq!(
        state(JobKind::Build, "BLOCKED", "STATUS: BLOCKED"),
        JobState::Failed
    );
}
