//! `yard job end` through the conductor, with the fakes: a build that ends
//! through the tool, one that ends with no result, and the PR description
//! read from the newest author handoff (`docs/design/pipeline.md`, P2).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use yard::conductor::{Conductor, Config, Outcome, ParkReason, Report};
use yard::ports::PortError;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{
    JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState, Pick,
};
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::{PrNumber, TicketId, Tier, Timestamp};

const REPO: &str = "example/widgets";
const PR: PrNumber = PrNumber(1);
const TICKET: &str = "## Problem\n\nA full widget drops items.\n\n## Done when\n\n- [ ] a test\n";

/// A build form that passes.
fn done_form(changed: &str) -> String {
    json!({
        "changed": changed,
        "check": "- `cargo test widget_full`: 1 test passes",
        "left_out": "",
        "weakened": "none",
    })
    .to_string()
}

struct World {
    dir: PathBuf,
    clock: Arc<FakeClock>,
    store: Store,
    github: FakeGitHub,
    jobs: FakeJobRunner,
    git: FakeGit,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("yard-job-end-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        World {
            store: Store::open(&dir.join("yard.db"), clock.clone()).unwrap(),
            dir,
            clock,
            github: FakeGitHub::new(),
            jobs: {
                let jobs = FakeJobRunner::new();
                jobs.through_tool();
                jobs
            },
            git: FakeGit::new(),
        }
    }

    fn ticket(&self) -> TicketId {
        let new = NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "A full widget refuses a fourth item".to_string(),
            body: TICKET.to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        self.store.new_ticket(&new).unwrap().id
    }

    fn run(&self, ticket: TicketId) -> Report {
        self.run_with(ticket, &self.jobs)
    }

    fn run_with(&self, ticket: TicketId, jobs: &dyn JobRunner) -> Report {
        self.try_run(ticket, jobs).unwrap()
    }

    fn try_run(&self, ticket: TicketId, jobs: &dyn JobRunner) -> Result<Report, String> {
        let conductor = Conductor {
            store: &self.store,
            github: &self.github,
            jobs,
            git: &self.git,
            config: Config {
                quota: Default::default(),
                holder: "lane-a".to_string(),
                host: "test-host".to_string(),
                lease: Duration::from_secs(600),
                passes: self.dir.join("passes"),
                deep_paths: Vec::new(),
                ci_start: Duration::from_secs(900),
                required_checks: Vec::new(),
                main_checks: Vec::new(),
                waits: Default::default(),
                environment_hints: Vec::new(),
                docs: Default::default(),
                merge: Default::default(),
                receipt_days: 0,
                check_timeout: std::time::Duration::from_secs(1800),
            },
        };
        conductor.run(ticket).map_err(|halt| format!("{halt:?}"))
    }

    /// A second connection to the store, as the job's `yard job end` has.
    fn opener(&self) -> impl Fn() -> Store + 'static {
        let (path, clock) = (self.dir.join("yard.db"), self.clock.clone());
        move || Store::open(&path, clock.clone()).unwrap()
    }

    /// The next job of `kind` runs `yard job end <outcome>` with `form`.
    fn ends_with(&self, kind: JobKind, ticket: TicketId, outcome: &'static str, form: String) {
        let open = self.opener();
        self.jobs.on_start(kind, move |key| {
            open()
                .end_job_with_form(ticket, Some(key), key, outcome, &form)
                .unwrap();
        });
    }

    fn started(&self, kind: JobKind) -> usize {
        self.jobs
            .started()
            .iter()
            .filter(|spec| spec.kind == kind)
            .count()
    }
}

#[test]
fn a_build_that_records_done_passes_to_the_check_with_no_status_line() {
    let world = World::new("done");
    let ticket = world.ticket();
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
    let body = world.github.body(PR).unwrap();
    assert!(
        body.contains("## What changed\n\n- A full widget refuses a fourth item."),
        "{body}"
    );
    assert!(!body.contains("## Left out"), "{body}");
    assert!(!body.contains("## Weakened tests"), "{body}");
}

#[test]
fn a_build_that_ends_with_no_result_gets_one_more_turn_then_fails() {
    let world = World::new("noresult");
    let ticket = world.ticket();
    for _ in 0..2 {
        let (ended, none) = (JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Build, ended, none, "I stopped.\n");
    }

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("no result recorded"), "{}", park.seen);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    assert!(!builds[0].brief.contains("recorded no result"));
    // The second turn is a fresh job given the brief, what the first left
    // and the way to end.
    let second = &builds[1].brief;
    assert!(second.starts_with(&builds[0].brief), "{second}");
    assert!(
        second.contains("The last turn recorded no result"),
        "{second}"
    );
    assert!(second.contains(" M src/lib.rs"), "{second}");
    assert!(second.contains("yard job end done"), "{second}");
}

#[test]
fn a_build_that_ends_with_no_result_then_records_done_goes_on() {
    let world = World::new("secondturn");
    let ticket = world.ticket();
    for _ in 0..2 {
        let (ended, none) = (JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Build, ended, none, "I stopped.\n");
    }
    // The first build records nothing; the second records `done`.
    world.jobs.on_start(JobKind::Build, |_| {});
    world.ends_with(
        JobKind::Build,
        ticket,
        "done",
        done_form("- The fourth item."),
    );

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 2);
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
    });
    world.ends_with(JobKind::Build, ticket, "question", form.to_string());

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::Questions);
    assert!(park.seen.contains("refuse or evict"), "{}", park.seen);
    assert_eq!(world.started(JobKind::Build), 1);
}

#[test]
fn the_description_holds_the_check_repairs_four_fields() {
    let world = World::new("repair");
    let ticket = world.ticket();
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
        running: Vec::new(),
        base_timed_out: false,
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
    let body = world.github.body(PR).unwrap();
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

#[test]
fn a_build_that_ends_with_status_done_and_no_result_gets_one_more_turn() {
    let world = World::new("statusdone");
    let ticket = world.ticket();
    // The runner calls the job succeeded: its text ends `STATUS: DONE`.
    for _ in 0..2 {
        world.jobs.script_text(
            JobKind::Build,
            JobState::Succeeded,
            JobOutput::None,
            "Built it.\n\nSTATUS: DONE\n",
        );
    }

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("no result recorded"), "{}", park.seen);
    assert_eq!(world.started(JobKind::Build), 2);
    assert_eq!(world.started(JobKind::Check), 0);
}

/// A build that recorded `done` and was then killed, its log ending with
/// `last`, goes on to the check as a build that ended well does.
fn killed_after_done_goes_on(name: &str, last: &str) {
    let world = World::new(name);
    let ticket = world.ticket();
    let text = format!("Writing my closing text.\n{last}");
    world
        .jobs
        .script_text(JobKind::Build, JobState::Failed, JobOutput::None, &text);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 1);
    assert_eq!(world.started(JobKind::Check), 1);
    let body = world.github.body(PR).unwrap();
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

#[test]
fn a_build_whose_harness_failed_follows_the_failure_rules_not_the_extra_turn() {
    let world = World::new("harness");
    let ticket = world.ticket();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Failed,
        JobOutput::None,
        "the backend errored\n",
    );

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(!park.seen.contains("no result recorded"), "{}", park.seen);
    assert_eq!(world.started(JobKind::Build), 1);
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
        self.runner.resume(key, from, spec, prompt)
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
    let text = "```yard-questions\n{\"questions\": []}\n```\n\nSTATUS: DONE";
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
            },
        )]
        .into(),
        idle_secs: 1,
        tool_idle_secs: 3600,
        refuse: Vec::new(),
        session_log: Default::default(),
    };
    let live = LiveJobRunner::new(LiveConfig {
        lease: None,
        credential_config: None,
        url: None,
        token: None,
        api_url: None,
        own_uid_sends: false,
        send_dir: None,
        yard: env!("CARGO_BIN_EXE_yard").into(),
        path: None,
        state: root.join("state"),
        briefs: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs"),
        models,
        check: "true".to_string(),
        check_tests: None,
        base_branch: "main".to_string(),
        clones: root.join("clones"),
        worktrees: root.join("worktrees"),
        check_tmp: root.join("tmp"),
        check_env: Vec::new(),
        check_timeout: Duration::from_secs(60),
        base_timeout: Duration::from_secs(60),
        failed_test_pattern: None,
        running_test_pattern: None,
        job_timeout: Some(Duration::from_secs(600)),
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
