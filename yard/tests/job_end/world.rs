//! The `World` fixture of the `job_end` tests: a store, fake GitHub, git,
//! clock and job runner on a temp dir, and the constants and forms every
//! area shares.
//!
//! Edit it for: a helper more than one area of `job_end` uses.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use yard::conductor::{Conductor, Report};
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobKind, JobRunner};
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::{PrNumber, TicketId, Tier, Timestamp};

use crate::hermetic;

pub(crate) const REPO: &str = "example/widgets";
pub(crate) const PR: PrNumber = PrNumber(1);
pub(crate) const TICKET: &str =
    "## Problem\n\nA full widget drops items.\n\n## Done when\n\n- [ ] a test\n";

/// A build form that passes.
pub(crate) fn done_form(changed: &str) -> String {
    json!({
        "changed": changed,
        "check": "- `cargo test widget_full`: 1 test passes",
        "left_out": "",
        "weakened": "none",
    })
    .to_string()
}

pub(crate) struct World {
    pub(crate) dir: PathBuf,
    pub(crate) clock: Arc<FakeClock>,
    pub(crate) store: Store,
    pub(crate) github: FakeGitHub,
    pub(crate) jobs: FakeJobRunner,
    pub(crate) git: FakeGit,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl World {
    pub(crate) fn new(name: &str) -> World {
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
    pub(crate) fn ticket(&self) -> TicketId {
        let ticket = self.ticket_of(TicketKind::Task);
        self.no_questions(ticket);
        ticket
    }

    /// A ticket of `kind` whose question pass a test scripts itself.
    pub(crate) fn ticket_of(&self, kind: TicketKind) -> TicketId {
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
    pub(crate) fn no_questions(&self, ticket: TicketId) {
        let form = json!({"questions": [], "estimate": 100}).to_string();
        self.ends_with(JobKind::Questions, ticket, "done", form);
    }

    /// The events of the ticket's record, by name.
    pub(crate) fn named(&self, ticket: TicketId, name: &str) -> Vec<serde_json::Value> {
        self.store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == name)
            .map(|event| event.payload)
            .collect()
    }

    pub(crate) fn run(&self, ticket: TicketId) -> Report {
        self.run_with(ticket, &self.jobs)
    }

    pub(crate) fn run_with(&self, ticket: TicketId, jobs: &dyn JobRunner) -> Report {
        self.try_run(ticket, jobs).unwrap()
    }

    pub(crate) fn try_run(&self, ticket: TicketId, jobs: &dyn JobRunner) -> Result<Report, String> {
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
    pub(crate) fn opener(&self) -> impl Fn() -> Store + 'static {
        let (path, clock) = (self.dir.join("yard.db"), self.clock.clone());
        move || Store::open(&path, clock.clone()).unwrap()
    }

    /// The next job of `kind` runs `yard job end <outcome>` with `form`.
    pub(crate) fn ends_with(
        &self,
        kind: JobKind,
        ticket: TicketId,
        outcome: &'static str,
        form: String,
    ) {
        let open = self.opener();
        self.jobs.on_start(kind, move |key| {
            open()
                .end_job_with_form(ticket, Some(key), key, outcome, &form)
                .unwrap();
        });
    }

    /// The code and behaviour reviews approve, each through `yard job end`.
    pub(crate) fn reviews_approve(&self, ticket: TicketId) {
        let none = json!({"findings": []}).to_string();
        self.ends_with(JobKind::Review, ticket, "approved", none.clone());
        self.ends_with(JobKind::Behaviour, ticket, "approved", none);
    }

    /// The next verify closes every finding it was sent, through its form.
    pub(crate) fn verify_closes(&self, ticket: TicketId) {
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

    pub(crate) fn started(&self, kind: JobKind) -> usize {
        self.jobs
            .started()
            .iter()
            .filter(|spec| spec.kind == kind)
            .count()
    }
}
