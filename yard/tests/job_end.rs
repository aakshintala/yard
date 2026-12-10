//! `yard job end` through the conductor, with the fakes: a build that ends
//! through the tool, one that ends with no result, and the PR description
//! read from the newest author handoff (`docs/design/pipeline.md`, P2); the
//! fix, diagnosis, question pass and check repair ending through it too, a
//! `question` that parks for the role its kind names, and `blocked` raising
//! today's parks (P3).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use yard::conductor::{Conductor, Config, Event, Outcome, ParkReason, Report, Step, Wait};
use yard::ports::PortError;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::github::{CheckState, PrWait};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{
    Diagnosis, JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState, Pick,
};
use yard::store::{NewTicket, Store, StoreError, TicketKind};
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

    /// A task whose question pass finds no question: it ends `done` with
    /// an empty list, as every author job ends through the tool here.
    fn ticket(&self) -> TicketId {
        let ticket = self.ticket_of(TicketKind::Task);
        self.no_questions(ticket);
        ticket
    }

    /// A ticket of `kind` whose question pass a test scripts itself.
    fn ticket_of(&self, kind: TicketKind) -> TicketId {
        let new = NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "A full widget refuses a fourth item".to_string(),
            body: TICKET.to_string(),
            kind,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        self.store.new_ticket(&new).unwrap().id
    }

    /// The next question pass finds no question.
    fn no_questions(&self, ticket: TicketId) {
        let form = json!({"questions": []}).to_string();
        self.ends_with(JobKind::Questions, ticket, "done", form);
    }

    /// The events of the ticket's record, by name.
    fn named(&self, ticket: TicketId, name: &str) -> Vec<serde_json::Value> {
        self.store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == name)
            .map(|event| event.payload)
            .collect()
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
                merge_check: None,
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

    /// The code and behaviour reviews approve, each through `yard job end`.
    fn reviews_approve(&self, ticket: TicketId) {
        let none = json!({"findings": []}).to_string();
        self.ends_with(JobKind::Review, ticket, "approved", none.clone());
        self.ends_with(JobKind::Behaviour, ticket, "approved", none);
    }

    /// The next verify closes every finding it was sent, through its form.
    fn verify_closes(&self, ticket: TicketId) {
        let open = self.opener();
        self.jobs.on_start(JobKind::Verify, move |key| {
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
    world.verify_closes(ticket);
    // The newest author handoff is the fix's: its four fields reach the
    // verify, and its reasoning, like the build's, never.
    let fix = json!({
        "changed": "- CHANGED-9e1: a full widget refuses a fourth item.",
        "check": "- CHECK-9e2: `cargo test widget_full` passes 1 test",
        "left_out": "LEFT-9e3: the five-item case",
        "weakened": "WEAKENED-9e4: none",
        "approach": REASONING[0].1,
    });
    world.ends_with(JobKind::Fix, ticket, "done", fix.to_string());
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

/// A review that recorded `approved` and was then killed by the idle
/// watchdog while it wrote its closing text ended its work: its form decides,
/// as an author's `done` does, and the review is neither failed nor retried.
#[test]
fn a_review_that_records_its_form_and_is_then_killed_is_not_failed() {
    let world = World::new("review-killed");
    let ticket = world.ticket();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Built.\n",
    );
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));
    world.reviews_approve(ticket);
    world.jobs.script_text(
        JobKind::Review,
        JobState::Failed,
        JobOutput::None,
        "Writing my closing text.\nyard: the harness gave no output for 300 s and was stopped\n",
    );

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Review), 1);
}

/// A review that finds three findings, ids 1 to 3, through its form; the
/// behaviour review approves and the verify after the fix closes what it
/// was sent.
fn three_findings(world: &World, ticket: TicketId) {
    let findings = json!({"findings": [
        {"text": "a.rs:1: one", "cause": "implementation"},
        {"text": "b.rs:2: two", "cause": "implementation"},
        {"text": "c.rs:3: three", "cause": "implementation"},
    ]});
    world.ends_with(JobKind::Review, ticket, "findings", findings.to_string());
    world.ends_with(
        JobKind::Behaviour,
        ticket,
        "approved",
        json!({"findings": []}).to_string(),
    );
    world.verify_closes(ticket);
}

/// P3: a fix ends through the tool. Its `claims` replace the finding lines:
/// a finding with no `fixed` claim is unclaimed and shown to the verify
/// first, with its claim beside it. Its `evidence` replaces the `EVIDENCE`
/// blocks: recorded on a finding it was sent, noted and left out for one it
/// was not, and listed in the PR's description.
#[test]
fn a_fix_ends_through_the_tool_with_its_claims_and_evidence() {
    let world = World::new("fix");
    let ticket = world.ticket();
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    three_findings(&world, ticket);
    let form = json!({
        "changed": "- A full widget refuses a fourth item.",
        "check": "- `cargo test widget_full`: 1 test passes",
        "left_out": "",
        "weakened": "none",
        "claims": {
            "F-1": {"claim": "fixed", "line": "a.rs:1 one_is_kept"},
            "F-3": {"claim": "not_a_defect", "line": "c.rs:3 is right as it is"},
        },
        "evidence": {
            "F-2": "`cargo test two` run 10 times\n10 of 10 passed",
            "F-9": "not sent",
        },
    });
    world.ends_with(JobKind::Fix, ticket, "done", form.to_string());

    // The fix's commit is pushed: GitHub shows it green on the next pass.
    let mut report = world.run(ticket);
    if let Outcome::Wait {
        on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
        ..
    } = &report.outcome
    {
        let green = FakeGitHub::snapshot(pushed, CheckState::Passed);
        world.github.set_pr(PR, green).unwrap();
        report = world.run(ticket);
    }

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let fixed = &world.named(ticket, "fix.done")[0];
    assert_eq!(fixed["findings"], json!([1, 2, 3]));
    assert_eq!(fixed["unclaimed"], json!([2, 3]));
    assert_eq!(
        fixed["claims"],
        json!([
            [1, "fixed: a.rs:1 one_is_kept"],
            [3, "not_a_defect: c.rs:3 is right as it is"]
        ])
    );
    assert_eq!(
        fixed["evidence_notes"],
        json!([{"finding": 9, "case": "not_sent"}])
    );
    let evidence = world.named(ticket, "finding.evidence");
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0]["finding"], 2);
    assert_eq!(
        evidence[0]["text"],
        "`cargo test two` run 10 times\n10 of 10 passed"
    );

    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    let ids: Vec<i64> = verify.findings.iter().map(|f| f.id.0).collect();
    assert_eq!(ids, [2, 3, 1]);
    let bodies: Vec<&str> = verify.findings.iter().map(|f| f.body.as_str()).collect();
    assert!(
        bodies[0].contains("The fix's claim: unclaimed: the fix gave no claim for it"),
        "{}",
        bodies[0]
    );
    assert!(bodies[0].contains("    > 10 of 10 passed"), "{}", bodies[0]);
    assert!(
        bodies[1].ends_with("The fix's claim: unclaimed: not_a_defect: c.rs:3 is right as it is"),
        "{}",
        bodies[1]
    );
    assert!(
        bodies[2].ends_with("The fix's claim: fixed: a.rs:1 one_is_kept"),
        "{}",
        bodies[2]
    );
    assert!(
        verify.brief.contains("- F-1: fixed: a.rs:1 one_is_kept"),
        "{}",
        verify.brief
    );
    assert!(
        verify
            .brief
            .contains("- id 9: the fix gave evidence for it though it was not sent it"),
        "{}",
        verify.brief
    );
    let body = world.github.body(PR).unwrap();
    assert!(body.contains("## Evidence"), "{body}");
    assert!(body.contains("  > 10 of 10 passed"), "{body}");
    assert!(
        body.contains("## What changed\n\n- A full widget refuses a fourth item."),
        "{body}"
    );
}

/// P3: a fix whose text has the old finding lines and `EVIDENCE` blocks,
/// and no form, claims nothing: the text is not read.
#[test]
fn a_fix_whose_text_has_finding_lines_and_no_form_claims_nothing() {
    let world = World::new("fixtext");
    let ticket = world.ticket();
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    three_findings(&world, ticket);
    let text = "F-1: FIXED a.rs:1 t\nF-2: FIXED b.rs:2 t\nF-3: FIXED c.rs:3 t\n\
                EVIDENCE F-2:\nmeasured\n\nSTATUS: DONE\n";
    for _ in 0..2 {
        world
            .jobs
            .script_text(JobKind::Fix, JobState::Succeeded, JobOutput::None, text);
    }

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("no result recorded"), "{}", park.seen);
    assert!(world.named(ticket, "fix.done").is_empty());
    assert!(world.named(ticket, "finding.evidence").is_empty());
}

/// P3: a diagnosis ends through the tool. Its verdict is the form's, and
/// the build is sent its cause, reproduction and symptoms.
#[test]
fn a_diagnosis_ends_through_the_tool_and_the_build_reads_its_handoff() {
    let world = World::new("diagnose");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    let form = json!({
        "verdict": "confirmed",
        "symptoms": "A full widget drops its fourth item.",
        "cause": "push ignores the capacity check.",
        "file": "src/widget.rs",
        "line": 42,
        "reproduce": {"test": "widget::drops_fourth_item", "command": null, "local": true, "ci_job": null},
        "traps": "the old test hid it",
    });
    world.ends_with(JobKind::Diagnose, ticket, "done", form.to_string());
    // No `yard-diagnosis` block in its text: none is read.
    world.jobs.script_text(
        JobKind::Diagnose,
        JobState::Succeeded,
        JobOutput::None,
        "Found it.\n",
    );
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let events = world.store.events(ticket).unwrap();
    let row = events
        .iter()
        .find(|row| row.name == "diagnose.done")
        .unwrap();
    let Event::Diagnosed { verdict, .. } = Event::from_row(row).unwrap() else {
        panic!("{row:?}");
    };
    assert_eq!(
        verdict,
        Some(Diagnosis::Confirmed {
            file: "src/widget.rs".to_string(),
            line: 42,
            test: Some("widget::drops_fourth_item".to_string()),
            command: None,
            local: true,
            ci_job: None,
        })
    );
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    for part in [
        "Cause: `src/widget.rs:42`",
        "Reproduction, a test: `widget::drops_fourth_item`",
        "Symptoms: A full widget drops its fourth item.",
        "Cause: push ignores the capacity check.",
    ] {
        assert!(build.brief.contains(part), "{part}: {}", build.brief);
    }
    assert!(!build.brief.contains("Found it."), "{}", build.brief);
}

/// P3: a diagnosis that found no cause ends `done` with what it ruled out,
/// and parks `cause_not_found` as before.
#[test]
fn a_diagnosis_that_found_no_cause_parks_cause_not_found() {
    let world = World::new("notfound");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    let form = json!({
        "verdict": "not_found",
        "symptoms": "A full widget drops its fourth item.",
        "ruled_out": ["the parser: widget::parses_full_list passes"],
    });
    world.ends_with(JobKind::Diagnose, ticket, "done", form.to_string());

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::CauseNotFound);
    assert!(park.seen.contains("the parser"), "{}", park.seen);
}

/// P3: a question pass ends through the tool: its questions park
/// `questions` as before, and its `description` is read from the form.
#[test]
fn a_question_pass_ends_through_the_tool() {
    let world = World::new("questions");
    let ticket = world.ticket_of(TicketKind::Task);
    let form = json!({"questions": ["Refuse or drop a fifth item?"], "description": "problem"});
    world.ends_with(JobKind::Questions, ticket, "done", form.to_string());

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::Questions);
    assert!(park.seen.contains("Refuse or drop"), "{}", park.seen);
    let asked = &world.named(ticket, "questions.done")[0];
    assert_eq!(asked["description"], "problem");
    assert!(asked.get("warning").is_none(), "{asked}");
}

/// P3: a `question` parks with reason `question`, for the role its kind
/// names: `design` to surveyor, `process` to flywheel, `tools` to
/// switchyard. The park's text carries the question and what was checked.
#[test]
fn a_question_parks_for_the_role_its_kind_names() {
    for (kind, role) in [
        ("design", "surveyor"),
        ("process", "flywheel"),
        ("tools", "switchyard"),
    ] {
        let world = World::new(&format!("route-{kind}"));
        let ticket = world.ticket();
        let form = json!({
            "question": "Refuse or evict? Refuse keeps the API.",
            "kind": kind,
            "checked": "docs/widgets.md, all of it",
        });
        world.ends_with(JobKind::Build, ticket, "question", form.to_string());

        let report = world.run(ticket);

        let Outcome::Park(park) = report.outcome else {
            panic!("expected a park: {report:?}");
        };
        assert_eq!(park.reason, ParkReason::Question, "{kind}");
        assert_eq!(park.step, Step::Build, "{kind}");
        assert!(park.seen.contains("Refuse or evict?"), "{}", park.seen);
        assert!(park.seen.contains("docs/widgets.md"), "{}", park.seen);
        let parked = world.named(ticket, "parked");
        assert_eq!(parked[0]["reason"], "question", "{kind}");
        assert_eq!(parked[0]["for"], role, "{kind}");
    }
}

/// A build that asked a question while the runner read success is not
/// adopted as the finished build after the answer: the build runs again.
#[test]
fn an_answered_question_build_is_not_adopted_as_done() {
    let world = World::new("answer-not-adopted");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Asking.\n",
    );
    let form = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs"});
    world.ends_with(JobKind::Build, ticket, "question", form.to_string());
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    let answered = Event::QuestionAnswered {
        by: "surveyor".to_string(),
        then: None,
    };
    let (name, payload) = answered.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
    world
        .store
        .append_event(ticket, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    world.ends_with(JobKind::Build, ticket, "done", done_form("- Refuses."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 2);
}

/// A check repair that asked a question while the runner read success is not
/// adopted as the finished repair after the answer: the repair runs again.
#[test]
fn an_answered_question_check_repair_is_not_adopted_as_done() {
    let world = World::new("answer-repair");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Built.\n",
    );
    let failed = JobOutput::Check {
        failed: vec!["widgets::holds_three".to_string()],
        failed_on_base: Vec::new(),
        exit: "exit 101".to_string(),
        running: Vec::new(),
        base_timed_out: false,
        flaky: Vec::new(),
    };
    world.jobs.script(JobKind::Check, JobState::Failed, failed);
    // The build ends done, its repair asks, the repair again ends done.
    let question = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs"});
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));
    world.ends_with(JobKind::Build, ticket, "question", question.to_string());
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));
    let Outcome::Park(park) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(park.reason, ParkReason::Question, "{}", park.seen);
    let answered = Event::QuestionAnswered {
        by: "surveyor".to_string(),
        then: None,
    };
    let (name, payload) = answered.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
    world
        .store
        .append_event(ticket, "unparked", &json!({"by": "surveyor"}))
        .unwrap();

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 3);
}

/// P3: an answer runs the node that asked again; one that names an earlier
/// node with `--then` runs that node first.
#[test]
fn an_answer_runs_the_node_again_or_the_one_then_names() {
    for then in [None, Some("questions")] {
        let world = World::new(&format!("answer-{}", then.unwrap_or("same")));
        let ticket = world.ticket();
        world.reviews_approve(ticket);
        let form = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs"});
        world.ends_with(JobKind::Build, ticket, "question", form.to_string());
        let Outcome::Park(park) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(park.reason, ParkReason::Question);

        // What `yard answer` writes.
        let answered = Event::QuestionAnswered {
            by: "surveyor".to_string(),
            then: then.map(str::to_string),
        };
        let (name, payload) = answered.to_row().unwrap();
        world.store.append_event(ticket, &name, &payload).unwrap();
        world
            .store
            .append_event(ticket, "unparked", &json!({"by": "surveyor"}))
            .unwrap();
        if then.is_some() {
            world.no_questions(ticket);
        }
        world.ends_with(JobKind::Build, ticket, "done", done_form("- Refuses."));

        let report = world.run(ticket);

        assert_eq!(report.outcome, Outcome::Done, "{then:?}: {report:?}");
        assert_eq!(world.started(JobKind::Build), 2, "{then:?}");
        let questions = match then {
            Some(_) => 2,
            None => 1,
        };
        assert_eq!(world.started(JobKind::Questions), questions, "{then:?}");
    }
}

/// P3: `blocked` carries its kind and details and raises today's parks:
/// `environment` and `denied` park for switchyard with no retry, `other`
/// parks `job_failed`, each with its details.
#[test]
fn a_blocked_job_raises_todays_parks() {
    let cases = [
        (
            json!({"kind": "environment", "details": "cargo test killed: signal 9"}),
            ParkReason::Environment,
        ),
        (
            json!({"kind": "denied", "details": "a push", "command": "git push",
                   "cwd": "/w", "refused": "no pushes"}),
            ParkReason::Denied,
        ),
        (
            json!({"kind": "other", "details": "the ticket contradicts itself"}),
            ParkReason::JobFailed,
        ),
    ];
    for (n, (blocked, reason)) in cases.into_iter().enumerate() {
        let world = World::new(&format!("blocked-{n}"));
        let ticket = world.ticket();
        let details = blocked["details"].as_str().unwrap().to_string();
        let form = json!({"blocked": blocked});
        world.ends_with(JobKind::Build, ticket, "blocked", form.to_string());

        let report = world.run(ticket);

        let Outcome::Park(park) = report.outcome else {
            panic!("expected a park: {report:?}");
        };
        assert_eq!(park.reason, reason);
        assert!(park.seen.contains(&details), "{}", park.seen);
        assert_eq!(world.started(JobKind::Build), 1);
    }
}

/// P3: a check repair ends through the tool with the repair's form, not the
/// build's: a field only the build's form has is refused, naming it; and a
/// `blocked` of kind `main_red` stops the repair while main is red.
#[test]
fn a_check_repair_ends_with_the_repair_form() {
    let world = World::new("repairform");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    let failed = JobOutput::Check {
        failed: vec!["widgets::holds_three".to_string()],
        failed_on_base: Vec::new(),
        exit: "exit 101".to_string(),
        running: Vec::new(),
        base_timed_out: false,
        flaky: Vec::new(),
    };
    world.jobs.script(JobKind::Check, JobState::Failed, failed);
    let open = world.opener();
    let refusals = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen = refusals.clone();
    world.jobs.on_start(JobKind::Build, move |key| {
        let store = open();
        let form = json!({
            "changed": "- The repair's.", "check": "- `cargo test`: passes",
            "left_out": "", "weakened": "none", "approach": "a guess",
        });
        match store.end_job_with_form(ticket, Some(key), key, "done", &form.to_string()) {
            Err(StoreError::Refused { reason, .. }) => *seen.lock().unwrap() = reason,
            other => panic!("not refused: {other:?}"),
        }
        let mut form = form;
        form.as_object_mut().unwrap().remove("approach");
        store
            .end_job_with_form(ticket, Some(key), key, "done", &form.to_string())
            .unwrap();
    });

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(
        *refusals.lock().unwrap(),
        "`approach`: not a field of the repair form"
    );
    let newest = world.store.newest_author_handoff(ticket).unwrap().unwrap();
    assert_eq!(newest.node, "repair");
    let body = world.github.body(PR).unwrap();
    assert!(body.contains("- The repair's."), "{body}");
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
        builds: None,
        lease: None,
        credential_config: None,
        url: None,
        token: None,
        api_url: None,
        own_uid_sends: false,
        send_dir: None,
        test_threads: 4,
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
        cache_max_gb: None,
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
