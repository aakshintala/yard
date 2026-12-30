//! A build's end and its result form (`docs/design/pipeline.md`, P2): a
//! build that records `done` goes on to the check with its form as the PR's
//! description, one that asks a question parks with it, one killed after it
//! recorded `done` goes on, and a check repair's form replaces the build's in
//! the description.
//!
//! Edit it for: a test of how a build ends through `yard job end` or of the
//! description its form writes.

use crate::StoreConfig;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;
use yard::conductor::{Outcome, ParkReason};
use yard::ports::PortError;
use yard::ports::job_runner::{
    JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState, Pick,
};
use yard::types::Tier;

use super::world::*;
use crate::hermetic;

#[test]
fn a_build_that_records_done_passes_to_the_check_with_no_status_line() {
    let world = World::new("done");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    // No `STATUS:` line in the text, as the brief no longer asks for one.
    let text = "I made the widget refuse a fourth item.\n";
    world
        .jobs
        .script_text(JobKind::Build, JobState::Succeeded, JobOutput::None, text);
    world.ends_with(
        JobKind::Build,
        ticket,
        "done",
        done_form("- A full widget refuses a fourth item."),
    );

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 1);
    assert_eq!(world.started(JobKind::Check), 1);
    let body = world.code_host.body(PR).unwrap();
    assert!(
        body.contains("## What changed\n\n- A full widget refuses a fourth item."),
        "{body}"
    );
    assert!(!body.contains("## Left out"), "{body}");
    assert!(!body.contains("## Weakened tests"), "{body}");
}

#[test]
fn a_build_that_asks_a_question_parks_with_it() {
    let world = World::new("question");
    let ticket = world.ticket();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Asking.\n",
    );
    let form = json!({
        "question": "Should a full widget refuse or evict?",
        "kind": "design",
        "checked": "widgets.md says nothing of a full widget.",
        "summary": "whether a full widget refuses or evicts",
    });
    world.ends_with(JobKind::Build, ticket, "question", form.to_string());

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::Question);
    assert!(park.seen.contains("refuse or evict"), "{}", park.seen);
    assert_eq!(world.started(JobKind::Build), 1);
}

#[test]
fn the_description_holds_the_check_repairs_four_fields() {
    let world = World::new("repair");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Built.\n",
    );
    world.ends_with(
        JobKind::Build,
        ticket,
        "done",
        done_form("- The build's change."),
    );
    // The check fails naming a test, so the build is sent back to repair it.
    let failed = JobOutput::Check {
        failed: vec!["widgets::holds_three".to_string()],
        failed_on_base: Vec::new(),
        exit: "exit 101".to_string(),
        flaky: Vec::new(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        test_report: None,
    };
    world.jobs.script(JobKind::Check, JobState::Failed, failed);
    // The repair's row, seeded with all four fields.
    let open = world.opener();
    world.jobs.on_start(JobKind::Build, move |key| {
        let store = open();
        let job = store
            .jobs(ticket)
            .unwrap()
            .into_iter()
            .find(|job| job.key == key)
            .unwrap();
        let form = json!({
            "changed": "- The repair's change.",
            "check": "- `cargo test holds_three`: passes",
            "left_out": "- The five-item case.",
            "weakened": "- `holds_three` no longer checks the order.",
        });
        store
            .insert_handoff(job.id, ticket, "repair", "done", &form)
            .unwrap();
    });

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 2);
    let body = world.code_host.body(PR).unwrap();
    let order = [
        "## What changed\n\n- The repair's change.",
        "## How to check\n\n- `cargo test holds_three`: passes",
        "## Left out\n\n- The five-item case.",
        "## Weakened tests\n\n- `holds_three` no longer checks the order.",
        "## Done when",
    ];
    let at: Vec<usize> = order
        .iter()
        .map(|part| body.find(part).expect(part))
        .collect();
    assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{body}");
    assert!(!body.contains("The build's change."), "{body}");
}

/// A build that recorded `done` and was then killed, its log ending with
/// `last`, goes on to the check as a build that ended well does.
fn killed_after_done_goes_on(name: &str, last: &str) {
    let world = World::new(name);
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    let text = format!("Writing my closing text.\n{last}");
    world
        .jobs
        .script_text(JobKind::Build, JobState::Failed, JobOutput::None, &text);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 1);
    assert_eq!(world.started(JobKind::Check), 1);
    let body = world.code_host.body(PR).unwrap();
    assert!(body.contains("## What changed\n\n- A change."), "{body}");
}

#[test]
fn a_build_that_records_done_and_then_times_out_goes_on() {
    killed_after_done_goes_on(
        "timeout",
        "yard: the job ran past its timeout of 14400 s and was cancelled\n",
    );
}

#[test]
fn a_build_that_records_done_and_is_then_killed_by_the_idle_watchdog_goes_on() {
    killed_after_done_goes_on(
        "idle",
        "yard: the harness gave no output for 300 s and was stopped\n",
    );
}

/// A stand-in `claude`: run 1, the question pass, is done with no questions;
/// every later run writes its opening text and then nothing, until killed.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
bin=$(dirname "$0")
n=$(( $(cat "$bin/count" 2>/dev/null || echo 0) + 1 ))
echo "$n" > "$bin/count"
head -n 1 > /dev/null
if [ "$n" -eq 1 ]; then cat "$bin/questions.jsonl"; exit 0; fi
cat "$bin/text.jsonl"
while [ -d "$bin" ]; do sleep 0.05; done
"#;

/// The live runner, with every job started in `worktree`, and a build that
/// runs `yard job end done` as soon as it starts.
struct EndsBuild<'a> {
    runner: &'a dyn JobRunner,
    worktree: PathBuf,
    ends: &'a dyn Fn(&str),
}

impl JobRunner for EndsBuild<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.runner.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let spec = JobSpec {
            models: None,
            worktree: self.worktree.clone(),
            ..spec.clone()
        };
        let job = self.runner.start(key, &spec)?;
        if spec.kind == JobKind::Build {
            (self.ends)(key);
        }
        Ok(job)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.runner.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.runner.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.runner.wait(job)
    }
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.runner.wait_for(job, timeout)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.runner.result(job)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.runner.can_resume(job)
    }
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        // The build resumes the question pass's session (t-1083): it runs
        // in the same worktree and records its end as a started build does.
        let spec = JobSpec {
            models: None,
            worktree: self.worktree.clone(),
            ..spec.clone()
        };
        let job = self.runner.resume(key, from, &spec, prompt)?;
        if spec.kind == JobKind::Build {
            (self.ends)(key);
        }
        Ok(job)
    }
}

/// t-229's case, with the real idle watchdog: a build records `done`, goes
/// quiet while it writes its closing text, and the live runner's watchdog
/// kills the process. The ticket is not parked `job_failed`.
#[test]
fn a_build_that_records_done_and_is_killed_by_the_real_idle_watchdog_is_not_failed() {
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;
    use yard::config::Harness;
    use yard::ports::job_runner::live::{Harnesses, LiveConfig, LiveJobRunner, Model};

    let world = World::new("real-watchdog");
    let root = world.dir.join("live");
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, FAKE_CLAUDE).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let line = |value: serde_json::Value| format!("{value}\n");
    let text = "```yard-questions\n{\"questions\": [], \"estimate\": 100}\n```\n\nSTATUS: DONE";
    std::fs::write(
        bin.join("questions.jsonl"),
        line(
            json!({"type": "result", "is_error": false, "session_id": "s-1",
            "result": text, "usage": {"input_tokens": 1, "output_tokens": 1}}),
        ),
    )
    .unwrap();
    let opening = line(json!({"type": "system", "subtype": "init",
        "session_id": "s-2", "model": "m", "claude_code_version": "1"}))
        + &line(json!({"type": "assistant", "message": {"id": "m1",
            "content": [{"type": "text", "text": "Writing my closing text."}]}}));
    std::fs::write(bin.join("text.jsonl"), opening).unwrap();
    let model = Model {
        harness: None,
        model: "example/builder".to_string(),
        effort: None,
        family: "example".to_string(),
        provider: "model:example/builder".to_string(),
        quota_key: None,
        equal: false,
    };
    let mut models = HashMap::new();
    for tier in Tier::ALL {
        for kind in [JobKind::Questions, JobKind::Diagnose, JobKind::Build] {
            models.insert((kind, tier), vec![model.clone()]);
        }
    }
    let harness = Harnesses {
        table: [(
            "claude".to_string(),
            Harness {
                program: claude.display().to_string(),
                models: vec!["example/".to_string()],
                carries_env: true,
                cache_ttl_minutes: None,
            },
        )]
        .into(),
        idle_secs: 1,
        tool_idle_secs: 3600,
        refuse: Vec::new(),
        session_log: Default::default(),
    };
    hermetic::no_rustc_wrapper(&root);
    let live = LiveJobRunner::new(LiveConfig {
        builds: None,
        lease: None,
        credential_config: None,
        url: None,
        token: None,
        api_url: None,
        own_uid_sends: false,
        send_dir: None,
        sender_uid: None,
        test_threads: 4,
        yard: env!("CARGO_BIN_EXE_yard").into(),
        // The test's own PATH, as a config's [jobs] path names its toolchain's.
        path: hermetic::path_with(&["git", "sh"]),
        state: root.join("state"),
        briefs: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("briefs")
            .into(),
        models,
        check: "true".to_string(),
        check_split: None,
        check_tests: None,
        format: None,
        base_branch: "main".to_string(),
        clones: root.join("clones"),
        worktrees: root.join("worktrees"),
        check_tmp: root.join("tmp"),
        check_env: Vec::new(),
        check_timeout: Duration::from_secs(60),
        base_timeout: Duration::from_secs(60),
        failed_test_pattern: None,
        passed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        cache_max_gb: None,
        measure_build: false,
        job_timeout: Some(Duration::from_secs(600)),
        session_keep_days: 60,
        harness,
    });
    let worktree = root.join("worktree");
    std::fs::create_dir_all(&worktree).unwrap();
    let ticket = world.ticket();
    let open = world.opener();
    let form = done_form("- A change.");
    let ends = move |key: &str| {
        open()
            .end_job_with_form(ticket, Some(key), key, "done", &form)
            .unwrap();
    };
    let jobs = EndsBuild {
        runner: &live,
        worktree,
        ends: &ends,
    };

    // The pass goes on past the build to the review, which this host has no
    // model for: that stops the run, where a failed build would have parked.
    let halted = world.try_run(ticket, &jobs);

    let stored = world.store.jobs(ticket).unwrap();
    let build = stored
        .iter()
        .find(|job| job.kind == JobKind::Build)
        .unwrap();
    let stderr = std::fs::read_to_string(root.join("state").join(&build.key).join("stderr"))
        .unwrap_or_default();
    assert!(
        stderr.contains("the harness gave no output for 1 s and was stopped"),
        "the watchdog did not kill the build: {stderr}"
    );
    let halted = halted.err().unwrap_or_default();
    assert!(
        halted.contains("no model configured for review jobs"),
        "{halted}"
    );
    assert_eq!(build.state, Some(JobState::Succeeded), "{build:?}");
}
