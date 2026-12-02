//! The live runner against a fake `delegate`: a shell script each test
//! writes. `run` prints `job-<n>` and keeps its arguments; `watch` prints the
//! test's `record.json`, or exits 1 while a `<id>.running` file exists.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::store::{Finding, FindingState};
use crate::types::{ReviewId, TicketId};

const FAKE_DELEGATE: &str = r#"#!/bin/sh
dir=$(dirname "$0")
case "$1" in
run)
    n=$(cat "$dir/count" 2>/dev/null || echo 0)
    n=$((n + 1))
    echo "$n" > "$dir/count"
    shift
    echo "$@" > "$dir/run-$n.args"
    echo "job-$n"
    ;;
watch)
    echo "$@" > "$dir/watch.args"
    if [ -f "$dir/$2.running" ]; then echo '{"status":"RUNNING"}'; exit 1; fi
    cat "$dir/record.json"
    ;;
*) exit 2 ;;
esac
"#;

struct Setup {
    root: PathBuf,
}

impl Setup {
    fn new(name: &str) -> Setup {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("yard-live-{}-{n}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("worktree")).unwrap();
        let delegate = root.join("bin/delegate");
        fs::write(&delegate, FAKE_DELEGATE).unwrap();
        fs::set_permissions(&delegate, fs::Permissions::from_mode(0o755)).unwrap();
        Setup { root }
    }

    fn config(&self) -> LiveConfig {
        let model = |name: &str, effort: Option<&str>| Model {
            model: name.to_string(),
            effort: effort.map(str::to_string),
        };
        let models = HashMap::from([
            (JobKind::Build, model("example/builder", None)),
            (JobKind::Review, model("example/reviewer", Some("medium"))),
            (JobKind::Verify, model("example/reviewer", Some("medium"))),
        ]);
        LiveConfig {
            delegate: self.root.join("bin/delegate"),
            state: self.root.join("state"),
            briefs: Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs"),
            models,
            check: "true".to_string(),
            check_tmp: self.root.join("tmp"),
            check_timeout: Duration::from_secs(30),
        }
    }

    fn runner(&self) -> LiveJobRunner {
        LiveJobRunner::new(self.config())
    }

    fn bin(&self, name: &str) -> PathBuf {
        self.root.join("bin").join(name)
    }

    /// What the fake `delegate watch` prints from now on.
    fn record(&self, status: &str, text: &str) {
        let record = serde_json::json!({
            "status": status,
            "result": {
                "status": status,
                "text": text,
                "usage": {"inputTokens": 1000, "outputTokens": 200, "cacheReadTokens": 50},
            },
        });
        fs::write(self.bin("record.json"), record.to_string()).unwrap();
    }

    fn runs(&self) -> usize {
        fs::read_to_string(self.bin("count")).map_or(0, |n| n.trim().parse().unwrap())
    }

    fn spec(&self, kind: JobKind) -> JobSpec {
        let finding = Finding {
            id: FindingId(7),
            review: ReviewId(1),
            body: "The widget drops its fourth item.".to_string(),
            state: FindingState::Open,
        };
        JobSpec {
            ticket: TicketId(3),
            kind,
            worktree: self.root.join("worktree"),
            brief: "Add the widget\n\nIt should hold three items.".to_string(),
            findings: vec![finding],
        }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const MINUTE: Duration = Duration::from_secs(60);

#[test]
fn a_review_job_runs_through_delegate_and_its_findings_block_is_parsed() {
    let setup = Setup::new("review");
    let runner = setup.runner();
    let text =
        "Looked at it.\n\n```yard-review\n{\"findings\": [\"a.rs:1: wrong\"]}\n```\n\nSTATUS: DONE";
    setup.record("DONE", text);

    let job = runner
        .start("t-3-review-1-1", &setup.spec(JobKind::Review))
        .unwrap();
    assert_eq!(job, JobHandle("review:job-1".to_string()));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    // The wait asks `delegate watch` for at most its own timeout.
    let watched = fs::read_to_string(setup.bin("watch.args")).unwrap();
    assert_eq!(watched, "watch job-1 --timeout 60\n");
    let result = runner.result(&job).unwrap();
    let findings = vec!["a.rs:1: wrong".to_string()];
    assert_eq!(result.output, JobOutput::Review { findings });
    assert_eq!(result.tokens, 1200);
    assert_eq!(fs::read_to_string(&result.log).unwrap(), text);

    // The model and effort come from config; the prompt is the review brief
    // filled with the ticket.
    let state = setup.root.join("state");
    let prompt = state.join("t-3-review-1-1.prompt.md");
    let args = fs::read_to_string(setup.bin("run-1.args")).unwrap();
    let worktree = setup.root.join("worktree");
    let expected = format!(
        "--model example/reviewer:medium --cwd {} --prompt-file {}\n",
        worktree.display(),
        prompt.display()
    );
    assert_eq!(args, expected);
    let prompt = fs::read_to_string(prompt).unwrap();
    assert!(prompt.starts_with("# Review t-3\n"));
    assert!(prompt.contains("It should hold three items."));
    assert!(!prompt.contains("{{"));
}

#[test]
fn a_verify_job_lists_the_findings_in_its_prompt_and_returns_the_open_ids() {
    let setup = Setup::new("verify");
    let runner = setup.runner();
    setup.record("DONE", "```yard-verify\n{\"open\": [7]}\n```\nSTATUS: DONE");

    let job = runner
        .start("t-3-verify-1-1", &setup.spec(JobKind::Verify))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let open = vec![FindingId(7)];
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Verify { open }
    );
    let prompt = fs::read_to_string(setup.root.join("state/t-3-verify-1-1.prompt.md")).unwrap();
    assert!(prompt.contains("- [7] The widget drops its fourth item.\n"));
}

#[test]
fn a_job_delegate_does_not_call_done_fails_and_keeps_its_text() {
    let setup = Setup::new("failure");
    let runner = setup.runner();
    setup.record("BLOCKED", "The tests need a database.\n\nSTATUS: BLOCKED");

    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
    let kept = fs::read_to_string(&result.log).unwrap();
    assert_eq!(kept, "The tests need a database.\n\nSTATUS: BLOCKED");
}

#[test]
fn a_review_whose_output_does_not_parse_fails_with_the_raw_text_kept() {
    for text in [
        "No findings, looks good.\n\nSTATUS: DONE",
        "```yard-review\n{\"findings\": \"none\"}\n```\nSTATUS: DONE",
        "```yard-review\n{\"findings\": [], \"approve\": true}\n```\nSTATUS: DONE",
    ] {
        let setup = Setup::new("unparseable");
        let runner = setup.runner();
        setup.record("DONE", text);
        let job = runner
            .start("t-3-review-1-1", &setup.spec(JobKind::Review))
            .unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(JobState::Failed)
        );
        let result = runner.result(&job).unwrap();
        assert_eq!(result.output, JobOutput::None);
        assert_eq!(fs::read_to_string(&result.log).unwrap(), text);
    }
}

#[test]
fn a_job_still_running_when_the_wait_times_out_is_none() {
    let setup = Setup::new("running");
    let runner = setup.runner();
    setup.record("DONE", "STATUS: DONE");
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    fs::write(setup.bin("job-1.running"), "").unwrap();

    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(10)).unwrap(),
        None
    );
    let watched = fs::read_to_string(setup.bin("watch.args")).unwrap();
    assert_eq!(watched, "watch job-1 --timeout 1\n");

    fs::remove_file(setup.bin("job-1.running")).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
}

#[test]
fn a_job_started_before_a_crash_is_found_by_its_key_and_not_started_twice() {
    let setup = Setup::new("crash");
    setup.record("DONE", "STATUS: DONE");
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
    assert_eq!(setup.runs(), 1);
    assert_eq!(
        runner.wait_for(&started, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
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
        "job_runner: no model configured for fix jobs"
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
        runner.wait_for(&job, MINUTE).unwrap(),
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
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
    let exit = fs::read_to_string(setup.root.join("state/t-3-check-1-1.check.exit")).unwrap();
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
    let begun = Instant::now();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert!(begun.elapsed() < Duration::from_secs(5));
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}.check.exit"))).unwrap();
    assert_eq!(exit, "timeout");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("yard: the check timed out after 0.2 s"));
    assert!(!setup.root.join("tmp").join(key).exists());
}

/// Contract test: every `delegate` record field this adapter reads, checked
/// against the record shape `delegate` documents. A field `delegate` renames
/// or drops shows up here.
#[test]
fn the_record_fields_read_are_these_and_the_documented_record_has_them() {
    assert_eq!(
        RECORD_FIELDS,
        [
            "/status",
            "/result/text",
            "/result/usage/inputTokens",
            "/result/usage/outputTokens"
        ]
    );
    let documented = r#"{"status":"DONE","result":{"status":"DONE","text":"Renamed the helper in 4 files.\n\nSTATUS: DONE","sessionId":"7c1e0a52-3b9f-4e0c-9a55-0d6f1b2c8e41","backend":"cursor","model":"model-id","usage":{"inputTokens":18234,"outputTokens":1207,"cacheReadTokens":9100,"cacheWriteTokens":0},"costUsd":0.0148,"costEstimated":true,"durationMs":84213,"jobId":"d2f4a8e6-51c7-4b3a-8f90-6e1a7c3b5d02"},"supervisorPid":48213}"#;
    let record: Value = serde_json::from_str(documented).unwrap();
    for field in RECORD_FIELDS {
        assert!(record.pointer(field).is_some(), "{field} is missing");
    }

    // Those fields alone are enough for a whole result.
    let setup = Setup::new("contract");
    let only = r#"{"status":"DONE","result":{"text":"STATUS: DONE","usage":{"inputTokens":3,"outputTokens":4}}}"#;
    fs::write(setup.bin("record.json"), only).unwrap();
    let runner = setup.runner();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(runner.result(&job).unwrap().tokens, 7);
}

#[test]
fn each_model_job_kind_has_a_brief_and_the_examples_in_them_parse() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for kind in [
        JobKind::Diagnose,
        JobKind::Build,
        JobKind::Review,
        JobKind::Fix,
        JobKind::Verify,
    ] {
        let brief = fs::read_to_string(briefs.join(format!("{kind}.md"))).unwrap();
        assert!(brief.contains("{{brief}}"), "{kind}");
        assert!(brief.contains("Do not delegate further."), "{kind}");
        assert!(parse_output(kind, &brief).is_some(), "{kind}");
    }
}
