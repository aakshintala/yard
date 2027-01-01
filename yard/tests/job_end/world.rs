//! The `World` fixture of the `job_end` tests: a store, fake GitHub, git,
//! clock and job runner on a temp dir, and the constants and forms every
//! area shares.
//!
//! Edit it for: a helper more than one area of `job_end` uses.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use yard::StoreConfig;

use serde_json::json;
use yard::conductor::{Conductor, Outcome, Report, Wait};
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeCodeHost;
use yard::ports::github::{CheckState, PrWait};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobKind, JobRunner};
pub(super) use yard::store::testing::TicketEvents;
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::{PrNumber, TicketId, Tier, Timestamp};

// This shared fixture is also compiled by the end-to-end tests.
#[allow(clippy::duplicate_mod)]
#[path = "../end_to_end/publish_first.rs"]
mod pipeline_fixture;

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
    pub(crate) code_host: FakeCodeHost,
    pub(crate) jobs: FakeJobRunner,
    pub(crate) git: FakeGit,
    pub(crate) fix_window: Option<u64>,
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
        let mut store = Store::open(&dir.join("yard.db"), clock.clone()).unwrap();
        store.set_routing(crate::team::team()).unwrap();
        World {
            store,
            dir,
            clock,
            code_host: FakeCodeHost::new(),
            jobs: {
                let jobs = FakeJobRunner::new();
                jobs.through_tool();
                jobs
            },
            git: FakeGit::new(),
            fix_window: None,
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
            code_host: &self.code_host,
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
                if let Some(window) = self.fix_window {
                    let text = pipeline_fixture::PUBLISH_FIRST
                        .replace("pipeline.publish_first", "pipeline.default")
                        .replace("session = \"fresh\"", "session = \"continue\"")
                        .replace("pass = \"publish\"", "pass = \"code_review\"")
                        .replace("approved = \"merge\"", "approved = \"publish\"")
                        .replace(
                            "pass = \"code_review\"\n\n[pipeline.default.code_review]",
                            "pass = \"merge\"\n\n[pipeline.default.code_review]",
                        )
                        .replace(
                            "brief = \"fix\"",
                            &format!("brief = \"fix\"\ncompact_window_tokens = {window}"),
                        );
                    config.pipelines = yard::conductor::pipeline_load::load(&text).unwrap();
                }
                config
            }),
            retake: None,
            told_main_red: Default::default(),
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

/// Run `git` in `dir`, panicking when it fails.
pub(crate) fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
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
pub(crate) fn real_worktree(world: &World) -> (PathBuf, PathBuf) {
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
    git_in(&checkout, &["checkout", "--quiet", "-b", "yard/t-1"]);
    let worktree = Worktree {
        path: checkout.clone(),
        branch: "yard/t-1".to_string(),
    };
    let git = LiveGit::new(root.join("clones"), root.join("worktrees"));
    world.git.use_real_worktree(git, worktree);
    (checkout, remote)
}

/// The `job.model_picked` of each job of `kind`, oldest first: its
/// `session` and `why`.
pub(crate) fn sessions_picked(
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
pub(crate) fn build_then_fix(world: &World, ticket: TicketId) {
    build_then_fix_after(world, ticket, || {});
}

/// [`build_then_fix`], with `before_fix` run just before the fix's end is
/// scripted.
pub(crate) fn build_then_fix_after(world: &World, ticket: TicketId, before_fix: impl FnOnce()) {
    let mut build =
        serde_json::from_str::<serde_json::Value>(&done_form("- The build's.")).unwrap();
    build["approach"] = json!("APPROACH-7f1: the widget counts its items first.");
    build_of_then_fix(world, ticket, &build, before_fix);
}

/// [`build_then_fix_after`] with `build` as the build's form.
pub(crate) fn build_of_then_fix(
    world: &World,
    ticket: TicketId,
    build: &serde_json::Value,
    before_fix: impl FnOnce(),
) {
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
            let snapshot = FakeCodeHost::snapshot(&pushed, CheckState::Passed);
            world.code_host.set_pr(PR, snapshot).unwrap();
        }
        if world.started(JobKind::Verify) > 0 {
            break;
        }
    }
    assert!(world.started(JobKind::Fix) >= 1);
}
