//! `yard job end` through the conductor, with the fakes: a build that ends
//! through the tool, one that ends with no result, and the PR description
//! read from the newest author handoff (`docs/design/pipeline.md`, P2); the
//! fix, diagnosis, question pass and check repair ending through it too, a
//! `question` that parks for the role its kind names, and `blocked` raising
//! today's parks (P3). `verify_resume` holds the verify that resumes its
//! reviewer (t-1086).

#[path = "../src/testing/hermetic.rs"]
mod hermetic;
#[path = "job_end/verify_resume.rs"]
mod verify_resume;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use yard::conductor::{Conductor, Event, Outcome, ParkReason, Report, Step, Wait};
use yard::config::Questions;
use yard::ports::PortError;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::github::{CheckState, PrWait};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{
    Diagnosis, JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState, Pick, Usage,
};
use yard::store::{LanePlace, NewTicket, ParkRouting, Store, StoreError, TicketKind};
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
        let dir = hermetic::temp_path(&format!("job-end-{name}"));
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
        let form = json!({"questions": [], "estimate": 100}).to_string();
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
            fresh: None,
            hosts: None,
            others: None,
            store: &self.store,
            github: &self.github,
            jobs,
            git: &self.git,
            holder: "lane-a".to_string(),
            host: "test-host".to_string(),
            passes: self.dir.join("passes"),
            repo: REPO.to_string(),
            config: std::sync::Arc::new({
                let mut config = yard::conductor::settings::testing::config_leased(
                    REPO,
                    Duration::from_secs(600),
                );
                let repo = config.repos.get_mut(REPO).expect("the helper names REPO");
                repo.receipt_days = 0;
                config
            }),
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
    // sy#2471: the ask waits for the tests before the job ends.
    assert!(
        second.contains("Run the tests in the foreground and wait for them to exit"),
        "{second}"
    );
    assert!(
        second.contains("Only after they have exited, end with `yard job end done`"),
        "{second}"
    );
}

/// D-642-1: a job that ends through `yard job end` and exits clean with no
/// form recorded is `no_result`, never done, whatever its text says: a
/// `STATUS: DONE` line is not its result.
#[test]
fn a_clean_exit_with_no_form_is_no_result_even_with_status_done_in_its_text() {
    let world = World::new("statusdone");
    let ticket = world.ticket();
    for _ in 0..2 {
        let (ended, none) = (JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Build, ended, none, "All done.\nSTATUS: DONE\n");
    }

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    let rules: Vec<_> = retries(&world, ticket)
        .into_iter()
        .map(|(_, rule)| rule)
        .collect();
    assert_eq!(rules, ["no_result"]);
    assert!(world.named(ticket, "build.done").is_empty());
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

/// The `job.retried` events on `ticket`: the job each names and its rule.
fn retries(world: &World, ticket: TicketId) -> Vec<(i64, String)> {
    world
        .store
        .events(ticket)
        .unwrap()
        .iter()
        .filter_map(|row| match Event::from_row(row).ok()? {
            Event::JobRetried { job, rule, .. } => Some((job.0, rule)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_build_cut_short_is_retried_once_then_a_second_cut_parks() {
    let world = World::new("cut");
    let ticket = world.ticket();
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_cut(JobKind::Build);

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("cut short"), "{}", park.seen);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    // The retry is the same input, with what the first left uncommitted.
    assert!(
        builds[1].brief.starts_with(&builds[0].brief),
        "{}",
        builds[1].brief
    );
    assert!(
        builds[1].brief.contains(" M src/lib.rs"),
        "{}",
        builds[1].brief
    );
    // One retry, logged with the first job's id.
    let first = world
        .store
        .jobs(ticket)
        .unwrap()
        .iter()
        .find(|job| job.kind == JobKind::Build)
        .unwrap()
        .id
        .0;
    assert_eq!(retries(&world, ticket), vec![(first, "cut".to_string())]);
}

#[test]
fn a_build_cut_short_then_done_goes_on() {
    let world = World::new("cutdone");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Done.\n",
    );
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
fn a_cut_after_a_no_result_retry_parks_the_retry_is_shared() {
    let world = World::new("cutshared");
    let ticket = world.ticket();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "I stopped.\n",
    );
    world.jobs.script_cut(JobKind::Build);

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(world.started(JobKind::Build), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
    // The park names the sequence as it ran: no result first, then a cut.
    assert!(
        park.seen.contains("ended its turn with no result recorded")
            && park.seen.contains("(no_result)")
            && park.seen.contains("was cut short with no end recorded"),
        "{}",
        park.seen
    );
    assert!(!park.seen.contains("(cut)"), "{}", park.seen);
}

#[test]
fn a_no_result_after_a_cut_retry_parks_naming_the_cut_first() {
    let world = World::new("cutthennoresult");
    let ticket = world.ticket();
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "I stopped.\n",
    );

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert!(
        park.seen.contains("was cut short") && park.seen.contains("(cut)"),
        "{}",
        park.seen
    );
    assert!(park.seen.ends_with("failed too"), "{}", park.seen);
}

/// D-546-1 covers every supported model build: one on a runner whose jobs
/// do not end through `yard job end` is retried with the note about what the
/// first left uncommitted too, and the note tells it no way to end.
#[test]
fn a_build_cut_short_on_a_runner_without_the_tool_gets_the_uncommitted_note() {
    let world = World::new("cut-direct");
    let ticket = world.ticket();
    world.jobs.through_tool_for(&[JobKind::Questions]);
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_cut(JobKind::Build);

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    assert!(builds[1].brief.starts_with(&builds[0].brief));
    assert!(
        builds[1].brief.contains(" M src/lib.rs"),
        "{}",
        builds[1].brief
    );
    let note = &builds[1].brief[builds[0].brief.len()..];
    assert!(!note.contains("yard job end"), "{note}");
}

/// t-1085: the retry of a cut job on a `continue` node resumes the lane's
/// session when the harness can resume it, and is sent only what is new, the
/// note about uncommitted work with it.
#[test]
fn a_fix_cut_short_is_retried_by_resuming_the_lane_session() {
    let world = World::new("lane-cut");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.script_cut(JobKind::Fix);
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    let rules: Vec<_> = retries(&world, ticket)
        .into_iter()
        .map(|(_, rule)| rule)
        .collect();
    assert_eq!(rules, ["cut"]);
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("resumed".to_string(), None), ("resumed".to_string(), None)]
    );
    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2);
    assert!(
        fixes.iter().all(|fix| fix.lane.resume.is_some()),
        "{fixes:?}"
    );
    let news = fixes[1].lane.news.as_deref().unwrap_or_default();
    assert!(news.contains("The last turn recorded no result"), "{news}");
    assert!(news.contains(" M src/lib.rs"), "{news}");
}

/// D-546-1, t-1085: a cut that left no session the harness can resume is
/// retried as a fresh job in a new session with the full brief, why `cut`.
#[test]
fn a_fix_cut_short_with_no_session_to_resume_starts_new() {
    let world = World::new("lane-cut-new");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.cuts_unresumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.script_cut(JobKind::Fix);
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("cut".to_string()))
        ]
    );
    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2);
    assert!(fixes[0].lane.resume.is_some());
    assert!(fixes[1].lane.resume.is_none() && fixes[1].lane.news.is_none());
    assert!(
        fixes[1]
            .brief
            .starts_with(fixes[0].brief.split("\n\n## Earlier work").next().unwrap())
    );
}

/// t-1085: a cut retry whose resume the runner refuses at launch (a remote
/// worker without the session) starts new, and the record says why `cut`.
#[test]
fn a_fix_cut_short_whose_resume_is_refused_at_launch_is_recorded_as_cut() {
    let world = World::new("lane-cut-refused");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.refuse_resumes();
        world.jobs.script_cut(JobKind::Fix);
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    let picked = sessions_picked(&world, ticket, JobKind::Fix);
    assert_eq!(
        picked.last(),
        Some(&("new".to_string(), Some("cut".to_string()))),
        "{picked:?}"
    );
}

/// t-1080: the retry of a job that recorded no result: on a `continue` node
/// it resumes the lane's session, as any other author job does, and is sent
/// only what is new.
#[test]
fn a_fix_with_no_result_is_retried_by_resuming_the_lane_session() {
    let world = World::new("lane-noresult");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        let (ended, none) = (JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Fix, ended, none, "I stopped.\n");
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    let rules: Vec<_> = retries(&world, ticket)
        .into_iter()
        .map(|(_, rule)| rule)
        .collect();
    assert_eq!(rules, ["no_result"]);
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("resumed".to_string(), None), ("resumed".to_string(), None)]
    );
    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2);
    assert!(
        fixes.iter().all(|fix| fix.lane.resume.is_some()),
        "{fixes:?}"
    );
    let news = fixes[1].lane.news.as_deref().unwrap_or_default();
    // What is new carries the note the fresh retry's brief would.
    assert!(news.contains("The last turn recorded no result"), "{news}");
    assert!(news.contains(" M src/lib.rs"), "{news}");
    assert!(news.contains("yard job end done"), "{news}");
}

#[test]
fn a_failed_build_that_was_not_cut_is_not_retried() {
    let world = World::new("notcut");
    let ticket = world.ticket();
    world
        .jobs
        .script_text(JobKind::Build, JobState::Failed, JobOutput::None, "boom\n");

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(world.started(JobKind::Build), 1);
    assert!(retries(&world, ticket).is_empty());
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

/// t-292: a finding a verify kept open goes to the next fix with that
/// verify's file, line and `why` under it, as the verify wrote them; one no
/// verify has seen shows only its own text. A fix that answers the kept
/// finding as already fixed without quoting the `why` is recorded as a
/// `pipeline.smell`; one that quotes it is not.
#[test]
fn a_fix_is_sent_the_verify_s_why_and_an_answer_without_it_is_a_smell() {
    const WHY: &str = "The real-time smoke test's child (`sleep 30`) races the watchdog, \
                       and the test fails if it is descheduled for 32 s.";
    fix_why_round("fix-why", WHY, "round 3 already closes the finding", true);
}

/// t-292, D-292-1: a `why` the verify wrapped over lines is quoted by a
/// one-line claim that folds the wrap, and that is no smell.
#[test]
fn a_one_line_claim_quoting_a_wrapped_why_is_no_smell() {
    const WHY: &str = "The real-time smoke test's child (`sleep 30`) races\nthe watchdog, and the test fails\nif it is descheduled for 32 s.";
    let line = "already fixed: \"races the watchdog, and the test fails if it is descheduled\" no longer holds";
    fix_why_round("fix-why-wrap", WHY, line, false);
}

fn fix_why_round(name: &str, why: &str, answer: &str, smell: bool) {
    let world = World::new(name);
    let ticket = world.ticket();
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    let findings = json!({"findings": [
        {"text": "tests/smoke.rs:12: the smoke test races", "cause": "implementation"},
        {"text": "b.rs:2: two", "cause": "implementation"},
    ]});
    world.ends_with(JobKind::Review, ticket, "findings", findings.to_string());
    world.ends_with(
        JobKind::Behaviour,
        ticket,
        "approved",
        json!({"findings": []}).to_string(),
    );
    let fix = |claims: serde_json::Value| {
        json!({
            "changed": "- The smoke test waits on a pipe.",
            "check": "- `cargo test smoke`: 1 test passes",
            "left_out": "",
            "weakened": "none",
            "claims": claims,
        })
        .to_string()
    };
    // Round 1 fixes 2 and claims 1 fixed; the verify keeps 1 open, quoted.
    world.ends_with(
        JobKind::Fix,
        ticket,
        "done",
        fix(json!({
            "F-1": {"claim": "fixed", "line": "tests/smoke.rs:12 smoke_waits"},
            "F-2": {"claim": "fixed", "line": "b.rs:2 two_is_kept"},
        })),
    );
    let kept = json!({
        "findings": {"1": "open", "2": "closed"},
        "quotes": {"1": {"file": "tests/smoke.rs", "line": "Command::new(\"sleep\").arg(\"30\")", "why": why}},
    });
    world.ends_with(JobKind::Verify, ticket, "findings", kept.to_string());
    // Round 2 answers it as already fixed, quoting none of the `why`.
    world.ends_with(
        JobKind::Fix,
        ticket,
        "done",
        fix(json!({"F-1": {"claim": "not_a_defect", "line": answer}})),
    );
    world.verify_closes(ticket);

    let mut report = world.run(ticket);
    for _ in 0..4 {
        let Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
            ..
        } = &report.outcome
        else {
            break;
        };
        let green = FakeGitHub::snapshot(pushed, CheckState::Passed);
        world.github.set_pr(PR, green).unwrap();
        report = world.run(ticket);
    }

    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2, "{report:?}");
    // Round 1: no verify has seen either finding.
    let first: Vec<&str> = fixes[0].findings.iter().map(|f| f.body.as_str()).collect();
    assert_eq!(
        first,
        ["tests/smoke.rs:12: the smoke test races", "b.rs:2: two"]
    );
    // Round 2: the kept finding carries the verify's file, line and why.
    let body = &fixes[1].findings[0].body;
    assert!(
        body.starts_with("tests/smoke.rs:12: the smoke test races\n"),
        "{body}"
    );
    assert!(body.contains("`tests/smoke.rs`"), "{body}");
    assert!(
        body.contains("    > Command::new(\"sleep\").arg(\"30\")"),
        "{body}"
    );
    for part in why.lines() {
        assert!(body.contains(&format!("> {part}")), "{body}");
    }

    let smells = world.named(ticket, "pipeline.smell");
    if !smell {
        assert!(smells.is_empty(), "{smells:?}");
        return;
    }
    assert_eq!(smells.len(), 1, "{smells:?}");
    assert_eq!(smells[0]["finding"], 1);
    assert_eq!(smells[0]["smell"], "why_not_quoted");
    assert_eq!(smells[0]["line"], answer);
    assert_eq!(smells[0]["why"], why);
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
            host: None,
            written: false,
            test_patch: None,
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

/// A confirmed diagnosis form that names `widget::drops_fourth_item`;
/// `written` says the job wrote that test.
fn confirmed_form(written: bool) -> String {
    let mut form = json!({
        "verdict": "confirmed",
        "symptoms": "A full widget drops its fourth item.",
        "cause": "push ignores the capacity check.",
        "file": "src/widget.rs",
        "line": 42,
        "reproduce": {"test": "widget::drops_fourth_item", "command": null, "local": true, "ci_job": null},
    });
    if written {
        form["reproduce"]["written"] = json!(true);
    }
    form.to_string()
}

/// A diff that adds one test to `src/widget.rs`.
const ONE_TEST: &str = "diff --git a/src/widget.rs b/src/widget.rs
--- a/src/widget.rs
+++ b/src/widget.rs
@@ -50,0 +51,5 @@
+#[test]
+fn drops_fourth_item() {
+    let widget = Widget::full();
+    assert_eq!(widget.push(4), Err(Full));
+}
";

/// A bug ticket whose diagnosis ends with `form` and whose worktree then
/// holds `diff`; the build and the reviews end well after it.
fn diagnosed(name: &str, form: String, diff: &str) -> (World, TicketId, Report) {
    let world = World::new(name);
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    world.git.set_worktree_diff(diff);
    world.ends_with(JobKind::Diagnose, ticket, "done", form);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));
    let report = world.run(ticket);
    (world, ticket, report)
}

/// review-rounds.md section 2e: a diagnosis that wrote its test records the
/// worktree's diff as `test_patch`, its job's wip save follows it, and the
/// build brief quotes the patch with the line that says to keep it. A new
/// file shows in the diff the same way (`worktree_diff` in the live git).
#[test]
fn a_diagnosis_that_wrote_its_test_records_the_patch_and_saves_the_wip() {
    let (world, ticket, report) = diagnosed("written", confirmed_form(true), ONE_TEST);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let done = world.named(ticket, "diagnose.done");
    assert_eq!(done.len(), 1);
    assert_eq!(done[0]["written"], true);
    assert_eq!(done[0]["test_patch"], ONE_TEST);
    let job = done[0]["job"].as_i64().unwrap();
    let saved = world.named(ticket, "wip.saved");
    assert!(
        saved.iter().any(|wip| wip["after_job"] == job),
        "no wip.saved after the diagnose job {job}: {saved:?}"
    );
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    for part in [
        "The diagnosis wrote this test and saw it fail. Keep it and make it pass; do not weaken it.",
        "+fn drops_fourth_item() {",
    ] {
        assert!(build.brief.contains(part), "{part}: {}", build.brief);
    }
}

/// Section 2e: a diagnosis that says it wrote a test and left an empty
/// diff, or one over 200 lines, fails: it parks `job_failed` with no
/// `diagnose.done` and no build.
#[test]
fn a_written_test_with_an_empty_or_long_diff_fails_the_diagnosis() {
    let long: String = (0..201).map(|n| format!("+line {n}\n")).collect();
    for (name, diff, said) in [
        (
            "written-empty",
            String::new(),
            "the worktree's diff is empty",
        ),
        (
            "written-long",
            long,
            "the worktree's diff is 201 lines, more than 200",
        ),
    ] {
        let (world, ticket, report) = diagnosed(name, confirmed_form(true), &diff);

        let Outcome::Park(park) = report.outcome else {
            panic!("{name}: expected a park: {report:?}");
        };
        assert_eq!(park.reason, ParkReason::JobFailed, "{name}");
        assert_eq!(park.step, Step::Diagnose, "{name}");
        assert!(park.seen.contains(said), "{name}: {}", park.seen);
        assert!(world.named(ticket, "diagnose.done").is_empty(), "{name}");
        let started = world.jobs.started();
        assert!(!started.iter().any(|s| s.kind == JobKind::Build), "{name}");
    }
}

/// Section 2e: the diagnose job's wip save must reach the wip ref. When the
/// save fails, the diagnosis fails with no `diagnose.done` and no build,
/// since a build on another host would start without the test.
#[test]
fn a_written_test_whose_wip_save_fails_fails_the_diagnosis() {
    let world = World::new("written-wip-fails");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    world.git.set_worktree_diff(ONE_TEST);
    world.git.fail_next_wip_saves(100);
    world.ends_with(JobKind::Diagnose, ticket, "done", confirmed_form(true));
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(park.step, Step::Diagnose);
    assert!(
        park.seen.contains("saving the worktree failed"),
        "{}",
        park.seen
    );
    assert!(world.named(ticket, "diagnose.done").is_empty());
    assert!(!world.named(ticket, "wip.failed").is_empty());
    let started = world.jobs.started();
    assert!(!started.iter().any(|s| s.kind == JobKind::Build));
}

/// Run `git` in `dir`, panicking when it fails.
fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
    let output = hermetic::command("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A real checkout of a bare remote with one commit on main, which the fake
/// git saves and discards strays in: the checkout and the remote.
fn real_worktree(world: &World) -> (PathBuf, PathBuf) {
    use yard::ports::git::Worktree;
    use yard::ports::git::live::LiveGit;

    let root = world.dir.join("real");
    let remote = root.join("remote.git");
    std::fs::create_dir_all(&root).unwrap();
    git_in(
        &root,
        &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
    );
    let checkout = root.join("worktrees/example/widgets/t-1");
    std::fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    let remote_url = remote.to_str().unwrap();
    git_in(
        &root,
        &["clone", "--quiet", remote_url, checkout.to_str().unwrap()],
    );
    for (key, value) in [
        ("user.name", "yard test"),
        ("user.email", "yard-test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git_in(&checkout, &["config", key, value]);
    }
    std::fs::write(checkout.join("lib.rs"), "fn widget() {}\n").unwrap();
    git_in(&checkout, &["add", "lib.rs"]);
    git_in(&checkout, &["commit", "--quiet", "-m", "first"]);
    git_in(&checkout, &["push", "--quiet", "origin", "main"]);
    let worktree = Worktree {
        path: checkout.clone(),
        branch: "yard/t-1".to_string(),
    };
    let git = LiveGit::new(root.join("clones"), root.join("worktrees"));
    world.git.use_real_worktree(git, worktree);
    (checkout, remote)
}

/// Section 2e, the case the section calls common: the test is a new
/// untracked file. A real worktree holds it when the diagnose job ends; the
/// conductor records its diff as `test_patch`, and the wip ref on the remote
/// holds the file, so a worktree made on another host starts with it.
#[test]
fn a_written_test_in_a_new_untracked_file_is_recorded_and_saved() {
    let world = World::new("written-untracked");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    let (checkout, remote) = real_worktree(&world);
    let file = checkout.clone();
    world.jobs.on_start(JobKind::Diagnose, move |_| {
        std::fs::create_dir_all(file.join("tests")).unwrap();
        let test = "#[test]\nfn drops_fourth_item() {\n    assert!(false);\n}\n";
        std::fs::write(file.join("tests/drops.rs"), test).unwrap();
    });
    world.ends_with(JobKind::Diagnose, ticket, "done", confirmed_form(true));
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let done = world.named(ticket, "diagnose.done");
    let patch = done[0]["test_patch"].as_str().expect("a test_patch");
    assert!(patch.contains("new file mode"), "{patch}");
    assert!(patch.contains("+++ b/tests/drops.rs"), "{patch}");
    assert!(patch.contains("+fn drops_fourth_item() {"), "{patch}");
    let job = done[0]["job"].as_i64().unwrap();
    let saved = world.named(ticket, "wip.saved");
    let after = saved
        .iter()
        .find(|wip| wip["after_job"] == job)
        .unwrap_or_else(|| panic!("no wip.saved after the diagnose job: {saved:?}"));
    let wip = after["commit"].as_str().unwrap();
    // Later jobs move the ref on; the commit the diagnose job saved is in
    // the remote because the save pushed it.
    let content = git_in(&remote, &["show", &format!("{wip}:tests/drops.rs")]);
    assert!(content.contains("fn drops_fourth_item()"), "{content}");
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        build.brief.contains("+fn drops_fourth_item() {"),
        "{}",
        build.brief
    );
}

/// pipeline.md, the review node (D-640-1): a reviewer that edits a tracked
/// file and writes a stray one leaves the worktree at the head it judged,
/// clean for the next step; `worktree.reset` names both paths, and nothing of
/// the reviewer's is saved to the wip ref.
#[test]
fn a_reviewers_stray_files_are_discarded_and_named() {
    let world = World::new("review-strays");
    let ticket = world.ticket_of(TicketKind::Task);
    world.no_questions(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));
    let (checkout, _remote) = real_worktree(&world);
    let (open, file) = (world.opener(), checkout.clone());
    world.jobs.on_start(JobKind::Review, move |key| {
        std::fs::write(file.join("lib.rs"), "fn widget() { todo!() }\n").unwrap();
        std::fs::write(file.join("review-notes.md"), "stray\n").unwrap();
        let none = json!({"findings": []}).to_string();
        open()
            .end_job_with_form(ticket, Some(key), key, "approved", &none)
            .unwrap();
    });
    let none = json!({"findings": []}).to_string();
    world.ends_with(JobKind::Behaviour, ticket, "approved", none);

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(git_in(&checkout, &["status", "--porcelain"]), "");
    assert!(!checkout.join("review-notes.md").exists());
    let lib = std::fs::read_to_string(checkout.join("lib.rs")).unwrap();
    assert_eq!(lib, "fn widget() {}\n");
    let reviews = world.named(ticket, "review.done");
    let code = reviews.iter().find(|done| done["kind"] == "code").unwrap();
    let review = code["job"].as_i64().unwrap();
    let resets = world.named(ticket, "worktree.reset");
    assert_eq!(resets.len(), 1, "{resets:?}");
    assert_eq!(resets[0]["job"], review);
    assert_eq!(resets[0]["count"], 2);
    let mut paths: Vec<_> = resets[0]["paths"].as_array().unwrap().clone();
    paths.sort_by_key(|path| path.to_string());
    assert_eq!(paths, [json!("lib.rs"), json!("review-notes.md")]);
    let discards = world.git.discards();
    assert_eq!(discards.len(), 1, "{discards:?}");
    assert_eq!(resets[0]["head"], discards[0].0.0);
    let saved = world.named(ticket, "wip.saved");
    assert!(
        !saved.iter().any(|wip| wip["after_job"] == review),
        "{saved:?}"
    );
}

/// D-640-1: whatever its end, a review, behaviour review or verify job that
/// writes a stray file leaves the worktree clean, `worktree.reset` names the
/// file, and nothing of it is saved to the wip ref. Here the job ends with no
/// result, so it fails.
fn a_failed_reviewer_leaves_a_clean_tree(kind: JobKind) {
    let world = World::new(&format!("failed-{kind}-strays"));
    let ticket = world.ticket_of(TicketKind::Task);
    world.no_questions(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));
    let (checkout, _remote) = real_worktree(&world);
    let one = json!({"findings": [{"text": "a.rs:1: one", "cause": "implementation"}]});
    let none = json!({"findings": []}).to_string();
    match kind {
        JobKind::Review => {}
        JobKind::Behaviour => world.ends_with(JobKind::Review, ticket, "approved", none),
        _ => {
            world.ends_with(JobKind::Review, ticket, "findings", one.to_string());
            world.ends_with(JobKind::Behaviour, ticket, "approved", none);
            let claims = json!({"F-1": {"claim": "fixed", "line": "a.rs:1 one_holds"}});
            let fix = json!({
                "changed": "- One.", "check": "- `cargo test one`: passes",
                "left_out": "", "weakened": "none", "claims": claims,
            });
            world.ends_with(JobKind::Fix, ticket, "done", fix.to_string());
        }
    }
    let file = checkout.clone();
    world.jobs.on_start(kind, move |_| {
        std::fs::write(file.join("lib.rs"), "fn widget() { todo!() }\n").unwrap();
        std::fs::write(file.join("stray.md"), "stray\n").unwrap();
    });

    let mut ran = world.try_run(ticket, &world.jobs);
    for _ in 0..4 {
        let Ok(Report {
            outcome:
                Outcome::Wait {
                    on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
                    ..
                },
            ..
        }) = &ran
        else {
            break;
        };
        let green = FakeGitHub::snapshot(pushed, CheckState::Passed);
        world.github.set_pr(PR, green).unwrap();
        ran = world.try_run(ticket, &world.jobs);
    }
    let kinds: Vec<_> = world.jobs.started().iter().map(|s| s.kind).collect();

    assert_eq!(git_in(&checkout, &["status", "--porcelain"]), "");
    let resets = world.named(ticket, "worktree.reset");
    assert!(
        !resets.is_empty(),
        "no worktree.reset for {kind:?}: {kinds:?} {ran:?}"
    );
    let reset = &resets[0];
    let mut paths: Vec<_> = reset["paths"].as_array().unwrap().clone();
    paths.sort_by_key(|path| path.to_string());
    assert_eq!(paths, [json!("lib.rs"), json!("stray.md")]);
    let saved = world.named(ticket, "wip.saved");
    assert!(
        !saved.iter().any(|wip| wip["after_job"] == reset["job"]),
        "{saved:?}"
    );
}

#[test]
fn a_failed_review_leaves_a_clean_tree() {
    a_failed_reviewer_leaves_a_clean_tree(JobKind::Review);
}

#[test]
fn a_failed_behaviour_review_leaves_a_clean_tree() {
    a_failed_reviewer_leaves_a_clean_tree(JobKind::Behaviour);
}

#[test]
fn a_failed_verify_leaves_a_clean_tree() {
    a_failed_reviewer_leaves_a_clean_tree(JobKind::Verify);
}

/// Section 2e: a diff of exactly 200 lines is one test's.
#[test]
fn a_written_test_of_200_lines_is_recorded() {
    let diff: String = (0..200).map(|n| format!("+line {n}\n")).collect();
    let (world, ticket, report) = diagnosed("written-200", confirmed_form(true), &diff);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.named(ticket, "diagnose.done")[0]["test_patch"], diff);
}

/// Section 2e: a verdict without `written` reads no diff and records no
/// patch, whatever the worktree holds, and the build brief is as before.
#[test]
fn a_verdict_without_written_records_no_patch() {
    let (world, ticket, report) = diagnosed("not-written", confirmed_form(false), ONE_TEST);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let done = world.named(ticket, "diagnose.done");
    assert!(done[0].get("written").is_none(), "{:?}", done[0]);
    assert!(done[0].get("test_patch").is_none(), "{:?}", done[0]);
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        !build.brief.contains("The diagnosis wrote this test"),
        "{}",
        build.brief
    );
}

/// Section 2e: `yard job end` refuses a `written` test with a non-null
/// `command`, naming the field, and records no diagnosis.
#[test]
fn a_written_test_with_a_command_is_refused() {
    let world = World::new("written-command");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    let mut form: serde_json::Value = serde_json::from_str(&confirmed_form(true)).unwrap();
    form["reproduce"]["command"] = json!("cargo test widget");
    let form = form.to_string();
    let refused = Arc::new(std::sync::Mutex::new(None));
    let (open, seen) = (world.opener(), refused.clone());
    world.jobs.on_start(JobKind::Diagnose, move |key| {
        let error = open()
            .end_job_with_form(ticket, Some(key), key, "done", &form)
            .unwrap_err();
        *seen.lock().unwrap() = Some(error.to_string());
    });

    world.run(ticket);

    let refused = refused.lock().unwrap().clone().expect("the job ended");
    assert!(
        refused.contains("`reproduce.command`: must be null with `written`"),
        "{refused}"
    );
    assert!(world.named(ticket, "diagnose.done").is_empty());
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

/// P3: a `question` parks with reason `question`, for the role `[questions]`
/// names for its kind: `design` to surveyor, `process` to flywheel, `tools`
/// to switchyard. With no `[questions]`, it parks for the ticket's repo's
/// role (parks.md section 2, D-1064-1), whatever its kind. The park's text
/// carries the question and what was checked.
#[test]
fn a_question_parks_for_the_role_its_kind_names() {
    let named = |role: &str| Some(role.to_string());
    let by_kind = Questions {
        design: named("surveyor"),
        process: named("flywheel"),
        tools: named("switchyard"),
    };
    for (kind, role) in [
        ("design", "surveyor"),
        ("process", "flywheel"),
        ("tools", "switchyard"),
    ] {
        for (questions, expected) in [
            (by_kind.clone(), role),
            (Questions::default(), "coordinator"),
        ] {
            let mut world = World::new(&format!("route-{kind}-{expected}"));
            let routing = ParkRouting {
                questions,
                repo_roles: [(REPO.to_string(), "coordinator".to_string())].into(),
                ..ParkRouting::default()
            };
            world.store.set_routing(routing).unwrap();
            let ticket = world.ticket();
            let form = json!({
                "question": "Refuse or evict? Refuse keeps the API.",
                "kind": kind,
                "checked": "docs/widgets.md, all of it",
                "summary": "whether to refuse or evict",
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
            assert_eq!(parked[0]["for"], expected, "{kind} {expected}");
        }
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
    let form = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs",
                      "summary": "refuse or evict"});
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
        token_lost: false,
        flaky: Vec::new(),
        test_report: None,
    };
    world.jobs.script(JobKind::Check, JobState::Failed, failed);
    // The build ends done, its repair asks, the repair again ends done.
    let question = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs",
                      "summary": "refuse or evict"});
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
        let form = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs",
                      "summary": "refuse or evict"});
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
        let form = json!({"blocked": blocked, "summary": "the job could not go on"});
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
        token_lost: false,
        flaky: Vec::new(),
        test_report: None,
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

/// The `job.model_picked` of each job of `kind`, oldest first: its
/// `session` and `why`.
fn sessions_picked(
    world: &World,
    ticket: TicketId,
    kind: JobKind,
) -> Vec<(String, Option<String>)> {
    let jobs: Vec<i64> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == kind)
        .map(|job| job.id.0)
        .collect();
    world
        .named(ticket, "job.model_picked")
        .into_iter()
        .filter(|picked| jobs.contains(&picked["job"].as_i64().unwrap()))
        .map(|picked| {
            (
                picked["session"].as_str().unwrap_or_default().to_string(),
                picked["why"].as_str().map(str::to_string),
            )
        })
        .collect()
}

/// A build, a code review with one finding, a behaviour review that
/// approves, a fix and a verify that closes the finding, each through the
/// tool, run until the verify has started. The build's form carries
/// `approach` `APPROACH-7f1`.
fn build_then_fix(world: &World, ticket: TicketId) {
    build_then_fix_after(world, ticket, || {});
}

/// [`build_then_fix`], with `before_fix` run just before the fix's end is
/// scripted.
fn build_then_fix_after(world: &World, ticket: TicketId, before_fix: impl FnOnce()) {
    let mut build =
        serde_json::from_str::<serde_json::Value>(&done_form("- The build's.")).unwrap();
    build["approach"] = json!("APPROACH-7f1: the widget counts its items first.");
    world.ends_with(JobKind::Build, ticket, "done", build.to_string());
    let finding = json!({"findings": [
        {"text": "src/widget.rs:4: the fourth item is still dropped", "cause": "implementation"}
    ]});
    world.ends_with(JobKind::Review, ticket, "findings", finding.to_string());
    world.ends_with(
        JobKind::Behaviour,
        ticket,
        "approved",
        json!({"findings": []}).to_string(),
    );
    before_fix();
    world.ends_with(JobKind::Fix, ticket, "done", done_form("- The fix's."));
    world.verify_closes(ticket);
    for _ in 0..12 {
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
    assert!(world.started(JobKind::Fix) >= 1);
}

/// The harness session each job of `ticket` reported, with its kind.
fn job_sessions(world: &World, ticket: TicketId) -> Vec<(JobKind, String)> {
    world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter_map(|job| Some((job.kind, job.usage.session_id?)))
        .collect()
}

/// pipeline.md section 4: the fix after a build resumes the builder's
/// session, so the lane has one author session with two jobs, and is sent
/// what is new and not the ticket again. A reviewer's job never has a
/// session another job had.
#[test]
fn a_fix_after_a_build_is_one_session_with_two_jobs() {
    let world = World::new("lane-one");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1:high", "a");
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        world.jobs.use_model(kind, "example/r-1", "r");
    }
    // A fix outside the finding's file: the verify does not resume the
    // reviewer (`verify_resume` holds the case that does).
    world.git.set_lines_between(&[("src/other.rs", 1, 0)]);

    build_then_fix(&world, ticket);

    let builds: Vec<_> = world.store.jobs(ticket).unwrap();
    let build = builds
        .iter()
        .find(|job| job.kind == JobKind::Build)
        .unwrap();
    let fix = builds.iter().find(|job| job.kind == JobKind::Fix).unwrap();
    let resumed = world.jobs.resumed();
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(Some(resumed[0].0.0.as_str()), build.handle.as_deref());
    assert_eq!(
        build.usage.session_id, fix.usage.session_id,
        "the fix runs in the build's session"
    );
    assert!(build.usage.session_id.is_some());
    // The question pass ran on no model, so the build cannot resume its
    // session (t-1083) and starts the lane's anew.
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Build),
        [("new".to_string(), Some("model".to_string()))]
    );
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("resumed".to_string(), None)]
    );
    // The resume is sent what is new, not the ticket again, and its brief is
    // put back after a compaction.
    let spec = &world.jobs.resumed_specs()[0];
    let news = spec.lane.news.as_deref().unwrap();
    assert!(!news.contains("A full widget drops items."), "{news}");
    assert!(
        news.contains("## Amendments since your last prompt"),
        "{news}"
    );
    let restore = spec.lane.restore.as_deref().unwrap();
    assert!(restore.contains("A full widget drops items."), "{restore}");
    assert!(
        restore.contains("the fourth item is still dropped"),
        "{restore}"
    );
    assert_eq!(spec.lane.compact_window_tokens, Some(150_000));
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(lane.job, fix.handle);
    // Its last turn is the fix's, a resume inside the cache TTL.
    assert!(lane.last_ended_at.is_some());

    // Reviews are always fresh, and this verify is too.
    let sessions = job_sessions(&world, ticket);
    for (kind, session) in &sessions {
        if matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify) {
            let shared = sessions
                .iter()
                .filter(|(_, other)| other == session)
                .count();
            assert_eq!(shared, 1, "{kind}'s session {session} is another job's too");
            let why = (*kind == JobKind::Verify).then(|| "fix_files".to_string());
            assert_eq!(
                sessions_picked(&world, ticket, *kind),
                [("fresh".to_string(), why)]
            );
        }
    }
    assert!(
        resumed
            .iter()
            .all(|(from, _)| Some(from.0.as_str()) == build.handle.as_deref())
    );
}

/// The handle of each job of `kind` on `ticket`, oldest first.
fn handles(world: &World, ticket: TicketId, kind: JobKind) -> Vec<String> {
    world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == kind)
        .filter_map(|job| job.handle)
        .collect()
}

/// t-1083: the question pass is a `continue` node. It starts the lane's
/// author session, and a build on the same model resumes it instead of
/// reading the ticket, docs and code again.
#[test]
fn questions_then_a_build_on_the_same_model_are_one_session() {
    let world = World::new("lane-questions");
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Questions, "example/a-1", "a");
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- Refuses."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Questions),
        [("new".to_string(), None)]
    );
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Build),
        [("resumed".to_string(), None)]
    );
    let questions = handles(&world, ticket, JobKind::Questions);
    let resumed = world.jobs.resumed();
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(resumed[0].0.0, questions[0]);
    let jobs = world.store.jobs(ticket).unwrap();
    let session = |kind| {
        jobs.iter()
            .find(|job| job.kind == kind)
            .and_then(|job| job.usage.session_id.clone())
    };
    assert!(session(JobKind::Questions).is_some());
    assert_eq!(session(JobKind::Questions), session(JobKind::Build));
    // The build is sent its own brief without the ticket again.
    let spec = &world.jobs.resumed_specs()[0];
    assert_eq!(spec.kind, JobKind::Build);
    let news = spec.lane.news.as_deref().unwrap();
    assert!(!news.contains("A full widget drops items."), "{news}");
}

/// t-1083: an answered question pass runs again by resuming its own
/// session, which holds what it read, and the build resumes it after.
#[test]
fn an_answered_question_pass_resumes_the_questions_session() {
    let world = World::new("lane-questions-answer");
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Questions, "example/a-1", "a");
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    let ticket = world.ticket_of(TicketKind::Task);
    let form = json!({"questions": ["Refuse or drop a fifth item?"], "estimate": 100});
    world.ends_with(JobKind::Questions, ticket, "done", form.to_string());
    let Outcome::Park(park) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(park.reason, ParkReason::Questions, "{}", park.seen);

    // What `yard answer` writes.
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
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- Refuses."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Questions),
        [("new".to_string(), None), ("resumed".to_string(), None)]
    );
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Build),
        [("resumed".to_string(), None)]
    );
    let questions = handles(&world, ticket, JobKind::Questions);
    let resumed: Vec<String> = world
        .jobs
        .resumed()
        .into_iter()
        .map(|(from, _)| from.0)
        .collect();
    assert_eq!(resumed, [questions[0].clone(), questions[1].clone()]);
    let specs = world.jobs.resumed_specs();
    assert_eq!(specs[0].kind, JobKind::Questions);
    assert!(specs[0].lane.resume.is_some());
}

/// pipeline.md section 4: a fix whose pick lands on another model cannot
/// resume the build's session. It starts a new one, which becomes the
/// lane's, and its brief carries the build's handoff, whole.
#[test]
fn a_fix_on_another_model_starts_new_and_is_sent_the_builds_handoff() {
    let world = World::new("lane-model");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/b-1", "b");

    build_then_fix(&world, ticket);

    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("model".to_string()))]
    );
    let started = world.jobs.started();
    let fix = started
        .iter()
        .find(|spec| spec.kind == JobKind::Fix)
        .unwrap();
    assert!(
        fix.brief.contains("## Earlier work on this ticket"),
        "{}",
        fix.brief
    );
    assert!(fix.brief.contains("another model"), "{}", fix.brief);
    assert!(fix.brief.contains("APPROACH-7f1"), "{}", fix.brief);
    assert!(fix.brief.contains("- The build's."), "{}", fix.brief);
    let build = started
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    assert!(!build.brief.contains("## Earlier work"), "{}", build.brief);
    let sessions = job_sessions(&world, ticket);
    let of = |kind| {
        sessions
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, s)| s.clone())
    };
    assert_ne!(of(JobKind::Build), of(JobKind::Fix));
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(lane.model.as_deref(), Some("example/b-1"));
}

/// pipeline.md section 4, "The session-age rule": a lane session records its
/// last turn and transcript size, and a fix picked past the harness's cache
/// TTL with a transcript over `[jobs] resume_max_tokens` starts new, `why`
/// `size`, sent the build's form whole and the PR's unsettled findings.
#[test]
fn a_fix_past_the_cache_ttl_over_the_token_limit_starts_new_with_a_handoff() {
    let world = World::new("lane-size");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    world.jobs.use_usage(Usage {
        last_context: Some(200_000),
        ..Usage::default()
    });
    // The review runs after the build's turn ended: six minutes pass, past
    // the 5 a model no harness here serves is given, inside the claim's 10.
    let clock = world.clock.clone();
    world.jobs.on_start(JobKind::Review, move |_| {
        clock.advance(Duration::from_secs(6 * 60));
    });
    // The build's final text carries what its form does not.
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "TEXT-OUTSIDE-THE-FORM-5e3",
    );

    build_then_fix(&world, ticket);

    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("size".to_string()))]
    );
    let started = world.jobs.started();
    let fix = started
        .iter()
        .find(|spec| spec.kind == JobKind::Fix)
        .unwrap();
    assert!(fix.brief.contains("resume_max_tokens"), "{}", fix.brief);
    assert!(fix.brief.contains("APPROACH-7f1"), "{}", fix.brief);
    assert!(
        fix.brief.contains("TEXT-OUTSIDE-THE-FORM-5e3"),
        "{}",
        fix.brief
    );
    assert!(
        fix.brief.contains("### The PR's unsettled findings"),
        "{}",
        fix.brief
    );
    assert!(
        fix.brief.contains("the fourth item is still dropped"),
        "{}",
        fix.brief
    );
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert!(lane.last_ended_at.is_some());
    let size = lane.transcript.unwrap();
    assert_eq!((size.tokens, size.estimated), (200_000, false));
}

/// pipeline.md section 4: the runner starts a resume and the harness then
/// refuses it, its session deleted or expired. The job is retried once as a
/// new session, with the handoffs in its brief.
#[test]
fn a_resume_the_harness_refuses_after_it_starts_is_retried_as_a_new_session() {
    let world = World::new("lane-refused");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.script_text(
            JobKind::Fix,
            JobState::Failed,
            JobOutput::None,
            "No conversation found with session ID: s-1\n",
        );
        world.jobs.on_start(JobKind::Fix, |_| {});
    });

    assert_eq!(world.jobs.resumed().len(), 1);
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
    let retries = world.named(ticket, "job.retried");
    assert_eq!(retries.len(), 1, "{retries:?}");
    assert_eq!(retries[0]["rule"], "session_refused");
    let started = world.jobs.started();
    let fix = started
        .iter()
        .rfind(|spec| spec.kind == JobKind::Fix)
        .unwrap();
    assert!(fix.lane.resume.is_none());
    assert!(fix.brief.contains("APPROACH-7f1"), "{}", fix.brief);
}

/// t-701: Claude prints its refusal to resume on `stderr`, with an empty
/// final text. The job is still retried once as a new session.
#[test]
fn a_resume_refused_on_stderr_with_empty_text_is_retried_as_a_new_session() {
    let world = World::new("lane-refused-stderr");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world
            .jobs
            .script_text(JobKind::Fix, JobState::Failed, JobOutput::None, "");
        world.jobs.script_errors(
            JobKind::Fix,
            "No conversation found with session ID: s-1\nthe harness reported an error\n",
        );
        world.jobs.on_start(JobKind::Fix, |_| {});
    });

    let retries = world.named(ticket, "job.retried");
    assert_eq!(retries.len(), 1, "{retries:?}");
    assert_eq!(retries[0]["rule"], "session_refused");
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
    // The dead session is given up: the lane now holds the retry's, and the
    // old id is resumed no more.
    assert_eq!(world.jobs.resumed().len(), 1);
    let retry = world.store.jobs(ticket).unwrap();
    let retry = retry.iter().rfind(|job| job.kind == JobKind::Fix).unwrap();
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(lane.job, retry.handle);
}

/// `args` of `yard`, run against `store` as the command line runs them.
fn yard_command(dir: &std::path::Path, store: &Store, args: &[&str]) -> yard::cli::Output {
    try_yard_command(dir, store, args).unwrap()
}

fn try_yard_command(
    dir: &std::path::Path,
    store: &Store,
    args: &[&str],
) -> Result<yard::cli::Output, yard::cli::CliError> {
    let example = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "");
    let path = dir.join("yard.toml");
    std::fs::write(&path, example).unwrap();
    let config = yard::config::Config::load(&path).unwrap();
    let cli =
        yard::cli::Cli::try_parse_from(["yard", "--config", "unused.toml"].iter().chain(args))
            .unwrap();
    yard::cli::execute_store(&cli.command, store, &config, &mut "".as_bytes())
}

/// t-701: stderr that holds the refusal beside a byte that is not UTF-8 is
/// still the refusal: the job is retried once as a new session.
#[test]
fn a_refusal_beside_a_stray_byte_on_stderr_is_still_a_refusal() {
    let world = World::new("lane-refused-bytes");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    let errors = world.dir.join("fix-stderr.log");
    std::fs::write(
        &errors,
        b"\xff\xfe No conversation found with session ID: s-1\n",
    )
    .unwrap();
    build_then_fix_after(&world, ticket, || {
        world
            .jobs
            .script_text(JobKind::Fix, JobState::Failed, JobOutput::None, "");
        world
            .jobs
            .script_errors_at(JobKind::Fix, errors.to_str().unwrap());
        world.jobs.on_start(JobKind::Fix, |_| {});
    });

    let retries = world.named(ticket, "job.retried");
    assert_eq!(retries.len(), 1, "{retries:?}");
    assert_eq!(retries[0]["rule"], "session_refused");
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
}

/// t-701: a resume refused after the kind's one `session_refused` retry on
/// this head is spent gets no second retry, and the dead session is still
/// given up: the lane holds no job for the next one to resume.
#[test]
fn a_refused_resume_with_its_retry_spent_still_drops_the_lane_session() {
    let world = World::new("lane-refused-twice");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    let finding = json!({"findings": [
        {"text": "src/widget.rs:4: the fourth item is still dropped", "cause": "implementation"}
    ]});
    world.ends_with(JobKind::Review, ticket, "findings", finding.to_string());
    world.ends_with(
        JobKind::Behaviour,
        ticket,
        "approved",
        json!({"findings": []}).to_string(),
    );
    let refused = |world: &World| {
        world
            .jobs
            .script_text(JobKind::Fix, JobState::Failed, JobOutput::None, "");
        world.jobs.script_errors(
            JobKind::Fix,
            "No conversation found with session ID: s-1\nthe harness reported an error\n",
        );
        world.jobs.on_start(JobKind::Fix, |_| {});
    };
    // The resume is refused; its retry, a new session, fails for another
    // reason and parks the ticket.
    refused(&world);
    world
        .jobs
        .script_text(JobKind::Fix, JobState::Failed, JobOutput::None, "boom\n");
    world.jobs.script_errors(JobKind::Fix, "");
    world.jobs.on_start(JobKind::Fix, |_| {});
    let run = || {
        let mut report = world.run(ticket);
        for _ in 0..6 {
            let Outcome::Wait {
                on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
                ..
            } = &report.outcome
            else {
                break;
            };
            let green = FakeGitHub::snapshot(pushed, CheckState::Passed);
            world.github.set_pr(PR, green).unwrap();
            report = world.run(ticket);
        }
        report
    };
    let parked = run();
    assert!(matches!(parked.outcome, Outcome::Park(_)), "{parked:?}");
    // Unparked, the next fix resumes the retry's session at the same head;
    // that resume is refused too, and the retry is spent.
    world
        .store
        .append_event(ticket, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    refused(&world);
    let report = run();

    let picked = sessions_picked(&world, ticket, JobKind::Fix);
    assert_eq!(world.jobs.resumed().len(), 2, "{report:?} {picked:?}");
    let retries = world.named(ticket, "job.retried");
    assert_eq!(retries.len(), 1, "{retries:?}");
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(lane.job, None, "{lane:?}");
}

/// t-701: `yard session reset` on a lane's author session makes the lane's
/// next `continue` job start new, with why `reset`.
#[test]
fn a_reset_lane_session_starts_the_next_author_job_new() {
    reset_lane_then_fix("lane-reset", |_, session| format!("S-{session}"));
}

/// t-703: `yard session reset t-<n>` names the ticket's lane session.
#[test]
fn a_reset_by_ticket_id_starts_the_next_author_job_new() {
    reset_lane_then_fix("lane-reset-ticket", |ticket, _| ticket.to_string());
}

/// D-703-1: a ticket with no lane session yet has none to reset: the reset
/// fails with one line and records nothing.
#[test]
fn a_reset_of_a_ticket_with_no_session_is_refused() {
    let world = World::new("lane-reset-none");
    let ticket = world.ticket();
    let id = ticket.to_string();
    let args = ["session", "reset", &id, "--by", "flywheel", "--why", "x"];
    let error = try_yard_command(&world.dir, &world.store, &args).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("{ticket} has no session to reset; its first job starts a new one")
    );
    assert_eq!(world.store.lane_session(ticket).unwrap(), None);
}

/// D-703-1: a closed ticket is refused with its own line, and its lane
/// session keeps no reset.
#[test]
fn a_reset_of_a_closed_ticket_is_refused() {
    let world = World::new("lane-reset-closed");
    let ticket = world.ticket();
    let place = LanePlace {
        model: Some("example/a-1"),
        host: "box",
        worktree: "/w/closed",
    };
    world
        .store
        .lane_session_prompted(ticket, "t-build-1", &place, 1, true)
        .unwrap();
    world.store.close_ticket(ticket).unwrap();
    let before = world.store.lane_session(ticket).unwrap().unwrap();
    let id = ticket.to_string();
    let args = ["session", "reset", &id, "--by", "flywheel", "--why", "x"];
    let error = try_yard_command(&world.dir, &world.store, &args).unwrap_err();
    assert_eq!(error.to_string(), format!("{ticket} is closed"));
    assert_eq!(world.store.lane_session(ticket).unwrap(), Some(before));
}

/// Build, a review during which a role resets the lane's session as `target`
/// names it (from the ticket and the session id), then the fix.
fn reset_lane_then_fix(name: &str, target: fn(TicketId, i64) -> String) {
    let world = World::new(name);
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    // A role runs `yard session reset` on the lane's session while the code
    // review runs, after the build and before the fix.
    let open = world.opener();
    let dir = world.dir.clone();
    world.jobs.on_start(JobKind::Review, move |key| {
        let store = open();
        let lane = store.lane_session(ticket).unwrap().unwrap();
        let reset = yard_command(
            &dir,
            &store,
            &[
                "session",
                "reset",
                &target(ticket, lane.id),
                "--by",
                "flywheel",
                "--why",
                "keeps a wrong idea",
            ],
        );
        assert!(
            reset.text.contains("starts its next activation"),
            "{}",
            reset.text
        );
        let finding = json!({"findings": [
            {"text": "src/widget.rs:4: the fourth item is still dropped", "cause": "implementation"}
        ]});
        store
            .end_job_with_form(ticket, Some(key), key, "findings", &finding.to_string())
            .unwrap();
    });
    build_then_fix(&world, ticket);

    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("reset".to_string()))]
    );
}

/// pipeline.md section 4: Fiber's hub refuses a resume of a session it does
/// not hold with its own text; it is retried as a new session too.
#[test]
fn a_fiber_hub_refusal_is_retried_as_a_new_session() {
    let world = World::new("lane-fiber-refused");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || {
        world.jobs.script_text(
            JobKind::Fix,
            JobState::Failed,
            JobOutput::None,
            "hub rejected subscribe: not_found: no such session\n",
        );
        world.jobs.on_start(JobKind::Fix, |_| {});
    });
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
    assert_eq!(world.named(ticket, "job.retried").len(), 1);
}

/// pipeline.md section 4: the harness that serves the model is not the one
/// the session ran in: its id is not the new harness's, so a new session
/// starts, recorded `harness`.
#[test]
fn a_session_of_another_harness_is_not_resumed() {
    let world = World::new("lane-harness");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.change_harness();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix(&world, ticket);
    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("harness".to_string()))]
    );
}

/// pipeline.md section 4: a resume the runner refuses when it is asked
/// starts a new session in its place, and the record says so: the job's
/// latest pick is `new`, `refused`, not the `resumed` it planned.
#[test]
fn a_resume_refused_at_once_is_recorded_as_a_new_session() {
    let world = World::new("lane-refused-now");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    build_then_fix_after(&world, ticket, || world.jobs.refuse_resumes());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [
            ("resumed".to_string(), None),
            ("new".to_string(), Some("refused".to_string()))
        ]
    );
    let fix = world.jobs.started();
    let fix = fix.iter().rfind(|spec| spec.kind == JobKind::Fix).unwrap();
    assert!(fix.lane.resume.is_none());
}

/// pipeline.md section 4: a worktree at a new path is one of the causes of
/// a new session: a harness finds a session by the directory it ran in.
#[test]
fn a_session_whose_worktree_moved_is_not_resumed() {
    let world = World::new("lane-moved");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.jobs.use_model(JobKind::Fix, "example/a-1", "a");
    // The build's session ran in another directory than the fix runs in.
    let open = world.opener();
    world.jobs.on_start(JobKind::Review, move |_| {
        let store = open();
        let lane = store.lane_session(ticket).unwrap().unwrap();
        let place = yard::store::LanePlace {
            model: lane.model.as_deref(),
            host: "test-host",
            worktree: "/somewhere/else",
        };
        store
            .lane_session_prompted(ticket, lane.job.as_deref().unwrap(), &place, 1, true)
            .unwrap();
    });

    build_then_fix(&world, ticket);

    assert_eq!(world.jobs.resumed(), Vec::new());
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Fix),
        [("new".to_string(), Some("worktree".to_string()))]
    );
}

/// pipeline.md section 5: a failed check goes back to the session that
/// wrote the code, resumed with the failure.
#[test]
fn a_failed_check_resumes_the_authors_session() {
    let world = World::new("lane-repair");
    let ticket = world.ticket();
    world.jobs.resumable();
    world.jobs.use_model(JobKind::Build, "example/a-1", "a");
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    let failed = JobOutput::Check {
        failed: vec!["widgets::holds_three".to_string()],
        failed_on_base: Vec::new(),
        exit: "exit 101".to_string(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        flaky: Vec::new(),
        test_report: None,
    };
    world.jobs.script(JobKind::Check, JobState::Failed, failed);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The repair's."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let resumed = world.jobs.resumed_specs();
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(resumed[0].kind, JobKind::Build);
    assert!(resumed[0].repair.is_some());
    assert!(resumed[0].lane.news.is_some());
    // The build starts anew from the question pass's session, which ran on
    // no model (t-1083); the repair resumes the build's.
    assert_eq!(
        sessions_picked(&world, ticket, JobKind::Build),
        [
            ("new".to_string(), Some("model".to_string())),
            ("resumed".to_string(), None)
        ]
    );
}
