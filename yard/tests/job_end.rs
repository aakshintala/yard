//! `yard job end` through the conductor, with the fakes: a build that ends
//! through the tool, one that ends with no result, and the PR description
//! read from the newest author handoff (`docs/design/pipeline.md`, P2).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use yard::conductor::{Conductor, Config, Outcome, ParkReason, Report, Wait};
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::github::{CheckState, PrWait};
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

    /// The code and behaviour reviews approve, each through `yard job end`.
    fn reviews_approve(&self, ticket: TicketId) {
        let none = json!({"findings": []}).to_string();
        self.ends_with(JobKind::Review, ticket, "approved", none.clone());
        self.ends_with(JobKind::Behaviour, ticket, "approved", none);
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
    world.reviews_approve(ticket);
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

#[test]
fn a_build_that_records_done_and_then_times_out_fails() {
    let world = World::new("timeout");
    let ticket = world.ticket();
    let text = "Working.\nyard: the job ran past its timeout of 14400 s and was cancelled\n";
    world
        .jobs
        .script_text(JobKind::Build, JobState::Failed, JobOutput::None, text);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(world.started(JobKind::Build), 1);
    assert_eq!(world.started(JobKind::Check), 0);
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

/// The author's account of its own reasoning, each a value no other part of
/// a brief holds: a reviewer's brief must hold none of them.
const REASONING: [(&str, &str); 4] = [
    (
        "approach",
        "APPROACH-a1f3: the widget counts before it adds",
    ),
    (
        "rejected",
        "REJECTED-b2e4: a bounded queue, dropped as too slow",
    ),
    ("traps", "TRAPS-c3d5: the old test asserted the wrong order"),
    ("state", "STATE-d4c6: nothing left half done"),
];

/// `docs/design/pipeline.md`, P4: a review and a verify end through `yard
/// job end` with their findings in the form, and each is sent the author's
/// four PR fields as claims to check, never its reasoning.
#[test]
fn reviewers_end_through_the_tool_and_are_sent_the_claims_and_never_the_reasoning() {
    let world = World::new("reviewers");
    let ticket = world.ticket();
    let mut form = json!({
        "changed": "- CHANGED-9e1: a full widget refuses a fourth item.",
        "check": "- CHECK-9e2: `cargo test widget_full` passes 1 test",
        "left_out": "LEFT-9e3: the five-item case",
        "weakened": "WEAKENED-9e4: none",
    });
    for (field, value) in REASONING {
        form[field] = json!(value);
    }
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Built.\n",
    );
    world.ends_with(JobKind::Build, ticket, "done", form.to_string());
    // The code review finds one defect; the behaviour review approves; the
    // verify after the fix closes it.
    let finding = json!({"findings": [
        {"text": "src/widget.rs:4: the fourth item is still dropped", "cause": "implementation"}
    ]});
    world.ends_with(JobKind::Review, ticket, "findings", finding.to_string());
    let open = world.opener();
    world.jobs.on_start(JobKind::Verify, move |key| {
        let store = open();
        let closed: serde_json::Map<String, serde_json::Value> = store
            .open_findings(ticket)
            .unwrap()
            .into_iter()
            .map(|finding| (finding.id.to_string(), json!("closed")))
            .collect();
        let form = json!({ "findings": closed }).to_string();
        store
            .end_job_with_form(ticket, Some(key), key, "approved", &form)
            .unwrap();
    });
    world.ends_with(
        JobKind::Behaviour,
        ticket,
        "approved",
        json!({"findings": []}).to_string(),
    );

    for _ in 0..12 {
        // CI passes on each head the fix pushes.
        if let Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
            ..
        } = world.run(ticket).outcome
        {
            let snapshot = FakeGitHub::snapshot(&pushed, CheckState::Passed);
            world.github.set_pr(PR, snapshot).unwrap();
        }
        if world.started(JobKind::Verify) > 0 {
            break;
        }
    }

    // The finding came from the review's form, and the verify's form closed it.
    let findings = world.store.findings(ticket).unwrap();
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(
        findings[0]
            .body
            .contains("the fourth item is still dropped")
    );
    assert!(world.store.open_findings(ticket).unwrap().is_empty());
    let reviewers: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| {
            matches!(
                spec.kind,
                JobKind::Review | JobKind::Behaviour | JobKind::Verify
            )
        })
        .collect();
    let kinds: Vec<JobKind> = reviewers.iter().map(|spec| spec.kind).collect();
    assert_eq!(
        kinds,
        [JobKind::Review, JobKind::Behaviour, JobKind::Verify],
        "{kinds:?}"
    );
    for spec in &reviewers {
        let brief = &spec.brief;
        assert!(brief.contains("## The author's claims"), "{}", spec.kind);
        assert!(brief.contains("claims to run and check"), "{}", spec.kind);
        for claim in ["CHANGED-9e1", "CHECK-9e2", "LEFT-9e3", "WEAKENED-9e4"] {
            assert!(brief.contains(claim), "{}: {claim}", spec.kind);
        }
        for (field, value) in REASONING {
            // Not a byte of it: neither the whole value nor its marker.
            let marker = value.split(':').next().unwrap();
            assert!(!brief.contains(marker), "{}: {field}", spec.kind);
        }
    }
}

/// A review that ends its turn with no `yard job end` gets one more turn,
/// told how to end, and then parks `job_failed`.
#[test]
fn a_review_that_records_no_result_gets_one_more_turn_then_fails() {
    let world = World::new("review-noresult");
    let ticket = world.ticket();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Built.\n",
    );
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));
    for _ in 0..2 {
        world.jobs.script_text(
            JobKind::Review,
            JobState::Succeeded,
            JobOutput::None,
            "Looks fine.\n",
        );
    }

    let mut parked = None;
    for _ in 0..12 {
        if let Outcome::Park(park) = world.run(ticket).outcome {
            parked = Some(park);
            break;
        }
    }

    let park = parked.expect("a park");
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("no result recorded"), "{}", park.seen);
    let reviews: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Review)
        .collect();
    assert_eq!(reviews.len(), 2);
    assert!(
        reviews[1].brief.contains("yard job end approved"),
        "{}",
        reviews[1].brief
    );
    assert!(world.store.findings(ticket).unwrap().is_empty());
}
