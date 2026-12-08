//! `yard job end` through the conductor, with the fakes: a build that ends
//! through the tool, one that ends with no result, and the PR description
//! read from the newest author handoff (`docs/design/pipeline.md`, P2).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use yard::conductor::{Conductor, Config, Outcome, ParkReason, Report};
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobKind, JobOutput, JobState};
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
        let conductor = Conductor {
            store: &self.store,
            github: &self.github,
            jobs: &self.jobs,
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
            },
        };
        conductor.run(ticket).unwrap()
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
