//! One ticket through the conductor, in process: the in-memory store and the
//! fakes for GitHub, git and the job runner. No network, no child process.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;
#[path = "end_to_end/review_notes.rs"]
mod review_notes;

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use yard::conductor::{
    Conductor, ConductorError, Config, Event, Outcome, ParkReason, Report, Step, Wait,
};
use yard::config::{Glob, MergeMeasure};
use yard::ports::PortError;
use yard::ports::clock::Clock;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::{FakeGit, FakeRepair};
use yard::ports::git::{
    Git, Located, MergeMain, Migrations, Remerged, Renumber, Start, Undone, VersionFormat, Worktree,
};
use yard::ports::github::fake::FakeGitHub;
use yard::ports::github::{
    BaseCi, Check, CheckState, GitHub, IssueClose, Mergeable, OpenPr, PrSnapshot, PrState, PrWait,
    Rerun, Reruns, ReviewStatus, Squash,
};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{
    Description, JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState,
    MergeConflict,
};
use yard::store::{
    Cause, Moved, NewTicket, ParkRouting, PostFilter, PostKind, ReceiptKey, Store, StoreError,
    TicketKind, TicketState, command_hash,
};
use yard::types::{CommitSha, FindingId, IssueNumber, JobId, PrNumber, TicketId, Tier, Timestamp};

const REPO: &str = "example/widgets";
const LEASE: Duration = Duration::from_secs(600);
/// The default window: `ci_start_minutes` of 15.
const CI_START: Duration = Duration::from_secs(15 * 60);

/// A quote of a line that still shows each of `open`, as a Verifier that
/// keeps them open gives (D-203-1).
fn quoted(open: &[FindingId]) -> Vec<(FindingId, yard::ports::job_runner::Quote)> {
    open.iter()
        .map(|id| {
            let quote = yard::ports::job_runner::Quote {
                file: "src/lib.rs".to_string(),
                line: format!("still broken {}", id.0),
                why: "the fix's test does not reach it".to_string(),
            };
            (*id, quote)
        })
        .collect()
}

/// A fresh dir for one world's pass locks.
fn passes_dir(name: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = hermetic::temp_path(&format!("{name}-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.passes);
    }
}

struct World {
    passes: std::path::PathBuf,
    clock: Arc<FakeClock>,
    store: Store,
    github: FakeGitHub,
    jobs: FakeJobRunner,
    git: FakeGit,
}

impl World {
    fn new() -> World {
        World::routed(ParkRouting::default())
    }

    /// A world with `routing` as who takes parks and missing-part notes.
    fn routed(routing: ParkRouting) -> World {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        World {
            passes: passes_dir("e2e"),
            store: Store::in_memory(clock.clone())
                .unwrap()
                .with_routing(routing),
            clock,
            github: FakeGitHub::new(),
            jobs: FakeJobRunner::new(),
            git: FakeGit::new(),
        }
    }

    fn conductor(&self, holder: &str) -> Conductor<'_> {
        self.conductor_over(holder, &self.jobs)
    }

    /// A conductor whose jobs start through `jobs`.
    fn conductor_over<'a>(&'a self, holder: &str, jobs: &'a dyn JobRunner) -> Conductor<'a> {
        Conductor {
            fresh: None,
            store: &self.store,
            github: &self.github,
            jobs,
            git: &self.git,
            config: Config {
                merge_check: None,
                migrations: None,
                quota: Default::default(),
                models: Default::default(),
                holder: holder.to_string(),
                host: "test-host".to_string(),
                lease: LEASE,
                passes: self.passes.clone(),
                deep_paths: Vec::new(),
                ci_start: CI_START,
                required_checks: Vec::new(),
                main_checks: Vec::new(),
                waits: Default::default(),
                environment_hints: Vec::new(),
                docs: Default::default(),
                merge: Default::default(),
                receipt_days: 3,
                merge_lock_lease: std::time::Duration::from_secs(60),
                pull_requests: Default::default(),
                check_timeout: std::time::Duration::from_secs(1800),
                pipelines: Default::default(),
                pr_template: Default::default(),
                briefs: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("briefs")
                    .into(),
                title_max: 80,
                dispatch_stop_after: 5,
                failed_test_pattern: None,
                second_review: None,
                limits: Default::default(),
            },
        }
    }

    fn run(&self, ticket: TicketId) -> Report {
        self.conductor("lane-a").run(ticket).unwrap()
    }

    fn ticket(&self, kind: TicketKind, blocked_by: &[TicketId]) -> TicketId {
        let new = NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind,
            internal: false,
            blocked_by: blocked_by.to_vec(),
            tier: Tier::Normal,
        };
        self.store.new_ticket(&new).unwrap().id
    }

    /// A task moved onto yard, carrying `moved`.
    fn moved(&self, moved: Moved) -> TicketId {
        let new = NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        self.store.new_ticket_moved(&new, &moved).unwrap().id
    }

    /// The names in the ticket's record, oldest first.
    /// The ticket's record, less its `placed`, which says where it runs, and
    /// the queue sightings, which time a wait: neither says how far it got.
    /// The first test checks `placed`.
    fn record(&self, ticket: TicketId) -> Vec<String> {
        let events = self.store.events(ticket).unwrap();
        let names = events.into_iter().map(|event| event.name);
        // The fake runner picks no model for most kinds, so each of their
        // starts is a `job.started`; production appends one only for a check.
        names
            .filter(|name| {
                name != "placed" && name != "job.started" && !name.starts_with("ci.queued_")
            })
            // A wip save follows every job; `wip_saves` reads them.
            .filter(|name| !name.starts_with("wip."))
            .collect()
    }

    fn job_kinds(&self) -> Vec<JobKind> {
        self.jobs.started().iter().map(|spec| spec.kind).collect()
    }
}

/// A clock that appends `unparked` on its `at`-th read, through a second
/// connection to the same file. The read is the one a CI window check makes
/// after it has read the record, so the unpark lands between the two.
struct UnparkOnRead {
    clock: Arc<FakeClock>,
    reads: AtomicUsize,
    at: usize,
    armed: AtomicBool,
    other: Mutex<Store>,
    ticket: OnceLock<TicketId>,
}

impl Clock for UnparkOnRead {
    fn now(&self) -> Timestamp {
        let armed = self.armed.load(Ordering::SeqCst);
        if armed && self.reads.fetch_add(1, Ordering::SeqCst) + 1 == self.at {
            let ticket = *self.ticket.get().unwrap();
            self.other
                .lock()
                .unwrap()
                .append_event(ticket, "unparked", &serde_json::json!({"by": "test"}))
                .unwrap();
        }
        self.clock.now()
    }
}

/// A world whose record is a file, so a second connection can write to it
/// while the conductor is between its read and its write.
fn racing_world(at: usize) -> (World, Arc<UnparkOnRead>) {
    let dir = passes_dir("race");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let other = Store::open(&path, clock.clone()).unwrap();
    let hook = Arc::new(UnparkOnRead {
        clock: clock.clone(),
        reads: AtomicUsize::new(0),
        at,
        armed: AtomicBool::new(false),
        other: Mutex::new(other),
        ticket: OnceLock::new(),
    });
    let store = Store::open(&path, hook.clone()).unwrap();
    let world = World {
        passes: dir,
        clock,
        store,
        github: FakeGitHub::new(),
        jobs: FakeJobRunner::new(),
        git: FakeGit::new(),
    };
    (world, hook)
}

fn sha(text: &str) -> CommitSha {
    CommitSha(text.to_string())
}

fn done() -> Report {
    Report {
        outcome: Outcome::Done,
        alerts: Vec::new(),
    }
}

#[test]
fn a_pass_on_another_host_than_the_one_a_ticket_is_placed_on_touches_no_disk() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // An earlier pass, on another host, died before `claim.done`.
    let payload = serde_json::json!({"host": "other-host"});
    world
        .store
        .append_event(ticket, "placed", &payload)
        .unwrap();

    let error = world.conductor("lane-a").run(ticket).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("placed on other-host, not test-host"),
        "{error}"
    );
    let names: Vec<String> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .map(|event| event.name)
        .collect();
    assert_eq!(names, ["placed"]);
    assert_eq!(world.git.worktree_calls(), 0);
}

#[test]
fn a_ticket_runs_from_claim_to_after_merge_with_each_step_in_the_record_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let dependant = world.ticket(TicketKind::Task, &[ticket]);

    assert_eq!(world.run(ticket), done());
    // The host goes in the record before the worktree is made.
    let events = world.store.events(ticket).unwrap();
    assert_eq!(events[0].name, "placed");
    assert_eq!(events[1].name, "claim.done");

    let record = [
        "claim.done",
        "questions.done",
        "build.done",
        "check.done",
        "push.done",
        "open_pr.done",
        "wait_ci.done",
        "review.done",
        "review.done",
        "merge.done",
        "after_merge.worktree_removed",
        "after_merge.branch_deleted",
        "after_merge.done",
    ];
    assert_eq!(world.record(ticket), record);
    assert_eq!(
        world.job_kinds(),
        [
            JobKind::Questions,
            JobKind::Build,
            JobKind::Check,
            JobKind::Review,
            JobKind::Behaviour
        ]
    );

    // The PR was opened for the pushed commit and merged with the review
    // status on that exact commit.
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert_eq!(world.github.opened()[0].head, sha("c1"));
    assert_eq!(
        world.github.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
    let pr = world.github.fetch_pr(REPO, PrNumber(1)).unwrap();
    assert_eq!(pr.state, PrState::Merged);

    // After merge: the ticket is closed, its claim is gone and the ticket it
    // blocked is ready.
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
    let last = world.store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.payload, serde_json::json!({"unblocked": ["t-2"]}));
    let ready = world.store.ready_list().unwrap();
    assert_eq!(ready.iter().map(|t| t.id).collect::<Vec<_>>(), [dependant]);

    // The run and its jobs are in the store.
    let runs = world.store.runs(ticket).unwrap();
    assert_eq!(runs[0].outcome.as_deref(), Some("done"));
    let jobs = world.store.jobs(ticket).unwrap();
    assert!(
        jobs.iter()
            .all(|job| job.state == Some(JobState::Succeeded))
    );

    // A finished ticket stays finished: another pass does nothing.
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.record(ticket), record);
    assert_eq!(world.jobs.started().len(), 5);
}

#[test]
fn a_review_finding_is_fixed_and_verified_before_the_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "The widget drops its fourth item without an error.";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::TestGap)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);

    // The fix is a new commit. GitHub still shows the PR at the old head, so
    // the conductor waits instead of trusting that head's green checks.
    let stale = PrWait::StaleHead {
        seen: sha("c1"),
        pushed: sha("c2"),
    };
    let waiting = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Pr(stale),
    };
    assert_eq!(world.run(ticket).outcome, waiting);

    // GitHub catches up, and the next pass carries on from the record alone.
    let caught_up = FakeGitHub::snapshot(&sha("c2"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), caught_up).unwrap();
    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.record(ticket),
        [
            "claim.done",
            "questions.done",
            "build.done",
            "check.done",
            "push.done",
            "open_pr.done",
            "wait_ci.done",
            "review.done",
            "review.done",
            "fix.done",
            "check.done",
            "push.done",
            "wait_ci.done",
            "verify.done",
            "merge.done",
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done",
        ]
    );

    // The fix and the verify were each given the finding, the verify with
    // the fix's claim beside it, and the verify closed it.
    let started = world.jobs.started();
    for kind in [JobKind::Fix, JobKind::Verify] {
        let spec = started.iter().find(|spec| spec.kind == kind).unwrap();
        assert_eq!(spec.findings.len(), 1, "{kind}");
        let body = &spec.findings[0].body;
        assert_eq!(body.lines().next(), Some(finding), "{kind}");
        assert_eq!(spec.findings[0].cause, Cause::TestGap, "{kind}");
    }
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    // `review.done` gives each finding's cause in the order of its ids.
    let reviews: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "review.done")
        .map(|event| event.payload["causes"].clone())
        .collect();
    assert_eq!(
        reviews,
        [serde_json::json!(["test_gap"]), serde_json::json!([])]
    );

    // The review status went on the fixed commit, the one that merged.
    assert_eq!(
        world.github.statuses(),
        [(sha("c2"), ReviewStatus::Approved)]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    let outcomes: Vec<_> = world.store.runs(ticket).unwrap();
    let outcomes: Vec<_> = outcomes.iter().map(|run| run.outcome.as_deref()).collect();
    assert_eq!(outcomes, [Some("wait"), Some("done")]);
}

/// Each job is named the repo docs its step, the ticket's labels and, for a
/// fix, review or verify, the branch's diff call for (move.md section 9).
#[test]
fn each_job_is_named_the_repo_docs_its_step_labels_and_diff_call_for() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.store.label(ticket, "area:tui", false).unwrap();
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("The widget drops an item.".to_string(), Cause::TestGap)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .git
        .set_changed_paths(&["crates/app/tests/screens.rs"]);
    // A named file main does not have is left out.
    world.git.set_not_on_main(&["docs/gone.md"]);
    let mut conductor = world.conductor("lane-a");
    conductor.config.docs = toml::from_str(
        r#"
        always = ["AGENTS.md", "docs/gone.md"]
        by_step = { build = ["docs/code-quality.md"] }
        by_label = { "area:tui" = ["docs/tui.md"], "area:cli" = ["docs/cli.md"] }
        by_path = { "crates/*/tests/" = ["docs/testing.md"], "Cargo.toml" = ["docs/deps.md"] }
        rule = "When code and a doc disagree, the doc wins."
        "#,
    )
    .unwrap();
    conductor.run(ticket).unwrap();
    let caught_up = FakeGitHub::snapshot(&sha("c2"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), caught_up).unwrap();
    assert_eq!(conductor.run(ticket).unwrap(), done());

    let started = world.jobs.started();
    let docs = |kind: JobKind| {
        let spec = started.iter().find(|spec| spec.kind == kind).unwrap();
        spec.docs.clone()
    };
    let section = |files: &[&str]| {
        let list: String = files.iter().map(|file| format!("- `{file}`\n")).collect();
        format!(
            "## Repo docs\n\nRead these files of the repo before you start:\n\n{list}\n\
             When code and a doc disagree, the doc wins.\n"
        )
    };
    assert_eq!(
        docs(JobKind::Build),
        section(&["AGENTS.md", "docs/code-quality.md", "docs/tui.md"])
    );
    for kind in [JobKind::Review, JobKind::Fix, JobKind::Verify] {
        let named = section(&["AGENTS.md", "docs/tui.md", "docs/testing.md"]);
        assert_eq!(docs(kind), named, "{kind}");
    }
    // The check runs no model and reads no brief.
    assert_eq!(docs(JobKind::Check), "");
}

#[test]
fn a_pr_read_with_a_stale_head_or_no_checks_is_a_wait() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    // The record says c1 was pushed and a PR is open. GitHub still shows c0.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let pr = world.github.open_pr(&open_pr(&worktree, "c0")).unwrap();
    let job = JobId(1);
    // Made through the fake git, so its ancestry is known to the fake.
    let commit = world.git.commit(&worktree, "t-7: work").unwrap();
    assert_eq!(commit, sha("c1"));
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree,
        },
        Event::QuestionsAsked {
            job,
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job,
            commit: commit.clone(),
            node: None,
        },
        Event::Checked {
            job,
            commit: commit.clone(),
            receipt: None,
        },
        Event::Pushed {
            commit: commit.clone(),
        },
        Event::PrOpened { pr },
    ] {
        let (name, payload) = event.to_row().unwrap();
        world.store.append_event(ticket, &name, &payload).unwrap();
    }
    let record = world.record(ticket);

    let stale = PrWait::StaleHead {
        seen: sha("c0"),
        pushed: commit.clone(),
    };
    let waits = |on| Outcome::Wait {
        step: Step::WaitCi,
        on,
    };
    assert_eq!(world.run(ticket).outcome, waits(Wait::Pr(stale)));

    // The right head with an empty check list is still a wait.
    let mut snapshot = FakeGitHub::snapshot(&commit, CheckState::Passed);
    snapshot.checks.clear();
    world.github.set_pr(pr, snapshot).unwrap();
    assert_eq!(
        world.run(ticket).outcome,
        waits(Wait::Pr(PrWait::NoChecks {
            mergeable: Mergeable::Mergeable
        }))
    );

    // So is a check that has not finished.
    let pending = FakeGitHub::snapshot(&commit, CheckState::Pending);
    world.github.set_pr(pr, pending).unwrap();
    assert_eq!(world.run(ticket).outcome, waits(Wait::ChecksPending));

    // A wait appends nothing and starts no job, and the lane keeps its claim.
    assert_eq!(world.record(ticket), record);
    assert_eq!(world.jobs.started(), Vec::new());
    assert!(matches!(
        world.conductor("lane-b").run(ticket),
        Err(ConductorError::Store(StoreError::AlreadyClaimed { holder, .. })) if holder == "lane-a"
    ));

    // Once the pushed head shows green, the same ticket carries on to the end.
    let green = FakeGitHub::snapshot(&commit, CheckState::Passed);
    world.github.set_pr(pr, green).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(
        world.record(ticket)[record.len()..],
        [
            "wait_ci.done",
            "review.done",
            "review.done",
            "merge.done",
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done"
        ]
    );
}

/// A ticket whose PR is open at the pushed commit `c1`, with no checks on it
/// and a mergeable state GitHub has not worked out yet, as just after a push.
fn no_checks_at_the_pushed_head(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    no_checks_at(world, Mergeable::Unknown);
    ticket
}

/// Show the PR open at `c1` with no checks, in `mergeable` state.
fn no_checks_at(world: &World, mergeable: Mergeable) {
    let mut snapshot = FakeGitHub::snapshot(&sha("c1"), CheckState::Pending);
    snapshot.checks.clear();
    snapshot.mergeable = mergeable;
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
}

/// The `ci_missing` park's `seen` when the repo has no workflow that filters
/// by path, 16 minutes after the push of `c1`, and GitHub has still not
/// worked out whether the PR conflicts.
const NO_RUN_IN_16: &str = "no workflow run was created for c1; no check started on c1 in 16 minutes; mergeable state: UNKNOWN";

fn no_checks_wait() -> Outcome {
    Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Pr(PrWait::NoChecks {
            mergeable: Mergeable::Unknown,
        }),
    }
}

#[test]
fn a_pr_with_no_check_parks_as_ci_missing_once_the_window_has_run_out() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);

    // Exactly the window after the push is not yet older than it: a wait.
    world.clock.advance(CI_START);
    let record = world.record(ticket);
    assert_eq!(world.run(ticket).outcome, no_checks_wait());
    assert_eq!(world.record(ticket), record);

    // Past it: parked, with the short sha and the whole minutes, floored.
    world.clock.advance(Duration::from_secs(90));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::WaitCi);
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert_eq!(report.seen, NO_RUN_IN_16);
    let last = world.store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.name, "parked");
    assert_eq!(last.payload["reason"], "ci_missing");
}

/// parks.md section 2: the `ci_missing` park says the changed paths were
/// ignored only when the workflows' filters drop every one of them; a path a
/// filter lets through, or a workflow with no filter, is "no run was created".
#[test]
fn a_ci_missing_park_says_whether_the_workflows_ignored_every_changed_path() {
    let filtered = "on:\n  pull_request:\n    paths-ignore:\n      - 'docs/**'\n";
    let bare = "on: push\n";
    let cases = [
        (
            vec![filtered, filtered],
            vec!["docs/a.md"],
            "every changed path is ignored by the workflows",
        ),
        (
            vec![filtered, bare],
            vec!["docs/a.md"],
            "no workflow run was created for c1",
        ),
        // A path the filter does not ignore: a run was due.
        (
            vec![filtered, filtered],
            vec!["docs/a.md", "src/lib.rs"],
            "no workflow run was created for c1",
        ),
    ];
    for (workflows, changed, cause) in cases {
        let world = World::new();
        let ticket = no_checks_at_the_pushed_head(&world);
        world.git.set_workflows(&workflows);
        world.git.set_changed_paths(&changed);
        world.clock.advance(CI_START + Duration::from_secs(90));
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::CiMissing);
        assert!(
            report.seen.starts_with(&format!("{cause}; ")),
            "{}",
            report.seen
        );
    }
}

#[test]
fn a_pr_with_a_check_never_parks_however_old_the_push() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);

    world.clock.advance(Duration::from_secs(10 * 60 * 60));
    assert_eq!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending,
        }
    );
}

#[test]
fn a_required_check_github_has_not_created_yet_is_pending_until_it_passes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Passed);
    let mut conductor = world.conductor("lane-a");
    conductor.config.required_checks = vec!["ci".to_string(), "late".to_string()];

    // `ci` passed and `late` is not listed yet: CI is not green.
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(conductor.run(ticket).unwrap().outcome, pending);
    assert!(!world.record(ticket).contains(&"wait_ci.done".to_string()));

    let mut snapshot = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
    snapshot.checks.push(Check {
        name: "late".to_string(),
        state: CheckState::Passed,
        run: None,
        queued: false,
        platform: None,
        conclusion: CheckState::Passed.conclusion(),
    });
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    assert_eq!(conductor.run(ticket).unwrap(), done());
}

/// A conductor for a repo whose PRs open as drafts labelled `yard`. The
/// draft waits for `ci` only; once ready, for `ci` and `late`, which GitHub
/// also requires to merge.
fn draft_conductor(world: &World) -> Conductor<'_> {
    let mut conductor = world.conductor("lane-a");
    conductor.config.required_checks = vec!["ci".to_string(), "late".to_string()];
    conductor.config.pull_requests = yard::config::PullRequests {
        draft: true,
        labels: vec!["yard".to_string()],
        draft_checks: vec!["ci".to_string()],
    };
    world.github.require_check("late");
    conductor
}

/// The fake's PR at `c1` with `ci` and `late` both passed.
fn late_passed() -> PrSnapshot {
    let mut snapshot = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
    snapshot.checks.push(Check {
        name: "late".to_string(),
        state: CheckState::Passed,
        run: None,
        queued: false,
        platform: None,
        conclusion: CheckState::Passed.conclusion(),
    });
    snapshot
}

#[test]
fn a_draft_pr_is_reviewed_on_its_draft_checks_marked_ready_after_the_last_round_and_merged_on_the_required_ones()
 {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);

    // `late` is not listed: a draft head is judged on `ci` alone, so it goes
    // to review, and the PR is marked ready after the last round. The merge
    // then waits for `late`.
    let report = conductor.run(ticket).unwrap();
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::ChecksPending,
                ..
            }
        ),
        "{report:?}"
    );
    let opened = &world.github.opened()[0];
    assert!(opened.draft);
    assert_eq!(opened.labels, ["yard"]);
    assert_eq!(world.github.marked_ready(), [PrNumber(1)]);
    assert!(!world.github.is_draft(PrNumber(1)));
    let record = world.record(ticket);
    let at = |name: &str| record.iter().position(|n| n == name).unwrap();
    assert!(at("wait_ci.done") < at("review.done"));
    assert!(record.iter().rposition(|n| n == "review.done").unwrap() < at("pr.ready"));
    assert!(!record.contains(&"merge.done".to_string()), "{record:?}");

    // Another pass with `late` still missing waits again and marks nothing.
    conductor.run(ticket).unwrap();
    assert_eq!(world.github.marked_ready(), [PrNumber(1)]);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));

    world.github.set_pr(PrNumber(1), late_passed()).unwrap();
    assert_eq!(conductor.run(ticket).unwrap(), done());
    let pr = world.github.fetch_pr(REPO, PrNumber(1)).unwrap();
    assert_eq!(pr.state, PrState::Merged);
    assert_eq!(world.github.marked_ready(), [PrNumber(1)]);
}

#[test]
fn a_pr_that_is_ready_on_github_is_judged_on_the_required_checks_whatever_yards_record_says() {
    // Fiber's names: a draft reports `ci-draft`, a ready PR `ci`. A PR made
    // ready by hand, or adopted ready, never shows `ci-draft`, so judging it
    // on `draft_checks` would wait for ever.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = draft_conductor(&world);
    conductor.config.pull_requests.draft_checks = vec!["ci-draft".to_string()];

    let report = conductor.run(ticket).unwrap();
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::ChecksPending,
                ..
            }
        ),
        "{report:?}"
    );
    assert!(world.github.is_draft(PrNumber(1)));

    // Someone marks it ready; GitHub reruns CI, which reports `ci` and `late`.
    world.github.mark_ready(REPO, PrNumber(1)).unwrap();
    world.github.set_pr(PrNumber(1), late_passed()).unwrap();
    assert_eq!(conductor.run(ticket).unwrap(), done());
    assert!(world.record(ticket).contains(&"pr.ready".to_string()));
    let pr = world.github.fetch_pr(REPO, PrNumber(1)).unwrap();
    assert_eq!(pr.state, PrState::Merged);
}

#[test]
fn a_repo_without_pull_requests_opens_its_pr_ready_and_marks_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert_eq!(world.run(ticket), done());
    let opened = &world.github.opened()[0];
    assert!(!opened.draft);
    assert!(opened.labels.is_empty());
    assert!(world.github.marked_ready().is_empty());
    assert!(!world.record(ticket).contains(&"pr.ready".to_string()));
}

#[test]
fn a_refused_mark_ready_parks_ready_failed_to_switchyard_with_githubs_answer() {
    use yard::ports::github::fake::ReadyFailure;
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);
    world.github.fail_next_ready(ReadyFailure::Refused);

    let report = conductor.run(ticket).unwrap();
    let Outcome::Park(park) = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(park.step, Step::Merge);
    assert_eq!(park.reason, ParkReason::ReadyFailed);
    assert!(park.seen.contains("GitHub answered 403"), "{}", park.seen);
    assert!(world.github.marked_ready().is_empty());
    let parks = world.store.parks().unwrap();
    assert_eq!(parks[0].reason, "ready_failed");
    assert_eq!(parks[0].taker, "switchyard");
}

#[test]
fn a_transient_mark_ready_failure_is_tried_once_more_then_parks() {
    use yard::ports::github::fake::ReadyFailure;
    // Once: a wait, and the next pass marks it ready.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);
    world.github.fail_next_ready(ReadyFailure::Transient);
    let report = conductor.run(ticket).unwrap();
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::Merge,
                on: Wait::RateLimited(_),
            }
        ),
        "{report:?}"
    );
    assert!(world.record(ticket).contains(&"pr.ready_retry".to_string()));
    conductor.run(ticket).unwrap();
    assert_eq!(world.github.marked_ready(), [PrNumber(1)]);

    // Twice in a row: the second parks `ready_failed`.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);
    world.github.fail_next_ready(ReadyFailure::Transient);
    world.github.fail_next_ready(ReadyFailure::Transient);
    conductor.run(ticket).unwrap();
    let report = conductor.run(ticket).unwrap();
    let Outcome::Park(park) = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(park.reason, ParkReason::ReadyFailed);
    assert!(park.seen.contains("GitHub answered 502"), "{}", park.seen);
}

#[test]
fn an_unpark_gives_ci_the_full_window_again() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);

    world.clock.advance(Duration::from_secs(20 * 60));
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Park(report) if report.reason == ParkReason::CiMissing
    ));

    // The window starts at the unpark: 14 minutes later still a wait.
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "test"}))
        .unwrap();
    world.clock.advance(Duration::from_secs(14 * 60));
    assert_eq!(world.run(ticket).outcome, no_checks_wait());

    // Two more minutes and the window has run out again.
    world.clock.advance(Duration::from_secs(2 * 60));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert_eq!(report.seen, NO_RUN_IN_16);
}

#[test]
fn an_unpark_that_lands_between_the_window_check_and_the_park_gives_ci_the_window_again() {
    // Read 4 after the arm is the CI window check's clock read: the pass has
    // read the record and is about to park. The unpark commits there.
    let (world, hook) = racing_world(4);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hook.ticket.set(ticket).unwrap();
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    no_checks_at(&world, Mergeable::Unknown);

    // Past the window: the pass sees the window run out, and the unpark that
    // lands as it does starts the window again. The result is a wait.
    hook.armed.store(true, Ordering::SeqCst);
    world.clock.advance(CI_START + Duration::from_secs(90));
    assert_eq!(world.run(ticket).outcome, no_checks_wait());
    assert_eq!(world.record(ticket).last().unwrap(), "unparked");

    world.clock.advance(CI_START + Duration::from_secs(60));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.seen, NO_RUN_IN_16);
}

#[test]
fn a_conflicting_pr_with_no_checks_merges_main_and_is_not_ci_missing() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    conflict_on(&world, "c1");
    world.clock.advance(Duration::from_secs(60 * 60));
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    assert!(
        world
            .record(ticket)
            .iter()
            .any(|name| name == "wait_ci.merged_main")
    );
}

#[test]
fn a_pr_with_no_run_and_an_unknown_mergeable_state_parks_ci_missing_naming_it() {
    // t-596 (D-596-1): the snapshot has no UNKNOWN mergeable state, so the park
    // cannot name it, and a conflict GitHub has not yet computed reads as none.
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    world.clock.advance(CI_START + Duration::from_secs(60));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert!(
        report.seen.contains("mergeable state: UNKNOWN"),
        "{}",
        report.seen
    );
}

#[test]
fn a_mergeable_pr_with_no_run_parks_ci_missing_without_naming_its_mergeable_state() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    no_checks_at(&world, Mergeable::Mergeable);
    world.clock.advance(CI_START + Duration::from_secs(60));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert!(!report.seen.contains("mergeable state"), "{}", report.seen);
}

#[test]
fn a_pr_unknown_at_one_poll_and_conflicting_at_the_next_merges_main_at_once() {
    // t-596 (D-596-1): each CI-wait poll reads the mergeable state again; a
    // conflict goes to a merge of main with no park and no wait for the window.
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    world.clock.advance(Duration::from_secs(60));
    assert_eq!(world.run(ticket).outcome, no_checks_wait());

    no_checks_at(&world, Mergeable::Conflicting);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.clock.advance(Duration::from_secs(60));
    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    let record = world.record(ticket);
    assert!(record.iter().any(|name| name == "wait_ci.merged_main"));
    assert!(!record.iter().any(|name| name == "parked"));
}

fn open_pr(worktree: &Worktree, head: &str) -> OpenPr {
    OpenPr {
        draft: false,
        labels: Vec::new(),
        repo: REPO.to_string(),
        branch: worktree.branch.clone(),
        head: sha(head),
        title: "Add the widget".to_string(),
        body: String::new(),
    }
}

#[test]
fn a_failed_job_parks_with_a_report_and_the_next_pass_tries_the_step_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(
        report.seen,
        "the local check on c1 failed with no exit recorded"
    );
    assert_eq!(report.logs, ["logs/job-3.log"]);

    // The report is the last thing in the record.
    let last = world.store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.name, "parked");
    assert_eq!(last.payload["step"], "check");
    assert_eq!(last.payload["reason"], "job_failed");
    assert_eq!(last.payload["logs"][0], "logs/job-3.log");

    // A park is a record, not a state: the next pass reruns the check.
    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(
        record[..5],
        [
            "claim.done",
            "questions.done",
            "build.done",
            "parked",
            "check.done"
        ]
    );
    assert_eq!(record.last().unwrap(), "after_merge.done");
}

/// A ticket parked at its check, whose next pass runs where its recorded
/// worktree is not: another host, or roots that changed.
fn parked_at_check(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    ticket
}

#[test]
fn a_worktree_not_where_the_record_has_it_is_rerooted_from_the_pushed_branch() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    let new = Worktree {
        path: "/elsewhere/worktrees/example/widgets/t-1".into(),
        branch: recorded.branch.clone(),
    };
    world.git.locate_next(Located::Rerooted {
        worktree: new.clone(),
        commit: sha("c1"),
    });

    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(record[3..6], ["parked", "worktree.rerooted", "check.done"]);
    // The head is the recorded one: nothing moved.
    assert!(
        !record.contains(&"worktree.moved".to_string()),
        "{record:?}"
    );
    let events = world.store.events(ticket).unwrap();
    let rerooted = events
        .iter()
        .find(|event| event.name == "worktree.rerooted")
        .unwrap();
    assert_eq!(rerooted.payload["from"], recorded.path.to_str().unwrap());
    assert_eq!(
        rerooted.payload["worktree"]["path"],
        new.path.to_str().unwrap()
    );
    assert_eq!(rerooted.payload["commit"], "c1");
}

#[test]
fn a_rerooted_worktree_at_another_head_records_both_events_together() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    let new = Worktree {
        path: "/elsewhere/worktrees/example/widgets/t-1".into(),
        branch: recorded.branch.clone(),
    };
    world.git.locate_next(Located::Rerooted {
        worktree: new,
        commit: sha("c9"),
    });

    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(
        record[3..7],
        [
            "parked",
            "worktree.rerooted",
            "worktree.moved",
            "check.done"
        ]
    );
}

#[test]
fn a_worktree_not_where_the_record_has_it_with_no_pushed_branch_parks() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    world.git.locate_next(Located::Missing);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    let seen = format!(
        "no worktree at {} and no pushed branch",
        recorded.path.display()
    );
    assert_eq!(report.seen, seen);
    let record = world.record(ticket);
    assert!(!record.contains(&"worktree.rerooted".to_string()));
    assert!(!record.contains(&"check.done".to_string()), "{record:?}");
}

/// A ticket with a PR open that GitHub shows at a head the record never
/// pushed (`c0`), so judging it asks git for history in the recorded worktree.
fn waiting_on_a_stale_head(world: &World) -> (TicketId, Worktree) {
    let ticket = world.ticket(TicketKind::Task, &[]);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let pr = world.github.open_pr(&open_pr(&worktree, "c0")).unwrap();
    let job = JobId(1);
    let commit = world.git.commit(&worktree, "t-7: work").unwrap();
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: worktree.clone(),
        },
        Event::QuestionsAsked {
            job,
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job,
            commit: commit.clone(),
            node: None,
        },
        Event::Checked {
            job,
            commit: commit.clone(),
            receipt: None,
        },
        Event::Pushed { commit },
        Event::PrOpened { pr },
    ] {
        let (name, payload) = event.to_row().unwrap();
        world.store.append_event(ticket, &name, &payload).unwrap();
    }
    (ticket, worktree)
}

#[test]
fn a_stale_head_read_reroots_a_worktree_that_is_not_where_the_record_has_it() {
    let world = World::new();
    let (ticket, recorded) = waiting_on_a_stale_head(&world);
    let new = Worktree {
        path: "/elsewhere/worktrees/example/widgets/t-1".into(),
        branch: recorded.branch.clone(),
    };
    world.git.locate_next(Located::Rerooted {
        worktree: new,
        commit: sha("c1"),
    });

    // The ancestry of the stale head is read in the re-rooted worktree: the
    // pass is a wait on it, not a failure of git in the old path.
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { .. }),
            ..
        }
    ));
    assert!(
        world
            .record(ticket)
            .contains(&"worktree.rerooted".to_string())
    );
}

#[test]
fn a_stale_head_read_with_no_worktree_and_no_pushed_branch_parks() {
    let world = World::new();
    let (ticket, recorded) = waiting_on_a_stale_head(&world);
    world.git.locate_next(Located::Missing);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(
        report.seen,
        format!(
            "no worktree at {} and no pushed branch",
            recorded.path.display()
        )
    );
}

fn hinted_conductor<'a>(world: &'a World, hints: &[(&str, &str)]) -> Conductor<'a> {
    let mut conductor = world.conductor("lane-a");
    conductor.config.environment_hints = hints
        .iter()
        .map(|(pattern, hint)| yard::config::EnvironmentHint {
            pattern: pattern.to_string(),
            hint: hint.to_string(),
        })
        .collect();
    conductor
}

/// The `seen` of every `parked` row in the ticket's record, oldest first.
fn parked_seens(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    events
        .iter()
        .filter(|event| event.name == "parked")
        .map(|event| event.payload["seen"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_job_failed_park_whose_text_matches_an_environment_hint_records_the_hint() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let conductor = hinted_conductor(&world, &[("build", "rerun it outside the session")]);
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Build);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let seens = parked_seens(&world, ticket);
    assert_eq!(seens, std::slice::from_ref(&report.seen));
    let text = seens[0]
        .strip_suffix("\nrerun it outside the session")
        .unwrap_or_else(|| panic!("no hint in {:?}", seens[0]));
    assert!(text.contains("build"), "{text}");
}

#[test]
fn a_second_park_with_the_same_text_carries_each_matching_hint_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, JobOutput::None);
    }
    // The first hint's own words hold the second's pattern: matched only
    // against the park's text, the second hint is never added.
    let conductor = hinted_conductor(
        &world,
        &[
            ("no exit recorded", "unpark once the harness note is read"),
            ("harness note", "not matched: only in another hint"),
        ],
    );
    for _ in 0..2 {
        let outcome = conductor.run(ticket).unwrap().outcome;
        assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    }
    let hinted = "the local check on c1 failed with no exit recorded\n\
                  unpark once the harness note is read";
    assert_eq!(parked_seens(&world, ticket), [hinted, hinted]);
}

#[test]
fn a_park_whose_text_matches_an_environment_hint_records_the_hint_in_seen() {
    let hint = |pattern: &str, hint: &str| yard::config::EnvironmentHint {
        pattern: pattern.to_string(),
        hint: hint.to_string(),
    };
    let hints = vec![
        hint(
            "no exit recorded",
            "set the mark not-harness:widgets and unpark",
        ),
        hint(
            "NO EXIT RECORDED",
            "not matched: the pattern is case-sensitive",
        ),
        hint("disk full", "not matched: not in the park's text"),
    ];
    let seen = "the local check on c1 failed with no exit recorded";
    // The `seen` of the last row of a ticket driven to a failed check.
    let parked_seen = |hints: Vec<yard::config::EnvironmentHint>| {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, JobOutput::None);
        let mut conductor = world.conductor("lane-a");
        conductor.config.environment_hints = hints;
        let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
            panic!("expected a park");
        };
        let last = world.store.events(ticket).unwrap().pop().unwrap();
        assert_eq!(last.name, "parked");
        assert_eq!(last.payload["seen"], report.seen);
        report.seen
    };

    assert_eq!(
        parked_seen(hints),
        format!("{seen}\nset the mark not-harness:widgets and unpark")
    );
    // A park that matches no hint is written as it was.
    assert_eq!(
        parked_seen(vec![hint("disk full", "free some space")]),
        seen
    );
}

#[test]
fn a_bug_is_diagnosed_first_and_the_build_is_given_the_report() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.record(ticket)[..4],
        [
            "claim.done",
            "questions.done",
            "diagnose.done",
            "build.done"
        ]
    );
    let started = &world.jobs.started()[1..];
    assert_eq!(started[0].kind, JobKind::Diagnose);
    assert_eq!(started[1].kind, JobKind::Build);
    assert!(
        started[1]
            .brief
            .starts_with("Add the widget\n\nIt should hold three items.")
    );
    // The fake's report is no file, so the brief says it cannot be read.
    assert!(
        started[1]
            .brief
            .contains("## Diagnosis report\n\n(the report at logs/job-2.log cannot be read"),
        "{}",
        started[1].brief
    );
}

#[test]
fn a_conflict_with_main_parks_the_ticket_before_any_job_starts() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    });

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Claim);
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert_eq!(report.seen, "merging main conflicts in src/widget.rs");
    assert!(!world.git.merging());
    assert_eq!(world.record(ticket), ["parked"]);
    assert_eq!(world.jobs.started(), Vec::new());
}

#[test]
fn rounds_alert_from_round_4_and_round_6_waits_for_an_acknowledgement() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // Five verifies in a row leave a finding open: each closes the last and
    // adds a new one, as a finding left open twice parks `finding_stuck`.
    for _ in 0..5 {
        let still_open = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            blocks_main: Vec::new(),
            new: vec!["The widget drops its fifth item.".to_string()],
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, still_open);
    }

    // Run until something other than GitHub catching up with a push stops it.
    let run_through_pushes = || {
        let mut alerts = Vec::new();
        loop {
            let report = world.run(ticket);
            alerts.extend(report.alerts);
            let Outcome::Wait { on, .. } = &report.outcome else {
                return (report.outcome, alerts);
            };
            let Wait::Pr(PrWait::StaleHead { pushed, .. }) = on else {
                panic!("unexpected wait: {on:?}");
            };
            let caught_up = FakeGitHub::snapshot(pushed, CheckState::Passed);
            world.github.set_pr(PrNumber(1), caught_up).unwrap();
        }
    };
    let fixes = || {
        world
            .job_kinds()
            .iter()
            .filter(|kind| **kind == JobKind::Fix)
            .count()
    };

    // Rounds 4 and 5 alert and run. Round 6 alerts and does not start.
    let (outcome, alerts) = run_through_pushes();
    let Outcome::Park(report) = outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Fix);
    assert_eq!(report.reason, ParkReason::RoundLimit);
    assert_eq!(alerts, [4, 5, 6]);
    assert_eq!(fixes(), 5);

    // A role acknowledges; round 6 runs, with its alert, and the ticket merges.
    let acknowledged = Event::RoundsAcknowledged {
        by: "flywheel".to_string(),
    };
    let (name, payload) = acknowledged.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
    assert_eq!(run_through_pushes(), (Outcome::Done, vec![6]));
    assert_eq!(fixes(), 6);
}

/// A role settles the last open finding after the pass has read the record
/// and before it appends the `round_limit` park it derived. The stale park
/// must not be written: the ticket goes on to merge.
#[test]
fn a_settle_landing_before_a_round_limit_park_is_not_parked_over() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    // Each verify closes the open finding and adds one, so none is left open
    // twice.
    for _ in 0..5 {
        let still_open = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            blocks_main: Vec::new(),
            new: vec!["Still off by one.".to_string()],
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, still_open);
    }
    let verifies = || {
        let kinds = world.job_kinds();
        kinds.iter().filter(|k| **k == JobKind::Verify).count()
    };
    let settle = || {
        // Only the read that precedes the park: five verifies ran, the
        // finding is still open.
        let open: Vec<FindingId> = world
            .store
            .open_findings(ticket)
            .unwrap()
            .iter()
            .map(|finding| finding.id)
            .collect();
        if verifies() < 5 || open.is_empty() {
            return;
        }
        let settled = Event::FindingsSettled {
            findings: open.clone(),
            by: "flywheel".to_string(),
            cause: Some(yard::store::Cause::Disputed),
        };
        let (name, payload) = settled.to_row().unwrap();
        world
            .store
            .settle_findings(ticket, &open, &name, &payload)
            .unwrap();
    };
    let github = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        after_read: &settle,
        before_open: &|| {},
        before_merge: &|| {},
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
    };
    let conductor = Conductor {
        fresh: None,
        github: &github,
        ..world.conductor("lane-a")
    };
    let outcome = loop {
        let report = conductor.run(ticket).unwrap();
        let Outcome::Wait { on, .. } = &report.outcome else {
            break report.outcome;
        };
        let Wait::Pr(PrWait::StaleHead { pushed, .. }) = on else {
            panic!("unexpected wait: {on:?}");
        };
        let caught_up = FakeGitHub::snapshot(pushed, CheckState::Passed);
        world.github.set_pr(PrNumber(1), caught_up).unwrap();
    };

    assert_eq!(outcome, Outcome::Done);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

/// A role settles one of two stuck findings after the pass has read the
/// record and before it appends the `finding_stuck` park it derived. The park
/// that is written must not name the settled finding.
#[test]
fn a_settle_landing_before_a_stuck_park_leaves_the_settled_finding_out_of_seen() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let findings = vec![
        (
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        ),
        (
            "The widget leaks its handle.".to_string(),
            Cause::Implementation,
        ),
    ];
    let review = JobOutput::Review {
        findings,
        blocks_main: Vec::new(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    for _ in 0..2 {
        let still_open = JobOutput::Verify {
            quotes: quoted(&[FindingId(1), FindingId(2)]),
            reading: None,
            open: vec![FindingId(1), FindingId(2)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, still_open);
    }
    let verifies = || {
        let kinds = world.job_kinds();
        kinds.iter().filter(|k| **k == JobKind::Verify).count()
    };
    let settled = Cell::new(false);
    let settle = || {
        // Once, on the read that precedes the park: two verifies ran.
        if verifies() < 2 || settled.replace(true) {
            return;
        }
        let one = vec![FindingId(1)];
        let event = Event::FindingsSettled {
            findings: one.clone(),
            by: "flywheel".to_string(),
            cause: Some(yard::store::Cause::Disputed),
        };
        let (name, payload) = event.to_row().unwrap();
        world
            .store
            .settle_findings(ticket, &one, &name, &payload)
            .unwrap();
    };
    let github = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        after_read: &settle,
        before_open: &|| {},
        before_merge: &|| {},
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
    };
    let conductor = Conductor {
        fresh: None,
        github: &github,
        ..world.conductor("lane-a")
    };
    let outcome = loop {
        let report = conductor.run(ticket).unwrap();
        let Outcome::Wait { on, .. } = &report.outcome else {
            break report.outcome;
        };
        let Wait::Pr(PrWait::StaleHead { pushed, .. }) = on else {
            panic!("unexpected wait: {on:?}");
        };
        let caught_up = FakeGitHub::snapshot(pushed, CheckState::Passed);
        world.github.set_pr(PrNumber(1), caught_up).unwrap();
    };

    assert!(settled.get());
    let Outcome::Park(report) = outcome else {
        panic!("expected a park, got {outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::FindingStuck);
    let lines: Vec<&str> = report.seen.lines().collect();
    assert_eq!(lines.len(), 2, "{}", report.seen);
    assert!(lines[1].starts_with("2 "), "{}", report.seen);
}

/// A Verifier repeats a finding the fix changed, quoting a line the verified
/// commit no longer holds: that verify is unverified for the finding, the fix
/// is verified once more with a note in the brief, and the ticket does not
/// park `finding_stuck` (D-203-1).
#[test]
fn a_verify_that_repeats_a_finding_with_no_current_quote_does_not_park() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The parser splits on every comma.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let open = |line: &str| JobOutput::Verify {
        quotes: vec![(
            FindingId(1),
            yard::ports::job_runner::Quote {
                file: "src/parse.rs".to_string(),
                line: line.to_string(),
                why: "split_test passes a single field".to_string(),
            },
        )],
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    // Round 1's verify quotes a line its commit holds; round 2's repeats a
    // line the fix replaced; the retry closes the finding.
    world.git.set_absent_lines(&["let fields = s.split(',');"]);
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        open("let fields = s.splitn(2, ',');"),
    );
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        open("  let fields = s.split(',');"),
    );
    let closed = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, closed);

    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    let kinds = world.job_kinds();
    assert_eq!(kinds.iter().filter(|k| **k == JobKind::Fix).count(), 2);
    let verifies: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Verify)
        .collect();
    assert_eq!(verifies.len(), 3);
    assert!(!verifies[1].brief.contains("Kept open with no quote"));
    assert!(verifies[2].brief.contains("## Kept open with no quote"));
    assert!(verifies[2].brief.contains("## Fix report"));
    let unquoted: Vec<Vec<FindingId>> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter_map(|row| match Event::from_row(&row).unwrap() {
            Event::Verified { unquoted, .. } => Some(unquoted),
            _ => None,
        })
        .collect();
    assert_eq!(unquoted, [vec![], vec![FindingId(1)], vec![]]);
}

/// The fake job runner with something a test makes happen while a job runs:
/// `started` is called with the kind of each job just after it starts, and
/// `wait` before each wait. An error from either is the conductor dying there.
struct Hooked<'a> {
    inner: &'a FakeJobRunner,
    started: &'a dyn Fn(JobKind) -> Result<(), PortError>,
    wait: &'a dyn Fn() -> Result<(), PortError>,
}

impl JobRunner for Hooked<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        self.inner.pick(spec)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.inner.check_command()
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.inner.reads_result(kind)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let handle = self.inner.start(key, spec)?;
        (self.started)(spec.kind)?;
        Ok(handle)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.inner.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.inner.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        (self.wait)()?;
        self.inner.wait(job)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }
}

fn died() -> PortError {
    PortError::Failed {
        port: "job_runner",
        message: "the conductor died here".to_string(),
    }
}

/// A pass by lane-a in which its `kind` job outlasts the lease and lane-b
/// takes the ticket before the job ends.
fn outlasted(world: &World, ticket: TicketId, kind: JobKind) -> Result<Report, ConductorError> {
    let started = |started| {
        if started == kind {
            world.clock.advance(LEASE);
            world.store.claim(ticket, "lane-b", LEASE).unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket)
}

fn claim_lost(result: Result<Report, ConductorError>) -> bool {
    matches!(
        result,
        Err(ConductorError::Store(StoreError::ClaimLost { holder, .. })) if holder == "lane-a"
    )
}

fn one_finding(world: &World) {
    let findings = vec![(
        "The widget drops its fourth item.".to_string(),
        Cause::Implementation,
    )];
    let review = JobOutput::Review {
        findings,
        blocks_main: Vec::new(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
}

#[test]
fn a_step_that_outlasts_its_lease_appends_nothing_once_another_lane_holds_the_ticket() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert!(claim_lost(outlasted(&world, ticket, JobKind::Build)));
    assert_eq!(world.record(ticket), ["claim.done", "questions.done"]);

    // The lane that holds the ticket now carries it to the end, and the
    // record shows one build: its own.
    assert_eq!(world.conductor("lane-b").run(ticket).unwrap(), done());
    let builds = world.record(ticket);
    let builds = builds.iter().filter(|name| *name == "build.done");
    assert_eq!(builds.count(), 1);
}

#[test]
fn a_review_whose_claim_is_lost_leaves_no_findings_behind() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);

    assert!(claim_lost(outlasted(&world, ticket, JobKind::Review)));

    // Neither half of the review was written: no finding the record cannot
    // see, and no `review.done`.
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    assert_eq!(world.record(ticket).last().unwrap(), "wait_ci.done");
}

#[test]
fn a_verify_whose_claim_is_lost_closes_no_finding() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let caught_up = FakeGitHub::snapshot(&sha("c2"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), caught_up).unwrap();

    assert!(claim_lost(outlasted(&world, ticket, JobKind::Verify)));
    assert_eq!(world.store.open_findings(ticket).unwrap().len(), 1);
    assert_eq!(world.record(ticket).last().unwrap(), "wait_ci.done");

    // The holder verifies for itself, and only then does the ticket merge.
    assert_eq!(world.conductor("lane-b").run(ticket).unwrap(), done());
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    let record = world.record(ticket);
    assert_eq!(
        record[record.len() - 5..],
        [
            "verify.done",
            "merge.done",
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done"
        ]
    );
}

#[test]
fn a_pass_that_dies_with_a_job_running_does_not_start_that_job_twice() {
    let dies_after_start = Hooked {
        inner: &FakeJobRunner::new(),
        started: &|_| Err(died()),
        wait: &|| Ok(()),
    };
    let dies_in_wait = Hooked {
        inner: &FakeJobRunner::new(),
        started: &|_| Ok(()),
        wait: &|| Err(died()),
    };
    for (jobs, handle) in [(dies_after_start, None), (dies_in_wait, Some("job-1"))] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let jobs = Hooked {
            inner: &world.jobs,
            ..jobs
        };
        let conductor = Conductor {
            fresh: None,
            jobs: &jobs,
            ..world.conductor("lane-a")
        };
        assert!(matches!(
            conductor.run(ticket),
            Err(ConductorError::Port(_))
        ));

        // The job's row was written before the runner started it, with the
        // handle only when the pass lived long enough to record it.
        let left = world.store.jobs(ticket).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].handle.as_deref(), handle);
        assert_eq!(left[0].state, None);
        assert_eq!(
            world.jobs.find(&left[0].key).unwrap(),
            Some(JobHandle("job-1".to_string()))
        );

        // The next pass waits on that job (the question pass) instead of
        // starting another.
        assert_eq!(world.run(ticket), done());
        assert_eq!(
            world.job_kinds(),
            [
                JobKind::Questions,
                JobKind::Build,
                JobKind::Check,
                JobKind::Review,
                JobKind::Behaviour
            ]
        );
        let jobs = world.store.jobs(ticket).unwrap();
        assert_eq!(jobs.len(), 5);
        assert_eq!(jobs[0].handle.as_deref(), Some("job-1"));
        assert!(
            jobs.iter()
                .all(|job| job.state == Some(JobState::Succeeded))
        );
    }
}

#[test]
fn a_pass_that_dies_after_opening_the_pr_finds_that_pr_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    // An earlier pass opened the PR for the branch and died before it could
    // append `open_pr.done`.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let pr = world.github.open_pr(&open_pr(&worktree, "c1")).unwrap();

    assert_eq!(world.run(ticket), done());
    assert_eq!(world.github.opened().len(), 1);
    let events = world.store.events(ticket).unwrap();
    let opened = events.iter().find(|event| event.name == "open_pr.done");
    assert_eq!(
        opened.unwrap().payload,
        serde_json::json!({ "pr": pr, "node": "publish", "outcome": "done" })
    );

    // Once that PR is no longer open, the branch gets a new one.
    let again = world.github.open_pr(&open_pr(&worktree, "c1")).unwrap();
    assert_ne!(again, pr);
}

#[test]
fn a_pr_merged_or_closed_outside_is_seen_even_at_a_head_that_was_not_pushed() {
    for state in [PrState::Merged, PrState::Closed] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        one_finding(&world);
        // The fix is pushed as c2 while GitHub still shows the PR at c1.
        assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));

        // Someone merges or closes the PR as it stands, at c1.
        let mut snapshot = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
        snapshot.state = state;
        snapshot.checks.clear();
        world.github.set_pr(PrNumber(1), snapshot).unwrap();

        match (state, world.run(ticket).outcome) {
            (PrState::Merged, Outcome::Done) => {
                assert_eq!(world.record(ticket).last().unwrap(), "after_merge.done");
            }
            (PrState::Closed, Outcome::Park(report)) => {
                assert_eq!(report.reason, ParkReason::PrClosed);
            }
            (_, outcome) => panic!("{state:?}: unexpected {outcome:?}"),
        }
    }
}

/// The fake GitHub with a rate limit a test turns on and off: on opening the
/// PR, or on reading it.
struct Limited<'a> {
    inner: &'a FakeGitHub,
    on_open: Cell<bool>,
    on_read: Cell<bool>,
    /// Merges GitHub refuses with a 405 before it lets one through.
    refusals: Cell<u32>,
    /// Reading the runs of the pending checks fails, as on a GitHub error.
    runs_down: Cell<bool>,
    /// Called after each read of the PR: something that lands between the
    /// pass reading the record and placing the ticket.
    after_read: &'a dyn Fn(),
    /// Called as the PR opens: something that lands after the caller built
    /// the request and before GitHub opens the PR.
    before_open: &'a dyn Fn(),
    /// Called as the merge call starts: something that lands during it.
    before_merge: &'a dyn Fn(),
}

const LIMIT_WAIT: Duration = Duration::from_secs(300);

fn limited(on: &Cell<bool>) -> Result<(), PortError> {
    match on.get() {
        true => Err(PortError::RateLimited {
            port: "github",
            wait: LIMIT_WAIT,
            message: "rate limited".to_string(),
            held_by: yard::ports::HeldBy::Port,
        }),
        false => Ok(()),
    }
}

impl GitHub for Limited<'_> {
    fn pending_runs(&self, _repo: &str, _reference: &str) -> Result<Vec<Check>, PortError> {
        match self.runs_down.get() {
            true => Err(PortError::Failed {
                port: "github",
                message: "500 reading the runs".to_string(),
            }),
            false => Ok(Vec::new()),
        }
    }

    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        limited(&self.on_open)?;
        (self.before_open)();
        self.inner.open_pr(request)
    }

    fn find_pr(&self, repo: &str, branch: &str) -> Result<Option<PrNumber>, PortError> {
        self.inner.find_pr(repo, branch)
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        limited(&self.on_read)?;
        let snapshot = self.inner.fetch_pr(repo, pr)?;
        (self.after_read)();
        Ok(snapshot)
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.inner.post_status(repo, commit, status)
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.inner.set_pr_body(repo, pr, body)
    }

    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.inner.set_pr_title(repo, pr, title)
    }

    fn mark_ready(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.inner.mark_ready(repo, pr)
    }

    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        (self.before_merge)();
        if self.refusals.get() > 0 {
            self.refusals.set(self.refusals.get() - 1);
            return Err(PortError::NotMergeable {
                port: "github",
                message: "Base branch was modified".to_string(),
            });
        }
        self.inner.merge(repo, pr, head, squash)
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.inner.post_resolution(repo, issue, marker, body)
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.inner.close_issue(repo, issue, how)
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.inner.close_pr(repo, pr, marker, body)
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        self.inner.rerun_failed(repo, commit)
    }

    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        self.inner.past_reruns(repo, commit)
    }

    fn failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<yard::ports::github::FailedLog>, PortError> {
        self.inner.failed_logs(repo, commit)
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        self.inner.base_ci(repo)
    }
}

/// #172: GitHub's 405 on a merge ends the pass as a wait at the merge step,
/// not an error `yardd` counts toward `pass_failed`; the next pass merges.
#[test]
fn a_refused_merge_ends_the_pass_as_a_wait_and_the_next_pass_merges() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let github = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        refusals: Cell::new(1),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    let conductor = Conductor {
        fresh: None,
        github: &github,
        ..world.conductor("lane-a")
    };

    let report = conductor.run(ticket).unwrap();

    let on = Wait::MergeRefused("Base branch was modified".to_string());
    assert_eq!(
        report.outcome,
        Outcome::Wait {
            step: Step::Merge,
            on
        }
    );
    assert_eq!(world.record(ticket).last().unwrap(), "merge.refused");
    assert_eq!(
        world.store.runs(ticket).unwrap()[0].outcome.as_deref(),
        Some("wait")
    );
    assert_eq!(conductor.run(ticket).unwrap(), done());
}

/// A pass whose GitHub call is rate limited ends as a wait at the step the
/// call blocked, appends nothing for it, and the next pass goes on.
#[test]
fn a_rate_limited_call_ends_the_pass_as_a_wait_and_the_next_pass_goes_on() {
    for (on_open, step, record) in [
        (true, Step::OpenPr, 5),
        // The PR opens; the read after it is limited.
        (false, Step::WaitCi, 6),
    ] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let github = Limited {
            inner: &world.github,
            on_open: Cell::new(on_open),
            on_read: Cell::new(!on_open),
            refusals: Cell::new(0),
            runs_down: Cell::new(false),
            after_read: &|| {},
            before_open: &|| {},
            before_merge: &|| {},
        };
        let conductor = Conductor {
            fresh: None,
            github: &github,
            ..world.conductor("lane-a")
        };

        let report = conductor.run(ticket).unwrap();

        let wait = Wait::RateLimited(LIMIT_WAIT);
        assert_eq!(report.outcome, Outcome::Wait { step, on: wait });
        assert_eq!(
            world.record(ticket).len(),
            record,
            "{:?}",
            world.record(ticket)
        );
        assert_eq!(
            world.store.runs(ticket).unwrap()[0].outcome.as_deref(),
            Some("wait")
        );

        github.on_open.set(false);
        github.on_read.set(false);
        assert_eq!(conductor.run(ticket).unwrap(), done());
    }
}

/// #172: after a 405, a read that says the branch is behind main merges main.
/// When the read is stale and main is in the branch already, the pass tries
/// the merge again instead of parking with `merge_conflict`; and a behind
/// merge is bounded by the refusals, not the two-merge conflict cap.
#[test]
fn a_behind_read_after_a_refusal_neither_parks_on_a_stale_read_nor_on_the_conflict_cap() {
    for capped in [false, true] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let github = Limited {
            inner: &world.github,
            on_open: Cell::new(false),
            on_read: Cell::new(false),
            refusals: Cell::new(1),
            runs_down: Cell::new(false),
            after_read: &|| {},
            before_open: &|| {},
            before_merge: &|| {},
        };
        let conductor = Conductor {
            fresh: None,
            github: &github,
            ..world.conductor("lane-a")
        };
        let first = conductor.run(ticket).unwrap().outcome;
        assert!(
            matches!(
                first,
                Outcome::Wait {
                    step: Step::Merge,
                    ..
                }
            ),
            "{first:?}"
        );
        let mut read = world.github.fetch_pr(REPO, PrNumber(1)).unwrap();
        read.behind = true;
        let head = read.head.clone();
        world.github.set_pr(PrNumber(1), read).unwrap();

        if capped {
            // Two merges of main on the head: the conflict cap is spent.
            for _ in 0..2 {
                let commit = head.clone();
                world.append(ticket, &Event::MainMerged { commit });
            }
            world.git.set_merge_main(MergeMain::Merged(sha("m1")));
            let report = conductor.run(ticket).unwrap();
            assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
            let merges = world.record(ticket);
            let merges = merges.iter().filter(|n| *n == "wait_ci.merged_main");
            assert_eq!(merges.count(), 3);
        } else {
            world.git.set_merge_main(MergeMain::UpToDate);
            assert_eq!(conductor.run(ticket).unwrap(), done());
        }
    }
}

/// #171: a behind read after a refusal judges the checks before it merges
/// main: a failed check is rerun, never merged over when main is in already.
#[test]
fn a_behind_read_after_a_refusal_with_a_failed_check_reruns_and_does_not_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let github = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        refusals: Cell::new(1),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    let conductor = Conductor {
        fresh: None,
        github: &github,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket).unwrap();
    let mut read = world.github.fetch_pr(REPO, PrNumber(1)).unwrap();
    read.behind = true;
    read.checks[0].state = CheckState::Failed;
    let head = read.head.clone();
    world.github.set_pr(PrNumber(1), read).unwrap();
    world.git.set_merge_main(MergeMain::UpToDate);

    let report = conductor.run(ticket).unwrap();
    assert_ne!(report, done());
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert_eq!(world.github.reruns(), [head]);
}

const ISSUE: IssueNumber = IssueNumber(9);

impl World {
    /// A task with GitHub issue #9; `internal` keeps it unpublished.
    fn published(&self, internal: bool) -> TicketId {
        let new = NewTicket {
            github_issue: Some(ISSUE),
            repo: REPO.to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        self.store.new_ticket(&new).unwrap().id
    }

    fn append(&self, ticket: TicketId, event: &Event) {
        let (name, payload) = event.to_row().unwrap();
        self.store.append_event(ticket, &name, &payload).unwrap();
    }

    fn worktree(&self, ticket: TicketId) -> Worktree {
        self.git.worktree(REPO, ticket).unwrap()
    }
}

/// The after-merge part of a record, in order.
fn after_merge(world: &World, ticket: TicketId) -> Vec<String> {
    let record = world.record(ticket);
    let from = record.iter().position(|name| name == "merge.done");
    record[from.map_or(0, |at| at + 1)..].to_vec()
}

const ALL_SUB_STEPS: [&str; 5] = [
    "after_merge.noted",
    "after_merge.issue_closed",
    "after_merge.worktree_removed",
    "after_merge.branch_deleted",
    "after_merge.done",
];

#[test]
fn a_merged_ticket_gets_one_note_without_its_decisions_its_issue_closed_and_its_worktree_removed() {
    use yard::store::DecisionKind::{Owner, Team};

    let world = World::new();
    let ticket = world.published(false);
    let decide = |kind, text, doc, by| {
        world
            .store
            .record_decision(ticket, kind, text, doc, None, by)
            .unwrap()
    };
    decide(
        Owner,
        "Abandoned extensions get a notice that fades after 10 s",
        Some("docs/tui.md"),
        None,
    );
    // Not ratified, so not acted on and not published.
    decide(Team, "Use a modal instead.", None, None);
    decide(Team, "Keep one note per ticket.", None, Some("flywheel"));

    assert_eq!(world.run(ticket), done());

    assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS);
    // The decisions stay in yard: the issue is public (descriptions.md,
    // amendment 2).
    let note = "<!-- yard:resolution t-1 -->\n\nResolved by #1, merged as merge-c1.";
    assert_eq!(world.github.comments(), [(ISSUE, note.to_string())]);
    assert_eq!(
        world.github.closed_issues(),
        [(ISSUE, IssueClose::Completed)]
    );
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);

    // A finished ticket publishes nothing again.
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.github.comments().len(), 1);
}

#[test]
fn a_ticket_closed_without_a_pr_gets_the_note_and_its_worktree_is_removed() {
    let world = World::new();
    let ticket = world.published(false);
    // A lane got as far as its worktree, then the ticket was abandoned.
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
    );
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "duplicate of t-4.".to_string(),
            by: "surveyor".to_string(),
        },
    );

    assert_eq!(world.run(ticket), done());

    assert!(world.jobs.started().is_empty());
    assert!(world.github.opened().is_empty());
    let note = "<!-- yard:resolution t-1 -->\n\nClosed without a merge.";
    assert_eq!(world.github.comments(), [(ISSUE, note.to_string())]);
    assert_eq!(
        world.github.closed_issues(),
        [(ISSUE, IssueClose::NotPlanned)]
    );
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
    // The worktree is saved to its ref before anything is removed.
    assert_eq!(after_merge(&world, ticket)[2], "close.saved");
    assert_eq!(after_merge(&world, ticket)[3..], ALL_SUB_STEPS);
    assert_eq!(
        world.git.closed(ticket),
        Some(CommitSha("saved-t-1".to_string()))
    );
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

#[test]
fn a_ticket_closed_with_no_worktree_in_the_record_still_has_any_worktree_removed() {
    // The claim step made the worktree and the pass died before `claim.done`:
    // the record names nothing, but the worktree is there.
    let world = World::new();
    let ticket = world.published(false);
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "won't do".to_string(),
            by: "surveyor".to_string(),
        },
    );
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.github.comments().len(), 1);
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
    assert_eq!(after_merge(&world, ticket)[1..], ALL_SUB_STEPS);
}

#[test]
fn a_ticket_abandoned_after_a_claim_conflict_has_its_worktree_removed() {
    let world = World::new();
    let ticket = world.published(false);
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/lib.rs".to_string()],
    });
    let parked = world.run(ticket);
    assert!(matches!(parked.outcome, Outcome::Park(_)), "{parked:?}");
    assert!(!world.record(ticket).contains(&"claim.done".to_string()));

    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "duplicate of t-4.".to_string(),
            by: "surveyor".to_string(),
        },
    );
    assert_eq!(world.run(ticket), done());

    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

#[test]
fn a_ticket_asked_to_close_is_closed_while_its_blockers_are_open() {
    let world = World::new();
    let blocker = world.published(false);
    let blocked = world.ticket(TicketKind::Task, &[blocker]);
    world.append(
        blocked,
        &Event::CloseRequested {
            reason: "duplicate of t-4.".to_string(),
            by: "surveyor".to_string(),
        },
    );

    assert_eq!(world.run(blocked), done());

    assert!(world.jobs.started().is_empty());
    assert_eq!(
        after_merge(&world, blocked)[1..],
        [
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done"
        ]
    );
    assert_eq!(
        world.store.ticket(blocked).unwrap().state,
        TicketState::Closed
    );
    assert_eq!(
        world.store.ticket(blocker).unwrap().state,
        TicketState::Open
    );
    // Still one holder: another lane cannot take the ticket mid-close.
    assert!(
        world
            .store
            .claim_for_close(blocked, "lane-b", LEASE)
            .is_err()
    );
}

/// A ticket whose lane pushed and opened PR #1, asked to close with `reason`.
fn asked_to_close_with_an_open_pr(world: &World, reason: &str) -> TicketId {
    asked_to_close(world, reason, true)
}

/// As [`asked_to_close_with_an_open_pr`]; with `recorded` false the PR opened
/// but its `PrOpened` event was lost, as after a crash between the two.
fn asked_to_close(world: &World, reason: &str, recorded: bool) -> TicketId {
    let ticket = world.published(false);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
    );
    world.append(ticket, &Event::Pushed { commit: sha("c1") });
    let pr = world
        .github
        .open_pr(&open_pr(&world.worktree(ticket), "c1"))
        .unwrap();
    if recorded {
        world.append(ticket, &Event::PrOpened { pr });
    }
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: reason.to_string(),
            by: "surveyor".to_string(),
        },
    );
    ticket
}

/// A close request whose PR the record has no number for: the PR is found by
/// its branch, closed, and its branch deleted.
#[test]
fn a_close_request_finds_a_pr_whose_opening_the_record_lost_and_closes_it() {
    let world = World::new();
    let ticket = asked_to_close(&world, "won't do.", false);

    assert_eq!(world.run(ticket), done());

    let body = "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge.";
    assert_eq!(
        world.github.pr_comments(),
        [(PrNumber(1), body.to_string())]
    );
    assert_eq!(
        world.github.fetch_pr(REPO, PrNumber(1)).unwrap().state,
        PrState::Closed
    );
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
    assert_eq!(
        world.github.closed_issues(),
        [(ISSUE, IssueClose::NotPlanned)]
    );
}

/// A merge that lands between the read of the PR and its close wins: the
/// ticket is merged, not closed without a merge.
#[test]
fn a_merge_that_wins_the_race_with_a_close_request_makes_the_ticket_merged() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "duplicate of t-4.");
    world.github.merge_during_next_close();

    assert_eq!(world.run(ticket), done());

    assert!(
        !world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
    let note = "<!-- yard:resolution t-1 -->\n\nResolved by #1, merged as merge-c1.";
    assert_eq!(world.github.comments(), [(ISSUE, note.to_string())]);
    assert_eq!(
        world.github.closed_issues(),
        [(ISSUE, IssueClose::Completed)]
    );
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
}

/// Console posts, settled decisions and a close reason, for a ticket closed
/// with its PR merged or not: none of them reaches the issue or the PR
/// (descriptions.md, amendment 2).
fn decided_and_asked_to_close(world: &World) -> TicketId {
    use yard::store::DecisionKind::{Owner, Role};
    use yard::store::{NewPost, OwnerSaid, PostKind};
    let ticket = asked_to_close_with_an_open_pr(world, "duplicate of t-4.");
    let tick = || world.clock.advance(std::time::Duration::from_millis(5));
    world
        .store
        .record_owner_said(&OwnerSaid {
            ticket: Some(ticket),
            topic: None,
            text: "Drop it",
            recorded_by: "surveyor",
            said_at: world.store.now(),
        })
        .unwrap();
    tick();
    let decide = |kind, text, by| {
        world
            .store
            .record_decision(ticket, kind, text, Some("docs/tui.md"), None, by)
            .unwrap();
    };
    decide(Owner, "Keep the gear", None);
    decide(Role, "Split the widget", Some("flywheel"));
    tick();
    let body = r#"{"topic": "t", "keep_list": false, "title": "Refuse?", "context": [], "options": [{"key": "A", "label": "Refuse", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
    let question = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Question,
            ticket: Some(ticket),
            reply_to: None,
            body: body.into(),
        })
        .unwrap();
    tick();
    world
        .store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question.id),
            body: "A. Reject it".into(),
        })
        .unwrap();
    ticket
}

#[test]
fn a_ticket_closed_without_a_merge_posts_no_decision_post_or_reason_to_github() {
    let world = World::new();
    let ticket = decided_and_asked_to_close(&world);

    assert_eq!(world.run(ticket), done());

    let note = "<!-- yard:resolution t-1 -->\n\nClosed without a merge.";
    assert_eq!(world.github.comments(), [(ISSUE, note.to_string())]);
    let body = "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge.";
    assert_eq!(
        world.github.pr_comments(),
        [(PrNumber(1), body.to_string())]
    );
}

#[test]
fn a_ticket_closed_as_its_pr_merges_posts_no_decision_post_or_reason_to_github() {
    let world = World::new();
    let ticket = decided_and_asked_to_close(&world);
    world.github.merge_during_next_close();

    assert_eq!(world.run(ticket), done());

    let notes = world.github.comments();
    assert_eq!(notes.len(), 1);
    let note = &notes[0].1;
    assert!(
        note.starts_with("<!-- yard:resolution t-1 -->\n\nResolved by #1"),
        "{note}"
    );
    assert_eq!(note.lines().count(), 3, "{note}");
    let posted = notes
        .into_iter()
        .map(|(_, text)| text)
        .chain(world.github.pr_comments().into_iter().map(|(_, text)| text))
        .collect::<Vec<_>>();
    for text in &posted {
        for said in [
            "Drop it",
            "Keep the gear",
            "Split the widget",
            "Reject it",
            "duplicate",
            "D-1-",
            "docs/tui.md",
        ] {
            assert!(!text.contains(said), "{said} in {text}");
        }
    }
}

/// Identities ticket 17: a close of an unmerged ticket stops its job and
/// saves its worktree first. A save that fails removes nothing: the ticket
/// stays open and parks `job_failed` for the closer; an unpark ends the
/// request, and a later close tries the save again.
#[test]
fn a_close_whose_save_fails_parks_for_the_closer_and_an_unpark_ends_the_request() {
    let world = World::new();
    let ticket = world.published(false);
    let worktree = world.worktree(ticket);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: worktree.clone(),
        },
    );
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.git.set_uncommitted(&["src/new.rs"]);
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "split into t-4.".to_string(),
            by: "coordinator".to_string(),
        },
    );
    world.git.fail_next_save();

    let report = world.run(ticket);

    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    let events = world.store.events(ticket).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.name, "parked");
    assert_eq!(last.payload["reason"], "job_failed");
    assert_eq!(last.payload["for"], "coordinator");
    let seen = last.payload["seen"].as_str().unwrap();
    assert!(seen.contains("refs/yard/closed/t-1"), "{seen}");
    assert!(seen.contains("refused by the fake remote"), "{seen}");
    // The job is stopped, with what the worktree held and why.
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
    let stopped = events
        .iter()
        .find(|event| event.name == "job.stopped")
        .unwrap();
    assert_eq!(stopped.payload["job"], job.id.0);
    assert_eq!(stopped.payload["by"], "coordinator");
    assert_eq!(stopped.payload["why"], "ticket closed");
    assert_eq!(
        stopped.payload["uncommitted"],
        serde_json::json!(["src/new.rs"])
    );
    // Nothing is removed or closed: the worktree, the branch and the issue.
    assert!(world.git.removed().is_empty());
    assert!(world.git.deleted_branches().is_empty());
    assert!(world.git.has_worktree(ticket));
    assert!(world.github.closed_issues().is_empty());
    assert_ne!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
    // A parked close is not relaunched as a close request.
    assert!(world.store.close_requested().unwrap().is_empty());

    // An unpark ends the close request: nothing is closed or removed, and a
    // later, separate close asks anew and saves.
    world.append(
        ticket,
        &Event::Unparked {
            by: "flywheel".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        },
    );
    assert!(world.store.close_requested().unwrap().is_empty());
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "split into t-4.".to_string(),
            by: "coordinator".to_string(),
        },
    );
    assert_eq!(world.store.close_requested().unwrap(), [ticket]);
    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.git.closed(ticket),
        Some(CommitSha("saved-t-1".to_string()))
    );
    assert_eq!(world.git.removed(), [worktree]);
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

/// After a close's failed save parks and is unparked, the close is over: the
/// ticket's own steps run again (the stopped job's step included) and the
/// worktree is not removed or saved by a close nobody asked for again.
#[test]
fn an_unpark_after_a_close_whose_save_failed_runs_the_ticket_not_the_close() {
    let world = World::new();
    let ticket = world.published(false);
    let worktree = world.worktree(ticket);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree,
        },
    );
    let run = world.store.start_run(ticket, "test-host").unwrap();
    world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "split into t-4.".to_string(),
            by: "coordinator".to_string(),
        },
    );
    world.git.fail_next_save();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    world.append(
        ticket,
        &Event::Unparked {
            by: "flywheel".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        },
    );

    world.run(ticket);

    let record = world.record(ticket);
    assert!(record.contains(&"build.done".to_string()), "{record:?}");
    assert_eq!(world.git.save_attempts(), 1, "{record:?}");
    assert!(world.git.closed(ticket).is_none());
    // The ticket then merged by its own path, not as a close.
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
}

/// A `close.saved` from an earlier try does not stand for the worktree as it
/// is now: a retry before the worktree is removed saves it again, so what was
/// changed after the first save is in the ref.
#[test]
fn a_retried_close_saves_the_worktree_again_before_removing_it() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "split into t-4.");
    // An earlier try saved, then died before it removed anything.
    world.append(
        ticket,
        &Event::CloseSaved {
            reference: "refs/yard/closed/t-1".to_string(),
            commit: sha("old"),
        },
    );

    assert_eq!(world.run(ticket), done());

    assert_eq!(world.git.save_attempts(), 1);
    assert_eq!(
        world.git.closed(ticket),
        Some(CommitSha("saved-t-1".to_string()))
    );
    let saved = world
        .record(ticket)
        .into_iter()
        .filter(|name| name == "close.saved")
        .count();
    assert_eq!(saved, 2);
}

/// A PR merged outside yardd has its work on main: the close saves nothing,
/// and a save that would fail does not park the ticket.
#[test]
fn a_close_of_a_pr_merged_by_hand_saves_nothing_and_does_not_park_on_a_failed_save() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "duplicate of t-4.");
    let merged = PrSnapshot {
        state: PrState::Merged,
        ..FakeGitHub::snapshot(&sha("c1"), CheckState::Passed)
    };
    world.github.set_pr(PrNumber(1), merged).unwrap();
    world.git.fail_next_save();

    assert_eq!(world.run(ticket), done());

    assert_eq!(world.git.save_attempts(), 0);
    assert_eq!(world.git.closed(ticket), None);
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

/// A close's own stop is recorded before the job is stopped, once: a pass
/// that died between the stop and the record would leave a finished job and
/// nothing to record from, and a retry does not record it twice.
#[test]
fn a_closes_stop_of_a_job_is_recorded_once_with_the_job_still_unfinished() {
    let world = World::new();
    let ticket = world.published(false);
    let worktree = world.worktree(ticket);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree,
        },
    );
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "split into t-4.".to_string(),
            by: "coordinator".to_string(),
        },
    );
    world.jobs.fail_next_stop();

    // The stop of the job fails: the record of it is already there, and the
    // job is still unfinished for the retry.
    assert!(world.conductor("lane-a").run(ticket).is_err());
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
    let stopped = |world: &World| {
        world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "job.stopped")
            .count()
    };
    assert_eq!(stopped(&world), 1);

    assert_eq!(world.run(ticket), done());
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
    assert_eq!(stopped(&world), 1);
    let _ = job;
}

#[test]
fn a_close_request_closes_the_open_pr_without_its_reason_then_deletes_the_branch() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "won't do.");

    assert_eq!(world.run(ticket), done());

    let body = "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge.";
    assert_eq!(
        world.github.pr_comments(),
        [(PrNumber(1), body.to_string())]
    );
    let pr = world.github.fetch_pr(REPO, PrNumber(1)).unwrap();
    assert_eq!(pr.state, PrState::Closed);
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
    let mut want = vec!["close.saved", "after_merge.pr_closed"];
    want.extend(ALL_SUB_STEPS);
    // After claim, push, the PR and the close request.
    assert_eq!(after_merge(&world, ticket)[4..], want);
    assert_eq!(
        world.github.closed_issues(),
        [(ISSUE, IssueClose::NotPlanned)]
    );
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );

    // Finished: nothing is closed, commented or deleted again.
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.github.pr_comments().len(), 1);
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
}

#[test]
fn a_pr_already_closed_without_a_merge_gets_no_comment_and_its_branch_is_deleted() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "split.");
    let closed = PrSnapshot {
        state: PrState::Closed,
        ..FakeGitHub::snapshot(&sha("c1"), CheckState::Passed)
    };
    world.github.set_pr(PrNumber(1), closed).unwrap();

    assert_eq!(world.run(ticket), done());

    assert!(world.github.pr_comments().is_empty());
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
    assert_eq!(
        world.github.closed_issues(),
        [(ISSUE, IssueClose::NotPlanned)]
    );
}

#[test]
fn a_pr_merged_by_hand_makes_a_close_request_a_merged_ticket() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "duplicate of t-4.");
    let merged = PrSnapshot {
        state: PrState::Merged,
        ..FakeGitHub::snapshot(&sha("c1"), CheckState::Passed)
    };
    world.github.set_pr(PrNumber(1), merged).unwrap();

    assert_eq!(world.run(ticket), done());

    assert!(world.github.pr_comments().is_empty());
    assert!(
        !world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    let note = "<!-- yard:resolution t-1 -->\n\nResolved by #1.";
    assert_eq!(world.github.comments(), [(ISSUE, note.to_string())]);
    assert_eq!(
        world.github.closed_issues(),
        [(ISSUE, IssueClose::Completed)]
    );
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
}

#[test]
fn an_internal_ticket_publishes_nothing_and_still_cleans_up() {
    let world = World::new();
    let ticket = world.published(true);
    assert_eq!(world.run(ticket), done());
    assert!(world.github.comments().is_empty());
    assert!(world.github.closed_issues().is_empty());
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
    assert_eq!(
        after_merge(&world, ticket),
        [
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done"
        ]
    );
}

/// A pass that dies between two sub-steps leaves the record at the first; the
/// next pass does only what is left, and posts no second note.
#[test]
fn a_pass_that_dies_between_sub_steps_resumes_at_the_one_not_done() {
    type Fail = fn(&World);
    let cases: [(Fail, usize); 2] = [
        // Dies after the note, closing the issue.
        (|world| world.github.fail_next_close_issue(), 1),
        // Dies after the issue closed, removing the worktree.
        (|world| world.git.fail_next_remove(), 2),
    ];
    for (fail, done_before) in cases {
        let world = World::new();
        let ticket = world.published(false);
        fail(&world);

        let died = world.conductor("lane-a").run(ticket);
        assert!(matches!(died, Err(ConductorError::Port(_))), "{died:?}");
        assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS[..done_before]);

        assert_eq!(world.run(ticket), done());
        assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS);
        assert_eq!(world.github.comments().len(), 1);
        assert_eq!(world.github.closed_issues().len(), 1);
        assert_eq!(world.git.removed().len(), 1);
    }
}

/// The other gaps: a pass that died after its GitHub call or removal but
/// before that sub-step's event, and one that died after the last removal
/// before the ticket closed. Each is set up from the record and the fakes.
#[test]
fn a_pass_that_dies_after_the_work_but_before_its_event_does_not_repeat_it() {
    let marker = "<!-- yard:resolution t-1 -->";
    let merged = |world: &World, ticket| {
        world.append(
            ticket,
            &Event::Claimed {
                holder: "lane-a".to_string(),
                worktree: world.worktree(ticket),
            },
        );
        world.append(
            ticket,
            &Event::Merged {
                pr: PrNumber(1),
                commit: sha("m1"),
            },
        );
    };

    // The note was posted and the pass died before `after_merge.noted`.
    let world = World::new();
    let ticket = world.published(false);
    merged(&world, ticket);
    world
        .github
        .post_resolution(REPO, ISSUE, marker, "Resolved by #1, merged as m1.")
        .unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.github.comments().len(), 1);
    assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS);

    // Every sub-step but the close was recorded: only the ticket closes.
    let world = World::new();
    let ticket = world.published(false);
    merged(&world, ticket);
    world.append(ticket, &Event::ResolutionNoted { issue: ISSUE });
    world.append(ticket, &Event::IssueClosed { issue: ISSUE });
    let path = world.worktree(ticket).path;
    world.append(ticket, &Event::WorktreeRemoved { path });
    assert_eq!(world.run(ticket), done());
    assert!(world.github.comments().is_empty());
    assert!(world.github.closed_issues().is_empty());
    assert!(world.git.removed().is_empty());
    assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS);
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

/// A ticket whose lane got to its worktree and left a build job running,
/// then was asked to close. Returns the ticket and the job's key.
fn abandoned_mid_build(world: &World) -> (TicketId, String) {
    let (ticket, key) = running_build(world);
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "Abandoned.".to_string(),
            by: "surveyor".to_string(),
        },
    );
    (ticket, key)
}

/// A ticket whose lane got to its worktree and left a build job running.
fn running_build(world: &World) -> (TicketId, String) {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
    );
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Build,
        worktree: world.worktree(ticket).path,
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    let handle = world.jobs.start(&job.key, &spec).unwrap();
    world.store.set_job_handle(job.id, &handle.0).unwrap();
    (ticket, job.key)
}

/// `yardd` stopped after the worker started a job and the pass recorded its
/// handle, but before it recorded the job's tools version: the next pass
/// finds the job by its handle and reads the version from its host.
#[test]
fn a_job_with_a_handle_and_no_recorded_tools_version_gets_it_from_its_host() {
    let world = World::new();
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let (ticket, key) = running_build(&world);
    let job = world.store.jobs(ticket).unwrap().remove(0);
    assert_eq!(job.key, key);
    assert_eq!(world.store.job_tools(job.id).unwrap(), None);
    world.jobs.set_tools(
        job.handle.as_deref().expect("the job has a handle"),
        yard::worker::protocol::JobTools {
            version: "0123456789ab-89abcdef".to_string(),
            unpinned: vec!["codex".to_string()],
        },
    );

    world.run(ticket);

    assert_eq!(
        world.store.job_tools(job.id).unwrap(),
        Some((
            "0123456789ab-89abcdef".to_string(),
            vec!["codex".to_string()]
        ))
    );
}

/// A pass that finds its job still running after a restart, started before
/// it, ends the ticket's wait row before it waits on the job: a job that
/// runs is no wait (worker.md section 6b).
#[test]
fn a_pass_that_adopts_a_running_job_ends_the_tickets_wait_row() {
    let world = World::new();
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let (ticket, _) = running_build(&world);
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let waiting = yard::store::Waiting::new(yard::store::Reason::Tick).holding(true);
    assert!(world.store.wait_set(ticket, &waiting).unwrap());
    let open_while_it_runs = Cell::new(true);
    let started = |_: JobKind| Ok(());
    let wait = || {
        open_while_it_runs.set(world.store.open_wait(ticket).unwrap().is_some());
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };

    world.conductor_over("lane-a", &jobs).run(ticket).unwrap();

    assert!(!open_while_it_runs.get(), "the row ended before the wait");
}

#[test]
fn a_close_stops_the_tickets_running_job_and_records_it_ended_before_removing_the_worktree() {
    let world = World::new();
    let (ticket, key) = abandoned_mid_build(&world);

    assert_eq!(world.run(ticket), done());

    assert_eq!(world.jobs.stopped(), [key]);
    let jobs = world.store.jobs(ticket).unwrap();
    assert_eq!(jobs[0].state, Some(JobState::Failed));
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
}

#[test]
fn a_close_keeps_the_usage_of_the_job_it_stops() {
    let world = World::new();
    let (ticket, _) = abandoned_mid_build(&world);
    let usage = yard::ports::job_runner::Usage {
        input_tokens: Some(144),
        output_tokens: Some(51_142),
        cache_read_tokens: Some(9_050_561),
        cache_write_tokens: Some(173_988),
        cost_usd: Some(4.23),
        cost_estimated: Some(false),
        ..Default::default()
    };
    world.jobs.use_usage(usage.clone());

    assert_eq!(world.run(ticket), done());

    let job = world.store.jobs(ticket).unwrap().remove(0);
    assert_eq!(job.state, Some(JobState::Failed));
    assert_eq!(job.usage, usage);
    assert_eq!(job.tokens, Some(100));
}

#[test]
fn a_job_that_cannot_be_stopped_leaves_the_worktree_in_place() {
    let world = World::new();
    let (ticket, _) = abandoned_mid_build(&world);
    world.jobs.fail_next_stop();

    let error = world.conductor("lane-a").run(ticket).unwrap_err();

    assert!(error.to_string().contains("still runs"), "{error}");
    assert!(world.git.removed().is_empty());
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.git.removed().len(), 1);
}

/// Run a ticket whose PR opens with `ci` failing, through the rerun, and set
/// `ci` to `after` on its PR.
fn rerun_then(world: &World, ticket: TicketId, pr: i64, commit: &str, after: CheckState) {
    world.github.open_with(CheckState::Failed);
    let report = world.run(ticket);
    assert_eq!(
        report.outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::Rerun
        }
    );
    assert_eq!(world.record(ticket).last().unwrap(), "wait_ci.rerun");
    let snapshot = FakeGitHub::snapshot(&sha(commit), after);
    world.github.set_pr(PrNumber(pr), snapshot).unwrap();
}

/// yardd's alerts to the owner, oldest first.
fn owner_alerts(world: &World) -> Vec<String> {
    world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: Some(yard::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd")
        .map(|post| post.body)
        .collect()
}

#[test]
fn a_failed_check_is_rerun_once_and_a_second_failure_parks_with_its_name() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Failed);
    world.run(ticket);
    // The fake puts the rerun check back to pending.
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);

    // The rerun's own attempt fails.
    let snapshot = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    for _ in 0..2 {
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::WaitCi);
        assert_eq!(report.reason, ParkReason::CiFailed);
        assert_eq!(report.seen, "failed checks after a rerun: ci");
    }
    assert_eq!(world.github.reruns(), [sha("c1")]);
    // The park goes to the role that takes it, and to nobody else: the
    // owner gets no card, no entry under Needs you and no notification.
    let taker = world.store.park_taker("ci_failed", ticket).unwrap();
    assert_ne!(taker, "owner");
    let parks = world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: &taker,
            after: 0,
            kind: Some(yard::store::PostKind::Park),
            open_questions: false,
        })
        .unwrap();
    assert!(
        parks
            .iter()
            .any(|post| post.sender == "yardd" && post.ticket == Some(ticket)),
        "{parks:?}"
    );
    assert_eq!(owner_posts(&world), Vec::<String>::new());
    let reruns = world.record(ticket);
    // Main was in the branch already, so the rerun came with no merge.
    assert!(!reruns.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    assert_eq!(
        reruns
            .iter()
            .filter(|name| *name == "wait_ci.rerun")
            .count(),
        1
    );
}

/// Every post addressed to the owner, of any kind and from anyone.
fn owner_posts(world: &World) -> Vec<String> {
    world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .map(|post| post.body)
        .collect()
}

/// The clearing lines `yardd` closed the owner's alerts with: each closes
/// the alert's topic (console-api.md Amendment 15).
fn owner_notes(world: &World) -> Vec<String> {
    world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: Some(yard::store::PostKind::Closed),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd")
        .map(|post| post.body)
        .collect()
}

/// A conductor whose repo requires `required` and waits `waits`.
fn conductor_with<'a>(
    world: &'a World,
    github: &'a dyn yard::ports::github::GitHub,
    required: &[&str],
) -> Conductor<'a> {
    let mut conductor = world.conductor("lane-a");
    conductor.github = github;
    conductor.config.required_checks = required.iter().map(|name| name.to_string()).collect();
    conductor
}

#[test]
fn an_optional_check_red_after_its_rerun_leaves_the_owner_no_alert() {
    use yard::ports::github::{Check, RunAttempt};

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    conductor_with(&world, &world.github, &["ci"])
        .run(ticket)
        .unwrap();
    // `ci` is green; `lint` is not required, and red again after its rerun.
    let mut snapshot = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Passed, 1);
    snapshot.checks.push(Check {
        name: "lint".to_string(),
        state: CheckState::Failed,
        run: Some(RunAttempt { run: 7, attempt: 2 }),
        queued: false,
        platform: None,
        conclusion: CheckState::Failed.conclusion(),
    });
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    world.append(
        ticket,
        &Event::RerunRequested {
            commit: sha("c1"),
            tests: Vec::new(),
            runs: vec![RunAttempt { run: 7, attempt: 2 }],
        },
    );
    let Outcome::Park(report) = conductor_with(&world, &world.github, &["ci"])
        .run(ticket)
        .unwrap()
        .outcome
    else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
}

#[test]
fn a_ticket_waiting_an_hour_on_checks_alerts_the_owner_once_and_a_note_clears_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    world.clock.advance(Duration::from_secs(59 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());

    world.clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(world.run(ticket).outcome, pending);
    let alerts = owner_alerts(&world);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains("CI has been queued for 1 hour on Add the widget"),
        "{alerts:?}"
    );
    assert_eq!(owner_notes(&world), Vec::<String>::new());

    // The job starts: checks pass, and the condition clears with one note.
    world
        .github
        .set_pr(
            PrNumber(1),
            FakeGitHub::snapshot_at(&sha("c1"), CheckState::Passed, 1),
        )
        .unwrap();
    world.run(ticket);
    let notes = owner_notes(&world);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].contains("no longer waiting on the queued CI"),
        "{notes:?}"
    );
    world.run(ticket);
    assert_eq!(owner_notes(&world).len(), 1);
}

#[test]
fn a_required_check_red_after_its_rerun_parks_and_still_leaves_the_owner_no_alert() {
    use yard::ports::github::{Check, RunAttempt};

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    conductor_with(&world, &world.github, &["ci"])
        .run(ticket)
        .unwrap();
    // `ci` is required and red on its first attempt: a rerun is still to come.
    // `lint` is not required and is no Actions job: nothing can rerun it, and
    // it parks the ticket.
    let mut snapshot = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Failed, 1);
    snapshot.checks.push(Check {
        name: "lint".to_string(),
        state: CheckState::Failed,
        run: None,
        queued: false,
        platform: None,
        conclusion: CheckState::Failed.conclusion(),
    });
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    let Outcome::Park(report) = conductor_with(&world, &world.github, &["ci"])
        .run(ticket)
        .unwrap()
        .outcome
    else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    // Once `ci` was rerun and is red again, the park is its role's alone.
    world.append(
        ticket,
        &Event::RerunRequested {
            commit: sha("c1"),
            tests: Vec::new(),
            runs: vec![RunAttempt { run: 1, attempt: 2 }],
        },
    );
    let mut snapshot = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    snapshot.checks.push(Check {
        name: "lint".to_string(),
        state: CheckState::Failed,
        run: None,
        queued: false,
        platform: None,
        conclusion: CheckState::Failed.conclusion(),
    });
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    conductor_with(&world, &world.github, &["ci"])
        .run(ticket)
        .unwrap();
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
}

#[test]
fn a_check_running_for_an_hour_is_not_a_queued_job_and_alerts_no_one() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    // The job started: pending, but not queued.
    let mut snapshot = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    snapshot.checks[0].queued = false;
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    world.clock.advance(Duration::from_secs(90 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
}

#[test]
fn a_job_first_seen_queued_an_hour_after_the_push_alerts_once_it_has_stayed_queued() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    // The job runs for 90 minutes: no queue, no alert.
    let mut running = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.github.set_pr(PrNumber(1), running).unwrap();
    world.clock.advance(Duration::from_secs(90 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    // It is queued again (a rerun): this pass is the first sighting, 90
    // minutes after the push, and does not alert.
    world
        .github
        .set_pr(
            PrNumber(1),
            FakeGitHub::snapshot_at(&sha("c1"), CheckState::Pending, 1),
        )
        .unwrap();
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(59 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    // An hour after the sighting it alerts, once.
    world.clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(world.run(ticket).outcome, pending);
    let alerts = owner_alerts(&world);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains("CI has been queued for 1 hour on Add the widget"),
        "{alerts:?}"
    );
}

/// A required check's queue time is the ticket's own: a ticket whose job is
/// first seen queued while another ticket of the repo holds the condition
/// neither holds it nor alerts until its own clock has run.
#[test]
fn a_second_tickets_queue_clock_starts_at_its_own_first_sighting() {
    let world = World::new();
    let a = world.ticket(TicketKind::Task, &[]);
    let b = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(a);
    world.clock.advance(Duration::from_secs(61 * 60));
    world.run(a);
    assert_eq!(owner_alerts(&world).len(), 1);

    // B's first pass: its job is queued now, while A holds the condition.
    world.run(b);
    world.clock.advance(Duration::from_secs(30 * 60));
    world.run(b);
    // A's job starts, so A lets go. B was no holder, so the condition closes
    // with its note.
    let mut running = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.github.set_pr(PrNumber(1), running).unwrap();
    world.run(a);
    assert_eq!(owner_notes(&world).len(), 1, "{:?}", owner_notes(&world));
    assert_eq!(owner_alerts(&world).len(), 1);

    // B's own hour runs from its first sighting: 59 minutes, then 61.
    world.clock.advance(Duration::from_secs(29 * 60));
    world.run(b);
    assert_eq!(owner_alerts(&world).len(), 1);
    world.clock.advance(Duration::from_secs(2 * 60));
    world.run(b);
    let alerts = owner_alerts(&world);
    assert_eq!(alerts.len(), 2, "{alerts:?}");
    assert!(
        alerts[1].contains("CI has been queued for 1 hour on Add the widget"),
        "{alerts:?}"
    );
}

#[test]
fn a_new_head_starts_the_queue_clock_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    world.clock.advance(Duration::from_secs(59 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());

    // The lane's head moves: its job is queued, and its first sighting is
    // this pass, not the earlier head's.
    world.git.set_head(sha("c2"));
    world.append(ticket, &Event::WorktreeMoved { commit: sha("c2") });
    // GitHub still shows the old head until it catches up with the push.
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { .. }),
            ..
        }
    ));
    world
        .github
        .set_pr(
            PrNumber(1),
            FakeGitHub::snapshot_at(&sha("c2"), CheckState::Pending, 1),
        )
        .unwrap();
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    world.clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(59 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world).len(), 1);
}

/// parks.md P2: the queue clock times a wait. A step of the ticket's own
/// after the sighting (here a rerun of the same head) ends the stretch even
/// when no pass saw the check leave the queue; a check queued after it is a
/// new wait, timed from its own first sighting, not from the earlier one.
#[test]
fn a_step_after_a_queue_sighting_starts_the_queue_clock_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    world.clock.advance(Duration::from_secs(61 * 60));
    world.append(
        ticket,
        &Event::RerunRequested {
            commit: sha("c1"),
            tests: Vec::new(),
            runs: Vec::new(),
        },
    );
    world.run(ticket);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(59 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(2 * 60));
    world.run(ticket);
    let alerts = owner_alerts(&world);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains("CI has been queued for 1 hour on Add the widget"),
        "{alerts:?}"
    );
}

/// parks.md P2: a record that is no step (a tier set) does not postpone the
/// head's checks alert: set at minute 59, it leaves the clock at the push.
#[test]
fn a_tier_set_during_the_checks_wait_does_not_postpone_its_alert() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    let mut running = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.run(ticket);
    world.github.set_pr(PrNumber(1), running).unwrap();
    world.clock.advance(Duration::from_secs(59 * 60));
    world.run(ticket);
    assert!(world.store.open_conditions().unwrap().is_empty());
    world
        .store
        .append_event(ticket, "tier.set", &serde_json::json!({"tier": "high"}))
        .unwrap();
    world.clock.advance(Duration::from_secs(2 * 60));
    world.run(ticket);
    let open = world.store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, format!("ci:{REPO}"));
}

/// parks.md P2: the one `ci:<repo>` alert names the stuck runs, so a read of
/// them that fails is tried again next pass, and the alert is posted once,
/// with them, when it works.
#[test]
fn a_failed_read_of_the_stuck_runs_delays_the_ci_alert_instead_of_posting_it_bare() {
    use yard::store::PostKind::Alert;

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    let limited = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        refusals: Cell::new(0),
        runs_down: Cell::new(true),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    world.clock.advance(Duration::from_secs(61 * 60));
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    assert_eq!(world.store.open_conditions().unwrap().len(), 2);
    assert_eq!(
        yardd_posts(&world, "switchyard", Alert),
        Vec::<String>::new()
    );
    limited.runs_down.set(false);
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    let alerts = yardd_posts(&world, "switchyard", Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("still to finish: ci"), "{alerts:?}");
}

/// The hold is the head's: a ticket that pushed a new head lets it go even
/// while GitHub still reports the old one and the pass reads no checks.
#[test]
fn a_push_releases_the_queued_hold_while_github_still_reports_the_old_head() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    world.clock.advance(Duration::from_secs(61 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world).len(), 1);
    assert_eq!(owner_notes(&world), Vec::<String>::new());

    // The lane pushes head B; GitHub still reports A (StaleHead).
    world.git.set_head(sha("c2"));
    world.append(ticket, &Event::WorktreeMoved { commit: sha("c2") });
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { .. }),
            ..
        }
    ));
    let notes = owner_notes(&world);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].contains("no longer waiting on the queued CI"),
        "{notes:?}"
    );
    // No check was read on the new head: the note does not say CI started.
    assert!(!notes[0].contains("started"), "{notes:?}");
    // A second stale pass writes no second note.
    world.run(ticket);
    assert_eq!(owner_notes(&world).len(), 1);
}

#[test]
fn an_unread_pass_keeps_the_queued_condition_open_so_it_alerts_and_clears_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    world.clock.advance(Duration::from_secs(61 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world).len(), 1);

    // A pass GitHub rate limits shows nothing of the checks.
    let limited = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    assert_eq!(owner_notes(&world), Vec::<String>::new());

    // The same pending read after it is the same condition: no second alert.
    world.run(ticket);
    assert_eq!(owner_alerts(&world).len(), 1);
    assert_eq!(owner_notes(&world), Vec::<String>::new());
}

#[test]
fn an_outage_alerts_the_owner_after_the_window_not_before_and_a_note_clears_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    let limited = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    let down = || {
        conductor_with(&world, &limited, &[])
            .run(ticket)
            .unwrap()
            .outcome
    };
    assert!(matches!(
        down(),
        Outcome::Wait {
            on: Wait::RateLimited(_),
            ..
        }
    ));
    world.clock.advance(Duration::from_secs(29 * 60));
    down();
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(2 * 60));
    down();
    down();
    assert_eq!(owner_alerts(&world).len(), 1);

    // GitHub answers again: the condition closes, with one note.
    world.run(ticket);
    let notes = owner_notes(&world);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("GitHub answers again for"), "{notes:?}");
}

#[test]
fn an_outage_that_clears_inside_the_window_never_reaches_the_owner() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    let limited = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    world.clock.advance(Duration::from_secs(10 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    assert_eq!(owner_notes(&world), Vec::<String>::new());
}

/// `yardd`'s posts of `kind` to `to`, oldest first.
fn yardd_posts(world: &World, to: &str, kind: yard::store::PostKind) -> Vec<String> {
    world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: to,
            after: 0,
            kind: Some(kind),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd" && post.addressee == to)
        .map(|post| post.body)
        .collect()
}

/// Every post `yardd` wrote to a role or the owner about a wait condition.
fn condition_posts(world: &World) -> Vec<String> {
    use yard::store::PostKind::{Alert, Closed, Note};
    ["switchyard", "flywheel", "owner"]
        .into_iter()
        .flat_map(|to| [Alert, Note, Closed].map(|kind| yardd_posts(world, to, kind)))
        .flatten()
        .filter(|body| body.starts_with("Wait "))
        .collect()
}

/// parks.md P2: twenty tickets waiting on a GitHub outage for an hour give
/// one `github` alert (switchyard's, flywheel's as well) and the owner's
/// `github:<repo>` alert, and park none; the outage's end gives one note.
#[test]
fn twenty_tickets_on_an_hour_long_outage_give_one_alert_no_park_and_one_note() {
    use yard::store::PostKind::{Alert, Closed};

    let world = World::new();
    world.github.open_with(CheckState::Pending);
    let tickets: Vec<TicketId> = (0..20)
        .map(|_| world.ticket(TicketKind::Task, &[]))
        .collect();
    for ticket in &tickets {
        world.run(*ticket);
    }
    let limited = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    for _ in 0..4 {
        for ticket in &tickets {
            let outcome = conductor_with(&world, &limited, &[])
                .run(*ticket)
                .unwrap()
                .outcome;
            assert!(
                matches!(
                    outcome,
                    Outcome::Wait {
                        on: Wait::RateLimited(_),
                        ..
                    }
                ),
                "{outcome:?}"
            );
        }
        world.clock.advance(Duration::from_secs(20 * 60));
    }
    for ticket in &tickets {
        assert!(!world.record(*ticket).contains(&"parked".to_string()));
    }
    let to = |role: &str, kind| yardd_posts(&world, role, kind);
    let alerts = to("switchyard", Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].starts_with("Wait github: "), "{alerts:?}");
    assert!(alerts[0].contains("20 tickets"), "{alerts:?}");
    assert_eq!(to("flywheel", Alert), alerts);
    let owner = to("owner", Alert);
    assert_eq!(owner.len(), 1, "{owner:?}");
    assert!(
        owner[0].starts_with(&format!("GitHub has not answered for {REPO} for ")),
        "{owner:?}"
    );
    let open = world.store.open_conditions().unwrap();
    let github = open.iter().find(|open| open.name == "github").unwrap();
    assert_eq!(github.tickets.len(), 20);

    // GitHub answers again. Checks still run, short of the CI limit.
    for ticket in &tickets {
        let mut conductor = world.conductor("lane-a");
        conductor.config.waits.ci_minutes = 24 * 60;
        conductor.run(*ticket).unwrap();
    }
    for role in ["switchyard", "flywheel", "owner"] {
        let notes = to(role, Closed);
        assert_eq!(notes.len(), 1, "{role}: {notes:?}");
        let cleared = match role {
            "owner" => "GitHub answers again for",
            _ => "GitHub outage",
        };
        assert!(notes[0].contains(cleared), "{notes:?}");
        assert_eq!(to(role, Alert).len(), 1, "{role}");
    }
    assert!(world.store.open_conditions().unwrap().is_empty());
}

/// parks.md section 1: a pass that waited on an outage and gets past it closes
/// the outage; the tickets still in backoff do not hold it open and delay its
/// clearing note.
#[test]
fn one_ticket_getting_past_an_outage_clears_it_for_the_others() {
    use yard::store::PostKind::Closed;

    let world = World::new();
    world.github.open_with(CheckState::Pending);
    let tickets: Vec<TicketId> = (0..2)
        .map(|_| world.ticket(TicketKind::Task, &[]))
        .collect();
    for ticket in &tickets {
        world.run(*ticket);
    }
    let limited = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    for ticket in &tickets {
        conductor_with(&world, &limited, &[]).run(*ticket).unwrap();
    }
    world.clock.advance(Duration::from_secs(40 * 60));
    conductor_with(&world, &limited, &[])
        .run(tickets[0])
        .unwrap();
    assert_eq!(world.store.open_conditions().unwrap().len(), 2);
    // GitHub answers one ticket's pass; the other has not run again.
    let mut conductor = world.conductor("lane-a");
    conductor.config.waits.ci_minutes = 24 * 60;
    conductor.run(tickets[0]).unwrap();
    assert!(world.store.open_conditions().unwrap().is_empty());
    for role in ["switchyard", "flywheel", "owner"] {
        assert_eq!(yardd_posts(&world, role, Closed).len(), 1, "{role}");
    }
}

/// parks.md P2: an outage of ten minutes, inside `alert_after_minutes`,
/// writes no post to anyone, neither alert nor note.
#[test]
fn an_outage_of_ten_minutes_posts_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    let limited = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    world.clock.advance(Duration::from_secs(5 * 60));
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    world.clock.advance(Duration::from_secs(5 * 60));
    world.run(ticket);
    assert_eq!(condition_posts(&world), Vec::<String>::new());
    assert!(world.store.open_conditions().unwrap().is_empty());
}

/// parks.md P2: a ticket that has waited 61 minutes on one head's checks
/// opens `ci:<repo>`, alerting switchyard as it opens with the runs still to
/// finish; at 59 minutes nothing is open. The checks passing closes it with
/// one note.
#[test]
fn a_ticket_waiting_61_minutes_on_its_heads_checks_opens_ci_repo_with_its_alert() {
    use yard::store::PostKind::{Alert, Closed};

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    // The job runs: pending, not queued, so no queued-job alert either way.
    let mut running = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.github.set_pr(PrNumber(1), running).unwrap();
    world.clock.advance(Duration::from_secs(59 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert!(world.store.open_conditions().unwrap().is_empty());
    assert_eq!(condition_posts(&world), Vec::<String>::new());

    world.clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(world.run(ticket).outcome, pending);
    let open = world.store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, format!("ci:{REPO}"));
    assert_eq!(open[0].role, "switchyard");
    assert_eq!(open[0].tickets, [ticket]);
    let alerts = yardd_posts(&world, "switchyard", Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("61 minutes"), "{alerts:?}");
    // The snapshot's pending check has no run, as on the live adapter: the
    // run and platform come from the extra read.
    assert!(
        alerts[0].contains("ci (run 1 on ubuntu-latest)"),
        "{alerts:?}"
    );
    assert_eq!(owner_alerts(&world), Vec::<String>::new());

    world
        .github
        .set_pr(
            PrNumber(1),
            FakeGitHub::snapshot_at(&sha("c1"), CheckState::Passed, 1),
        )
        .unwrap();
    world.run(ticket);
    let notes = yardd_posts(&world, "switchyard", Closed);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("CI wait"), "{notes:?}");
    assert!(world.store.open_conditions().unwrap().is_empty());
}

#[test]
fn a_rerun_not_yet_possible_waits_and_one_refused_parks_and_neither_is_recorded() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Failed);
    world.github.answer_next_rerun(Rerun::NotYet);
    assert_eq!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::FailedRunNotDone,
        }
    );

    world.github.answer_next_rerun(Rerun::Refused(
        "403: Must have admin rights to Repository.".to_string(),
    ));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::WaitCi);
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(
        report.seen,
        "CI failed on ci; rerun refused: 403: Must have admin rights to Repository."
    );
    // Not retried: the park is the pass's end, and only one rerun was asked.
    assert!(world.github.reruns().is_empty());
    // A refused rerun parks `ci_failed` like any red check: the park goes to
    // the role that takes it, not to the owner.
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    assert!(
        !world
            .record(ticket)
            .iter()
            .any(|name| name == "wait_ci.rerun")
    );
}

/// A pass that stops writing a `ci_failed` park leaves none, and the pass
/// after a restart writes it, with no alert to the owner either time.
#[test]
fn a_pass_that_stops_writing_a_ci_failed_park_leaves_none_and_the_next_writes_it_with_no_alert() {
    let dir = passes_dir("crash");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let world = World {
        passes: dir,
        store: Store::open(&path, clock.clone()).unwrap(),
        clock,
        github: FakeGitHub::new(),
        jobs: FakeJobRunner::new(),
        git: FakeGit::new(),
    };
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Failed);
    world
        .github
        .answer_next_rerun(Rerun::Refused("403: no rerun here".to_string()));
    // The process stops as the park is written.
    let other = rusqlite::Connection::open(&path).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER stop BEFORE INSERT ON events WHEN NEW.name = 'parked'
             BEGIN SELECT RAISE(ABORT, 'stopped'); END;",
        )
        .unwrap();
    let error = world.conductor("lane-a").run(ticket).unwrap_err();
    assert!(error.to_string().contains("stopped"), "{error}");
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    assert_eq!(owner_alerts(&world), Vec::<String>::new());

    // Restarted, the pass parks again; the owner hears nothing of it.
    other.execute_batch("DROP TRIGGER stop;").unwrap();
    world
        .github
        .answer_next_rerun(Rerun::Refused("403: no rerun here".to_string()));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
}

/// An unpark with a ruling on a `ci_failed` park sends a fix, not a rerun:
/// its brief carries the failed job's log and the ruling, and it gets no
/// finding.
#[test]
fn a_ruling_on_a_ci_failed_park_sends_a_fix_with_the_ci_log() {
    use yard::store::DecisionKind;

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Failed);
    world
        .github
        .answer_next_rerun(Rerun::Refused("403: no rerun here".to_string()));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    world.github.add_failed_log(
        &sha("c1"),
        "test (ubuntu)",
        "warming up\nerror[E0308]: mismatched types",
    );

    let ruling = "Make `count` a u32: the parser hands it one.";
    world
        .store
        .record_decision(
            ticket,
            DecisionKind::Role,
            ruling,
            None,
            Some("flywheel"),
            None,
        )
        .unwrap();
    world.append(
        ticket,
        &Event::Unparked {
            by: "flywheel".to_string(),
            ruling: Some("D-1-1".to_string()),
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        },
    );
    world.run(ticket);
    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("## CI failed"), "{brief}");
    assert!(brief.contains("### test (ubuntu)"), "{brief}");
    assert!(brief.contains("error[E0308]: mismatched types"), "{brief}");
    assert!(brief.contains(&format!("- D-1-1: {ruling}")), "{brief}");
    assert!(fixes[0].findings.is_empty());
    assert!(world.record(ticket).contains(&"fix.done".to_string()));
    assert!(world.github.reruns().is_empty());
}

/// A ticket whose PR at `c1` waits on a pending `ci`, then shows it failed,
/// with main moved to `m1` since the branch was made.
fn ci_failed_after_main_moved(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    let failed = FakeGitHub::snapshot(&sha("c1"), CheckState::Failed);
    world.github.set_pr(PrNumber(1), failed).unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    ticket
}

/// The names in `record` from the merge before a rerun on, `count` of them.
fn from_ci_merge(record: &[String], count: usize) -> Vec<String> {
    let at = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun");
    record[at.expect("a merge before a rerun")..][..count].to_vec()
}

#[test]
fn a_ci_failure_after_main_moved_merges_main_and_a_failing_merged_tree_goes_to_the_build() {
    let world = World::new();
    // The build's check passes; the merged tree's fails on a test the base
    // passes, as a new enum variant meeting a new exhaustive match would.
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    let output = local_failure(&[], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let ticket = ci_failed_after_main_moved(&world);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let record = world.record(ticket);
    assert_eq!(
        from_ci_merge(&record, 5),
        [
            "wait_ci.merged_main_before_rerun",
            "check.failed",
            "check.repaired",
            "check.done",
            "push.done"
        ]
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    assert_eq!(builds[1].brief, builds[0].brief);
    assert!(builds[1].repair.is_some());
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    assert!(world.github.reruns().is_empty());
    assert!(record.contains(&"merge.done".to_string()));
}

#[test]
fn a_ci_failure_after_main_moved_pushes_a_merged_tree_that_passes_and_asks_no_rerun() {
    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);

    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        from_ci_merge(&world.record(ticket), 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    assert!(world.github.reruns().is_empty());
    assert!(!world.record(ticket).contains(&"wait_ci.rerun".to_string()));

    // CI runs on the merge, and a failure there, with main in the branch,
    // asks for a rerun of the merge.
    let failed = FakeGitHub::snapshot(&sha("m1"), CheckState::Failed);
    world.github.set_pr(PrNumber(1), failed).unwrap();
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(world.github.reruns(), [sha("m1")]);
}

#[test]
fn a_failed_check_that_is_not_an_actions_job_merges_main_that_moved_before_parking() {
    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);
    let mut failed = FakeGitHub::snapshot(&sha("c1"), CheckState::Failed);
    failed.checks[0].run = None;
    world.github.set_pr(PrNumber(1), failed).unwrap();

    let report = world.run(ticket);

    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(
        from_ci_merge(&world.record(ticket), 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);

    // With main in the branch, the same failure on the merge parks.
    let mut failed = FakeGitHub::snapshot(&sha("m1"), CheckState::Failed);
    failed.checks[0].run = None;
    world.github.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(
        report.seen,
        "failed checks that are not GitHub Actions jobs and cannot be rerun: ci"
    );
    assert!(world.github.reruns().is_empty());
}

#[test]
fn a_failure_after_a_rerun_merges_main_that_moved_meanwhile_instead_of_parking() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Failed);
    let snapshot = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    let report = world.run(ticket);

    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(
        from_ci_merge(&world.record(ticket), 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    assert_eq!(world.github.reruns(), [sha("c1")]);
}

/// A conflict merging main in `src/widget.rs` against main commit `main<n>`.
fn conflict_against(world: &World, n: u32) {
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha(&format!("main{n}")),
        paths: vec!["src/widget.rs".to_string()],
    });
}

/// How many times `name` is in the ticket's record.
fn times(world: &World, ticket: TicketId, name: &str) -> usize {
    world
        .record(ticket)
        .iter()
        .filter(|seen| *seen == name)
        .count()
}

/// CI ran, so GitHub saw no conflict; main moved again and conflicts. The
/// merge is left in progress for the merge repair, as at the CI wait, each
/// time it conflicts before a rerun.
#[test]
fn a_conflict_merging_main_after_a_ci_failure_is_repaired_every_time() {
    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);
    for n in 1..=3 {
        conflict_against(&world, n);
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        assert_eq!(times(&world, ticket, "merge.repaired"), n as usize);
        assert!(!world.git.merging());
        // CI fails on the repaired merge, and main moves on again.
        let head = world.git.current_head(&world.worktree(ticket)).unwrap();
        assert_eq!(world.git.pushed().last(), Some(&head));
        let failed = FakeGitHub::snapshot(&head, CheckState::Failed);
        world.github.set_pr(PrNumber(1), failed).unwrap();
    }
    assert_eq!(times(&world, ticket, "merge.repair_started"), 3);
    assert_eq!(times(&world, ticket, "parked"), 0);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 3);
    assert!(world.github.reruns().is_empty());
    // The third repair is reported to a role: the news first, the title last
    // and whole (console-api.md, "First line").
    let reports: Vec<_> = world
        .store
        .posts_after(0)
        .unwrap()
        .into_iter()
        .filter(|post| post.kind == PostKind::Report && post.ticket == Some(ticket))
        .collect();
    let [report] = &reports[..] else {
        panic!("one report: {reports:?}");
    };
    let title = world.store.ticket(ticket).unwrap().title;
    assert_eq!(
        report.body.lines().next(),
        Some(format!("{ticket} has had 3 conflicts with main repaired").as_str())
    );
    assert!(
        report.body.ends_with(&format!("\n\nTicket: {title}")),
        "{}",
        report.body
    );
}

#[test]
fn a_commit_by_hand_while_ci_is_failed_is_moved_not_taken_for_the_merge_and_gets_no_repair() {
    let world = World::new();
    let output = local_failure(&[], &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let ticket = ci_failed_after_main_moved(&world);
    // Main is in the branch already; someone commits in the worktree.
    world.git.set_merge_main(MergeMain::UpToDate);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.git.commit(&worktree, "by hand").unwrap();

    let Outcome::Park(report) = drive(&world, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    assert!(record.contains(&"worktree.moved".to_string()), "{record:?}");
    assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    // The failure is recorded for a ruling to repair (t-711), and the ticket
    // parks on it with no repair job.
    assert!(
        record.ends_with(&["check.failed".to_string(), "parked".to_string()]),
        "{record:?}"
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(world.github.reruns().is_empty());
}

#[test]
fn a_merge_of_main_a_pass_died_before_recording_is_recorded_before_green_ci_is_trusted() {
    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);
    // The pass merged main and died before recording it; the failed check
    // then turned green on the old head.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.git.merge_main(&worktree).unwrap();
    let green = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();

    world.run(ticket);

    let record = world.record(ticket);
    let merged = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun")
        .expect("the merge is recorded");
    assert!(!record[..merged].contains(&"wait_ci.done".to_string()));
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    assert!(!record.contains(&"review.done".to_string()));
}

#[test]
fn a_check_failed_on_a_merge_before_a_rerun_sends_the_fix_the_findings_it_was_sent() {
    let world = World::new();
    let finding = "The widget drops its fourth item without an error.";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The fix is merged with main at the merge step, after the verify
    // closed its finding; CI then fails on that merge while main has moved on.
    let (ticket, _) = conflicting_at_merge(&world, MergeMain::Merged(sha("m1")));
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    let failed = FakeGitHub::snapshot(&sha("m1"), CheckState::Failed);
    world.github.set_pr(PrNumber(1), failed).unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    let output = local_failure(&[], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    world.run(ticket);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2, "{:?}", world.record(ticket));
    assert!(fixes[1].repair.is_some());
    // The same finding, though the verify has closed it since.
    assert_eq!(fixes[1].findings.len(), 1);
    assert_eq!(fixes[1].findings[0].id, fixes[0].findings[0].id);
    assert_eq!(fixes[1].findings[0].body, finding);
}

#[test]
fn a_test_that_passes_on_rerun_is_recorded_and_its_second_sighting_files_one_flake_ticket() {
    let world = World::new();
    let flaky = "widgets::holds_three";
    let flake_tickets = || {
        let tickets = world.store.list_tickets().unwrap();
        let flakes = tickets
            .into_iter()
            .filter(|t| t.title.starts_with("Flaky test"));
        flakes.collect::<Vec<_>>()
    };
    // Three tickets each see the test fail, then pass on a rerun.
    for (n, commit) in [(1, "c1"), (2, "c2"), (3, "c3")] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.github.set_failed_tests(&sha(commit), &[flaky]);
        rerun_then(&world, ticket, n, commit, CheckState::Passed);
        assert_eq!(world.run(ticket), done());
        let record = world.record(ticket);
        let at = record
            .iter()
            .position(|name| name == "wait_ci.rerun")
            .unwrap();
        let expected: &[&str] = match n {
            1 => &["wait_ci.rerun", "flake.seen", "wait_ci.done"],
            2 => &["wait_ci.rerun", "flake.filed", "flake.seen", "wait_ci.done"],
            _ => &["wait_ci.rerun", "flake.seen", "wait_ci.done"],
        };
        assert_eq!(record[at..at + expected.len()], *expected, "ticket {n}");
        assert_eq!(flake_tickets().len(), usize::from(n > 1));
    }
    let filed = &flake_tickets()[0];
    assert_eq!(filed.title, format!("Flaky test: {flaky}"));
    assert_eq!(filed.kind, TicketKind::Bug);
    assert_eq!(filed.state, TicketState::Open);
}

/// A rerun's tests are sighted on the commit it ran on, and only there: CI
/// green first time on a later fix commit sights nothing.
#[test]
fn ci_green_on_a_fix_after_a_rerun_sights_no_flake() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .github
        .set_failed_tests(&sha("c1"), &["widgets::holds_three"]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Passed);
    // The rerun passes, the review finds something, the fix pushes c2.
    world.run(ticket);
    let green = FakeGitHub::snapshot(&sha("c2"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();

    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    assert!(events.iter().any(|e| e.name == "fix.done"));
    let seen: Vec<_> = events
        .iter()
        .filter(|e| e.name == "flake.seen")
        .map(|e| e.payload["commit"].clone())
        .collect();
    assert_eq!(seen, ["c1"]);
}

/// GitHub accepted the rerun and the pass died before `wait_ci.rerun`. The
/// next read is green on attempt 2: the rerun is recorded then, and the test
/// it named is sighted.
#[test]
fn a_rerun_whose_event_was_lost_still_records_the_flake_sighting() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let flaky = "widgets::holds_three";
    world.github.set_failed_tests(&sha("c1"), &[flaky]);
    world.github.open_with(CheckState::Failed);
    world.github.die_after_next_rerun();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    assert!(!world.record(ticket).contains(&"wait_ci.rerun".to_string()));
    assert_eq!(world.github.reruns(), [sha("c1")]);

    let green = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Passed, 2);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let at = record
        .iter()
        .position(|name| name == "wait_ci.rerun")
        .unwrap();
    assert_eq!(
        record[at..at + 3],
        ["wait_ci.rerun", "flake.seen", "wait_ci.done"]
    );
    assert_eq!(world.github.reruns(), [sha("c1")]);
}

/// Green checks never start CI work. A failed run on the commit that nobody
/// reran (an older run a later one superseded, or one that failed after the
/// PR was read) is not a lost rerun: recovering one only reads.
#[test]
fn green_checks_beside_a_failed_run_nobody_reran_rerun_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.add_failed_run(&sha("c1"), 7, true);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert!(!record.contains(&"wait_ci.rerun".to_string()), "{record:?}");
    assert!(record.contains(&"wait_ci.done".to_string()));
    assert!(world.github.reruns().is_empty());
}

/// The pass died after GitHub accepted the rerun. Another run on the commit
/// is on its first attempt with a failed job and has not completed, which
/// would make `rerun_failed` answer "not yet". Recovery reads only, so the
/// rerun is still recorded and its sighting kept.
#[test]
fn a_lost_rerun_is_recorded_though_another_run_is_still_failing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let flaky = "widgets::holds_three";
    world.github.set_failed_tests(&sha("c1"), &[flaky]);
    world.github.open_with(CheckState::Failed);
    world.github.die_after_next_rerun();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    world.github.add_failed_run(&sha("c1"), 9, false);
    let green = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Passed, 2);
    world.github.set_pr(PrNumber(1), green).unwrap();

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let at = record
        .iter()
        .position(|name| name == "wait_ci.rerun")
        .unwrap();
    assert_eq!(
        record[at..at + 3],
        ["wait_ci.rerun", "flake.seen", "wait_ci.done"]
    );
}

/// GitHub merged and the pass died before `merge.done`. The next pass finds
/// the PR merged and records the merge before the rest of after-merge.
#[test]
fn a_merge_whose_event_was_lost_is_recorded_and_counts_in_the_spend_median() {
    let world = World::new();
    let ticket = world.published(false);
    world.github.die_after_next_merge();
    assert!(world.conductor("lane-a").run(ticket).is_err());
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert!(world.store.merged_spends(REPO).unwrap().is_empty());

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let merges = record.iter().filter(|name| *name == "merge.done").count();
    assert_eq!(merges, 1);
    assert_eq!(world.store.merged_spends(REPO).unwrap().len(), 1);
    let (_, note) = &world.github.comments()[0];
    assert!(note.contains("merged as merge-c1"), "{note}");
}

#[test]
fn a_rerun_that_passes_with_no_test_named_records_ci_green_and_nothing_else() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Passed);
    assert_eq!(world.run(ticket), done());
    assert!(
        !world
            .record(ticket)
            .iter()
            .any(|name| name.starts_with("flake."))
    );
}

fn local_failure(failed: &[&str], failed_on_base: &[&str]) -> JobOutput {
    let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    JobOutput::Check {
        failed: names(failed),
        failed_on_base: names(failed_on_base),
        exit: "exit 101".to_string(),
        flaky: Vec::new(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        test_report: None,
    }
}

#[test]
fn a_local_failure_the_base_shares_while_base_ci_is_green_files_one_host_ticket_and_goes_on() {
    let world = World::new();
    let host_tickets = || {
        let tickets = world.store.list_tickets().unwrap();
        tickets
            .iter()
            .filter(|t| t.title.starts_with("Host fails"))
            .count()
    };
    for _ in 0..2 {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
        assert_eq!(world.run(ticket), done());
        assert_eq!(host_tickets(), 1);
    }
    let first = world.record(TicketId(1));
    assert_eq!(first[2..5], ["build.done", "host.filed", "check.done"]);
    assert!(
        !world
            .record(TicketId(3))
            .contains(&"host.filed".to_string())
    );
}

/// The build brief yard gave `ticket`'s first build.
fn build_brief(world: &World, ticket: TicketId) -> String {
    let builds = jobs_of(world, JobKind::Build);
    let first = builds.iter().find(|spec| spec.ticket == ticket);
    first.expect("a build").brief.clone()
}

/// A lane's brief names main's known failing tests, each with its ticket
/// (order.md section 4): a run failing only on a listed test goes on with no
/// park and no new ticket; one failing on a test not listed is its own, and
/// goes to the check's repair.
#[test]
fn a_brief_names_mains_known_failing_tests_and_a_run_failing_only_on_them_goes_on() {
    let world = World::new();
    let first = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    assert_eq!(world.run(first), done());
    assert!(!build_brief(&world, first).contains("Main's known failing tests"));
    let host = TicketId(2);
    assert_eq!(
        world.store.ticket(host).unwrap().title,
        "Host fails test: widgets::tmpdir"
    );

    // Fails only on the listed test: it goes on.
    let listed = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    assert_eq!(world.run(listed), done());
    let brief = build_brief(&world, listed);
    assert!(brief.contains("## Main's known failing tests"), "{brief}");
    assert!(brief.contains("- `widgets::tmpdir`: t-2\n"), "{brief}");
    // The brief tells the job to end done, not blocked, and to report them.
    for phrase in [
        "fails only on tests named here, by exact name",
        "do not end blocked for them",
        "end `done`, with a line in `check` naming them as main's known failures",
        "A failure of any test not named here is yours.",
    ] {
        assert!(brief.contains(phrase), "{phrase}: {brief}");
    }
    let record = world.record(listed);
    assert!(!record.contains(&"check.failed".to_string()), "{record:?}");
    assert!(record.contains(&"check.done".to_string()), "{record:?}");
    let tickets = world.store.list_tickets().unwrap();
    assert_eq!(
        tickets
            .iter()
            .filter(|t| t.title.starts_with("Host"))
            .count(),
        1
    );

    // Fails on a test not listed, which main passes: it is the lane's own.
    let unlisted = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::mine"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world.run(unlisted);
    let brief = build_brief(&world, unlisted);
    assert!(!brief.contains("widgets::mine"), "{brief}");
    assert!(
        brief.contains("A failure of any test not named here is yours."),
        "{brief}"
    );
    let record = world.record(unlisted);
    assert!(record.contains(&"check.failed".to_string()), "{record:?}");
}

/// While main is red, the tests its head's failed CI logs name are listed
/// with the ticket marked as its fix, or none yet; a test main's latest run
/// passes, or whose host ticket closed, is not listed.
#[test]
fn mains_known_failing_tests_come_from_its_red_ci_and_leave_when_it_passes_them() {
    let log = "2026-12-01T10:00:01.1234567Z test widgets::red ... FAILED\n";
    // Red, with a fix marked.
    let world = World::new();
    let fix = world.ticket(TicketKind::Bug, &[]);
    world
        .store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    world.github.set_main_red("m-red", &["ci"]);
    world.github.add_failed_log(&sha("m-red"), "ci", log);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);
    let brief = build_brief(&world, ticket);
    assert!(
        brief.contains(&format!("- `widgets::red`: {fix}\n")),
        "{brief}"
    );

    // Red, with no fix marked.
    let world = World::new();
    world.github.set_main_red("m-red", &["ci"]);
    world.github.add_failed_log(&sha("m-red"), "ci", log);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);
    let brief = build_brief(&world, ticket);
    assert!(
        brief.contains("- `widgets::red`: no fix ticket yet\n"),
        "{brief}"
    );

    // Main's latest run passed it: green, the old log is not read.
    let world = World::new();
    world.github.add_failed_log(&sha("m-red"), "ci", log);
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert_eq!(world.run(ticket), done());
    assert!(!build_brief(&world, ticket).contains("widgets::red"));

    // A host ticket closed: its test leaves the list.
    let world = World::new();
    let first = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    assert_eq!(world.run(first), done());
    world.store.close_ticket(TicketId(2)).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert_eq!(world.run(ticket), done());
    let brief = build_brief(&world, ticket);
    assert!(!brief.contains("Main's known failing tests"), "{brief}");
}

#[test]
fn a_local_failure_the_base_shares_while_base_ci_is_red_parks_with_no_repair() {
    let world = World::new();
    world.github.set_base(BaseCi::Red);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(world.store.list_tickets().unwrap().len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert!(!world.record(ticket).contains(&"check.failed".to_string()));
}

/// A local check whose first run failed `failed` and `flaky`, and whose
/// rerun passed `flaky`: succeeded when nothing failed again.
fn rerun_check(failed: &[&str], flaky: &[&str]) -> (JobState, JobOutput) {
    let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    let state = match failed.is_empty() {
        true => JobState::Succeeded,
        false => JobState::Failed,
    };
    let output = JobOutput::Check {
        failed: names(failed),
        failed_on_base: Vec::new(),
        exit: "exit 101".to_string(),
        flaky: names(flaky),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        test_report: None,
    };
    (state, output)
}

/// The `flake.seen` payloads on `ticket`'s record.
fn sightings(world: &World, ticket: TicketId) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    let seen = events.into_iter().filter(|e| e.name == "flake.seen");
    seen.map(|e| e.payload).collect()
}

#[test]
fn a_local_test_that_passes_its_rerun_passes_the_check_and_its_second_sighting_files() {
    let world = World::new();
    let flaky = "widgets::holds_three";
    for n in [1, 2] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let (state, output) = rerun_check(&[], &[flaky]);
        world.jobs.script(JobKind::Check, state, output);
        assert_eq!(world.run(ticket), done());
        let record = world.record(ticket);
        let at = record.iter().position(|name| name == "build.done").unwrap();
        let expected: &[&str] = match n {
            1 => &["build.done", "flake.seen", "check.done"],
            _ => &["build.done", "flake.filed", "flake.seen", "check.done"],
        };
        assert_eq!(record[at..at + expected.len()], *expected, "ticket {n}");
        let seen = &sightings(&world, ticket)[0];
        assert_eq!(seen["test"], flaky);
        assert_eq!(seen["host"], "test-host");
        assert_eq!(seen["source"], "local");
        assert!(!record.contains(&"check.failed".to_string()));
    }
    let tickets = world.store.list_tickets().unwrap();
    let filed: Vec<_> = tickets
        .iter()
        .filter(|t| t.title == format!("Flaky test: {flaky}"))
        .collect();
    assert_eq!(filed.len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

#[test]
fn a_whole_check_that_passes_its_rerun_is_sighted_as_the_repos_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (state, output) = rerun_check(&[], &[]);
    world.jobs.script(JobKind::Check, state, output);

    assert_eq!(world.run(ticket), done());

    let seen = sightings(&world, ticket);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["test"], format!("check:{REPO}"));
    assert_eq!(seen[0]["source"], "local");
}

#[test]
fn a_known_flake_that_fails_its_rerun_goes_to_repair_naming_its_ticket() {
    let world = World::new();
    let known = "widgets::holds_three";
    let earlier = world.ticket(TicketKind::Task, &[]);
    let payload = serde_json::json!({"test": known, "commit": "c0"});
    world
        .store
        .append_event(earlier, "flake.seen", &payload)
        .unwrap();
    let flake = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: format!("Flaky test: {known}"),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let flake = world.store.new_ticket(&flake).unwrap().id;
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (state, output) = rerun_check(&[known], &["widgets::other"]);
    world.jobs.script(JobKind::Check, state, output);

    world.run(ticket);

    let record = world.record(ticket);
    assert!(record.contains(&"check.failed".to_string()), "{record:?}");
    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds.iter().find(|job| job.repair.is_some()).unwrap();
    assert_eq!(repair.repair.as_ref().unwrap().tests, [known]);
    let note = format!("`{known}` has an open flake ticket, {flake}, seen flaky 1 times");
    assert!(repair.brief.contains(&note), "{}", repair.brief);
    // The test that passed its rerun is sighted all the same.
    let seen = sightings(&world, ticket);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["test"], "widgets::other");
}

/// A check that failed naming `widgets::a`, which ended as `exit`.
fn check_ended(exit: &str) -> JobOutput {
    JobOutput::Check {
        failed: vec!["widgets::a".to_string()],
        failed_on_base: Vec::new(),
        exit: exit.to_string(),
        flaky: Vec::new(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        test_report: None,
    }
}

/// A check killed at check_timeout_secs: `failed` and `running` as its log
/// names them, `failed_on_base` as its base run does.
fn timed_out(
    failed: &[&str],
    running: &[&str],
    failed_on_base: &[&str],
    base_timed_out: bool,
) -> JobOutput {
    let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    JobOutput::Check {
        failed: names(failed),
        failed_on_base: names(failed_on_base),
        exit: "timeout".to_string(),
        running: names(running),
        base_timed_out,
        token_lost: false,
        flaky: Vec::new(),
        test_report: None,
    }
}

/// A timed-out check on a branch lacking main's head merges main and runs
/// again, once, as any failed check does (D-241-1).
#[test]
fn a_timed_out_check_on_a_stale_branch_merges_main_and_runs_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    let output = timed_out(&["worker::a"], &["worker::b"], &[], false);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert!(!record.contains(&"check.failed".to_string()), "{record:?}");
    assert_eq!(
        from_ci_merge(&record, 2),
        ["wait_ci.merged_main_before_rerun", "check.done"]
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

/// A timed-out check on a branch holding main's head whose suspects pass on
/// main goes to the check repair, told the failed tests and the ones still
/// running at the kill.
#[test]
fn a_timed_out_check_the_base_passes_sends_the_build_back_with_both_lists() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = timed_out(&["worker::a"], &["worker::b"], &[], false);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.repaired", "check.done"]
    );
    assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds[1].repair.as_ref().unwrap();
    assert_eq!(repair.tests, ["worker::a"]);
    assert_eq!(
        repair.running.as_deref(),
        Some(&["worker::b".to_string()][..])
    );
}

/// A timeout that names no test has nothing to rerun on main: it goes
/// straight to the check repair, as any failure naming no test does.
#[test]
fn a_timed_out_check_naming_no_test_goes_straight_to_the_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        timed_out(&[], &[], &[], false),
    );

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.repaired", "check.done"]
    );
    let builds = jobs_of(&world, JobKind::Build);
    let repair = builds[1].repair.as_ref().unwrap();
    assert!(repair.tests.is_empty());
    assert_eq!(repair.running, Some(Vec::new()));
}

/// A timeout on main too is a base failure: a base run killed at its own
/// timeout fails the tests it names, one host ticket each; one naming no
/// test files one ticket for the check timing out on main. No park.
#[test]
fn a_timed_out_check_that_times_out_on_main_too_is_a_base_failure() {
    let cases = [
        (
            timed_out(&[], &["worker::b"], &["worker::b"], true),
            "Host fails test: worker::b",
        ),
        (
            timed_out(&[], &["worker::b"], &[], true),
            "Host times out the local check on the base",
        ),
        // The base run names only some of the suspects, or another test:
        // its own named test is the host's, and the lane is not repaired.
        (
            timed_out(&["worker::a"], &["worker::b"], &["worker::a"], true),
            "Host fails test: worker::a",
        ),
        (
            timed_out(&["worker::a"], &[], &["worker::c"], true),
            "Host fails test: worker::c",
        ),
    ];
    for (output, title) in cases {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);

        assert_eq!(world.run(ticket), done());

        let record = world.record(ticket);
        assert!(!record.contains(&"check.failed".to_string()), "{record:?}");
        assert!(record.contains(&"host.filed".to_string()), "{record:?}");
        let tickets = world.store.list_tickets().unwrap();
        let filed: Vec<_> = tickets
            .iter()
            .filter(|t| t.title.starts_with("Host"))
            .collect();
        assert_eq!(filed.len(), 1);
        assert_eq!(filed[0].title, title);
        assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    }
}

/// A check that times out again after its repair parks, and `seen` says it
/// timed out at how many seconds and which tests still ran.
#[test]
fn a_check_that_times_out_again_after_its_repair_parks_naming_the_hang() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = timed_out(&[], &["worker::b"], &[], false);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(
        report.seen,
        "the local check timed out again at 1800 s (check_timeout_secs) \
         after the repair; still running: `worker::b`"
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

/// The check run again after a repair that changed nothing and killed at its
/// timeout parks naming the hang, as well as that the repair changed nothing.
#[test]
fn a_repair_that_changes_nothing_then_a_timeout_parks_naming_the_hang() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["widgets::a"], &[]),
    );
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        timed_out(&[], &["worker::b"], &[], false),
    );
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(
        report.seen,
        "the build job sent back to repair the failed local check changed nothing, \
         and the local check timed out again at 1800 s (check_timeout_secs) \
         after the repair; still running: `worker::b`"
    );
}

#[test]
fn a_check_that_never_ran_or_was_stopped_parks_naming_its_exit_and_starts_no_repair() {
    for exit in ["exit 127", "exit 126", "stopped", "cleanup"] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended(exit));
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park on {exit}");
        };
        assert_eq!(report.reason, ParkReason::JobFailed);
        assert!(report.seen.ends_with(exit), "{}", report.seen);
        assert_eq!(jobs_of(&world, JobKind::Build).len(), 1, "{exit}");
        assert!(!world.record(ticket).contains(&"check.failed".to_string()));
    }
}

#[test]
fn a_failed_check_with_no_exit_recorded_parks_and_starts_no_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended(""));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains("no exit recorded"), "{}", report.seen);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert!(!world.record(ticket).contains(&"check.failed".to_string()));
}

#[test]
fn a_lost_check_runs_again_on_the_same_head_and_is_not_a_failure() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("lost"));
    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(record[2..5], ["build.done", "check.lost", "check.done"]);
    assert!(!record.contains(&"check.failed".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

#[test]
fn a_check_lost_a_third_time_on_one_head_parks_and_an_unpark_allows_two_more() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..3 {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended("lost"));
    }
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(report.seen.contains("lost 3 times"), "{}", report.seen);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
    // Each of the three is on the record, the one that parks too.
    let record = world.record(ticket);
    assert_eq!(record.iter().filter(|n| *n == "check.lost").count(), 3);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);

    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "test"}))
        .unwrap();
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("lost"));
    assert_eq!(world.run(ticket), done());
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 5);
}

/// A failed check whose runner lost its lane token in a restart had no
/// base run.
fn token_lost() -> JobOutput {
    let mut output = check_ended("exit 101");
    if let JobOutput::Check { token_lost, .. } = &mut output {
        *token_lost = true;
    }
    output
}

/// t-497, D-497-1: a check that lost its lane token in a restart runs again
/// as a new job with a fresh token, starting no repair; it is not a host
/// loss.
#[test]
fn a_check_that_lost_its_lane_token_runs_again_as_a_new_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, token_lost());
    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(record[2..5], ["build.done", "check.lost", "check.done"]);
    assert!(!record.contains(&"check.failed".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

/// t-497, D-497-1: a receipt another ticket wrote for the tree while the
/// check ran does not answer the rerun of a check that lost its lane token:
/// the fresh job runs, so its base run can judge the failure.
#[test]
fn a_receipt_written_while_a_check_lost_its_token_does_not_answer_its_rerun() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, token_lost());
    let written = std::cell::Cell::new(false);
    let at_start = |kind| {
        if kind == JobKind::Check && !written.replace(true) {
            let _ = earlier_receipt(&world, "test-host");
        }
    };
    assert_eq!(drive_receipts(&world, ticket, &at_start), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    let checked = checks_done(&world, ticket);
    assert!(checked[0].get("receipt").is_none(), "{}", checked[0]);
}

/// t-497, D-497-1: a check that loses its lane token a second time in a row
/// on one head parks `job_failed` saying so, once, with no repair.
#[test]
fn a_check_that_lost_its_lane_token_twice_parks_job_failed() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, token_lost());
    }
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains("lane token"), "{}", report.seen);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    let record = world.record(ticket);
    assert_eq!(record.iter().filter(|n| *n == "check.lost").count(), 1);
    assert!(!record.contains(&"check.failed".to_string()));
}

#[test]
fn a_check_that_exited_75_or_a_signal_killed_is_lost_and_runs_again_with_no_repair() {
    for exit in ["exit 75", "signal"] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended(exit));
        assert_eq!(world.run(ticket), done(), "{exit}");
        let record = world.record(ticket);
        assert_eq!(record[2..5], ["build.done", "check.lost", "check.done"]);
        assert!(!record.contains(&"check.failed".to_string()), "{exit}");
        assert_eq!(jobs_of(&world, JobKind::Check).len(), 2, "{exit}");
        assert_eq!(jobs_of(&world, JobKind::Build).len(), 1, "{exit}");
    }
}

#[test]
fn three_lost_checks_in_a_row_of_any_kind_park_environment() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for exit in ["exit 75", "signal", "lost"] {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended(exit));
    }
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(
        report.seen.contains("lost 3 times in a row"),
        "{}",
        report.seen
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    let record = world.record(ticket);
    assert!(!record.contains(&"check.failed".to_string()));
    // The loss that parks is on the record too.
    assert_eq!(record.iter().filter(|n| *n == "check.lost").count(), 3);
}

/// The check command the receipt tests' runner reports.
const CHECK: [&str; 2] = ["cargo test", "CI=1"];

const RECEIPT_DAYS: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// Drive `ticket` with receipts on: `CHECK` as the check command, the
/// worktree tracked, each build or fix job changing a file its commit takes,
/// and `at_start` called as each job starts.
fn drive_receipts(world: &World, ticket: TicketId, at_start: &dyn Fn(JobKind)) -> Outcome {
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let started = |kind| {
        if matches!(kind, JobKind::Build | JobKind::Fix) {
            world.git.touch();
        }
        at_start(kind);
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    drive_with(world, &conductor, ticket)
}

/// The payload of each `check.done`, oldest first.
fn checks_done(world: &World, ticket: TicketId) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .filter(|event| event.name == "check.done")
        .map(|event| event.payload)
        .collect()
}

#[test]
fn a_fix_that_changes_no_file_is_checked_by_the_receipt_and_runs_no_second_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    // The fix's commit holds the build's files.
    world.git.set_tree("c2", "tree-c1");
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    let checked = checks_done(&world, ticket);
    assert_eq!(checked.len(), 2);
    assert_eq!(checked[0]["commit"], "c1");
    assert!(checked[0].get("receipt").is_none(), "{}", checked[0]);
    assert_eq!(checked[1]["commit"], "c2");
    assert_eq!(checked[1]["receipt"], checked[0]["job"]);
    assert_eq!(checked[1]["job"], checked[0]["job"]);
}

/// A check that passed its rerun leaves its sighting before its receipt: a
/// pass that fails between the two finds no receipt to pass the check on,
/// so its sighting is not lost.
#[test]
fn a_flaky_check_leaves_no_receipt_when_its_sighting_is_not_recorded() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (state, output) = rerun_check(&[], &["widgets::holds_three"]);
    world.jobs.script(JobKind::Check, state, output);
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    // The claim goes while the check runs: the write that records the
    // sighting is refused.
    let started = |kind| {
        match kind {
            JobKind::Check => world.store.release_claim(ticket, "lane-a").unwrap(),
            _ => world.git.touch(),
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    assert!(conductor.run(ticket).is_err());

    assert!(sightings(&world, ticket).is_empty());
    let command: Vec<String> = CHECK.iter().map(|part| part.to_string()).collect();
    let key = ReceiptKey {
        repo: REPO.to_string(),
        tree: "tree-c1".to_string(),
        command_hash: command_hash(&command),
        tools: String::new(),
        host: "test-host".to_string(),
    };
    assert_eq!(world.store.receipt(&key, RECEIPT_DAYS).unwrap(), None);
}

#[test]
fn a_fix_that_changes_a_file_runs_the_check_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

#[test]
fn a_changed_check_env_value_runs_the_check_again_on_the_same_tree() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    world.git.set_tree("c2", "tree-c1");
    let at_start = |kind| {
        if kind == JobKind::Fix {
            world.jobs.use_check_command(Some(&["cargo test", "CI=2"]));
        }
    };
    assert_eq!(drive_receipts(&world, ticket, &at_start), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    let checked = checks_done(&world, ticket);
    assert!(checked.iter().all(|done| done.get("receipt").is_none()));
}

#[test]
fn a_failed_check_writes_no_receipt_and_its_repair_on_the_same_tree_is_checked() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("exit 1"));
    world.git.set_tree("c2", "tree-c1");
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    let record = world.record(ticket);
    assert!(record.contains(&"check.failed".to_string()));
    assert!(record.contains(&"check.repaired".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert!(checks_done(&world, ticket)[0].get("receipt").is_none());
}

#[test]
fn a_check_that_leaves_the_worktree_dirty_writes_no_receipt() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    world.git.set_tree("c2", "tree-c1");
    let first = Cell::new(true);
    // The first check rewrites a file, as a lock file a build updates.
    let at_start = |kind| {
        if kind == JobKind::Check && first.replace(false) {
            world.git.touch();
        }
    };
    assert_eq!(drive_receipts(&world, ticket, &at_start), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

/// `ticket` as a pass left it: built at `c1`, with a check job on `c1`
/// unfinished in the store and started on the runner.
fn with_check_left_running(world: &World, ticket: TicketId) -> yard::store::Job {
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("c1"),
            node: None,
        },
    ] {
        append(world, ticket, &event);
    }
    world.git.set_head(sha("c1"));
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Check).unwrap();
    world.store.set_job_commit(left.id, &sha("c1")).unwrap();
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: world.worktree(ticket).path,
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        head: None,
        slot: None,
        builds: None,
        lane: Default::default(),
        token_limit: None,
    };
    let handle = world.jobs.start(&left.key, &spec).unwrap();
    world.store.set_job_handle(left.id, &handle.0).unwrap();
    left
}

#[test]
fn a_receipt_does_not_answer_a_check_of_a_worktree_with_uncommitted_changes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (job, key) = earlier_receipt(&world, "test-host");
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("c1"),
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    world.git.set_head(sha("c1"));
    world.git.track_changes();
    world.git.touch();
    world.jobs.use_check_command(Some(&CHECK));
    assert_eq!(world.run(ticket), done());
    // HEAD names the receipted tree, but the files are not it: the check ran.
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(checks_done(&world, ticket)[0].get("receipt").is_none());
    // And, the worktree dirty, it left no receipt.
    let own = world
        .store
        .receipt(&key("test-host"), RECEIPT_DAYS)
        .unwrap();
    assert_eq!(own, Some(job));
}

#[test]
fn a_check_left_running_is_reattached_to_though_a_receipt_has_since_been_written() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (earlier, key) = earlier_receipt(&world, "test-host");
    let left = with_check_left_running(&world, ticket);
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    assert_eq!(world.run(ticket), done());
    // The running job's result is the one processed; it is not left to run on.
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    let checked = checks_done(&world, ticket);
    assert_eq!(checked[0]["job"], left.id.0);
    assert!(checked[0].get("receipt").is_none(), "{}", checked[0]);
    // Its command is not known to be this pass's: it wrote no receipt.
    let own = world
        .store
        .receipt(&key("test-host"), RECEIPT_DAYS)
        .unwrap();
    assert_eq!(own, Some(earlier));
}

#[test]
fn a_check_recovered_after_a_restart_writes_no_receipt_for_the_command_now_configured() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let left = with_check_left_running(&world, ticket);
    world.git.track_changes();
    // `check_env` changed while yardd was down.
    world.jobs.use_check_command(Some(&CHECK));
    assert_eq!(world.run(ticket), done());
    let checked = checks_done(&world, ticket);
    assert_eq!(checked[0]["job"], left.id.0);
    let command: Vec<String> = CHECK.iter().map(|part| part.to_string()).collect();
    let key = ReceiptKey {
        repo: REPO.to_string(),
        tree: "tree-c1".to_string(),
        command_hash: command_hash(&command),
        tools: String::new(),
        host: "test-host".to_string(),
    };
    assert_eq!(world.store.receipt(&key, RECEIPT_DAYS).unwrap(), None);
}

/// A receipt for the tree the build makes, as a check of `other`, another
/// ticket, on `host` left it, and its key.
fn earlier_receipt(world: &World, host: &str) -> (JobId, impl Fn(&str) -> ReceiptKey) {
    let other = world.ticket(TicketKind::Task, &[]);
    let run = world.store.start_run(other, host).unwrap();
    let job = world.store.new_job(run, other, JobKind::Check).unwrap().id;
    let command: Vec<String> = CHECK.iter().map(|part| part.to_string()).collect();
    let key = move |host: &str| ReceiptKey {
        repo: REPO.to_string(),
        tree: "tree-c1".to_string(),
        command_hash: command_hash(&command),
        tools: String::new(),
        host: host.to_string(),
    };
    world.store.write_receipt(&key(host), job).unwrap();
    (job, key)
}

#[test]
fn a_receipt_on_this_host_answers_another_ticket_s_check_of_the_same_tree() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (job, _) = earlier_receipt(&world, "test-host");
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 0);
    assert_eq!(checks_done(&world, ticket)[0]["receipt"], job.0);
}

#[test]
fn a_conductor_with_a_fresh_config_reads_it_and_not_the_one_the_pass_began_with() {
    // settings.md ticket 3: a reload during a pass is seen by what the
    // conductor does next, not only by the runner.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut now = world.conductor("lane-a").config.clone();
    now.passes = world.passes.join("reloaded");
    let now = std::rc::Rc::new(now);
    let reads = Cell::new(0);
    let fresh = || {
        reads.set(reads.get() + 1);
        now.clone()
    };
    let mut conductor = world.conductor("lane-a");
    conductor.fresh = Some(&fresh);
    let _ = conductor.run(ticket);
    assert!(reads.get() > 0);
    assert!(
        world
            .passes
            .join("reloaded")
            .join(format!("{ticket}.lock"))
            .exists(),
        "the pass lock is in the config in force now"
    );
    assert!(!world.passes.join(format!("{ticket}.lock")).exists());
}

#[test]
fn a_receipt_older_than_receipt_days_is_not_used() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let _ = earlier_receipt(&world, "test-host");
    world.clock.advance(RECEIPT_DAYS + Duration::from_secs(1));
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(checks_done(&world, ticket)[0].get("receipt").is_none());
}

#[test]
fn a_receipt_from_another_host_is_not_used() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (job, key) = earlier_receipt(&world, "other-host");
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(checks_done(&world, ticket)[0].get("receipt").is_none());
    // The check that ran left this host's own.
    let own = world
        .store
        .receipt(&key("test-host"), RECEIPT_DAYS)
        .unwrap();
    assert!(own.is_some_and(|own| own != job), "{own:?}");
}

/// The specs of the jobs of `kind` started so far, oldest first.
fn jobs_of(world: &World, kind: JobKind) -> Vec<JobSpec> {
    let started = world.jobs.started();
    started
        .into_iter()
        .filter(|spec| spec.kind == kind)
        .collect()
}

/// The names in `record` from the first `check.failed` on, `count` of them.
fn from_failure(record: &[String], count: usize) -> Vec<String> {
    let at = record.iter().position(|name| name == "check.failed");
    record[at.expect("a check.failed")..][..count].to_vec()
}

#[test]
fn a_check_failed_on_the_branch_alone_or_by_a_compile_error_sends_the_build_back_once() {
    // A test the base passes, and a compile error that names no test.
    for failed in [&["widgets::holds_three"][..], &[][..]] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let output = local_failure(failed, &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);

        assert_eq!(world.run(ticket), done());

        let record = world.record(ticket);
        assert_eq!(
            from_failure(&record, 4),
            ["check.failed", "check.repaired", "check.done", "push.done"]
        );
        // The branch holds main's head: no merge of main.
        assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
        let builds = jobs_of(&world, JobKind::Build);
        assert_eq!(builds.len(), 2);
        assert_eq!(builds[0].repair, None);
        assert_eq!(builds[1].brief, builds[0].brief);
        let repair = builds[1].repair.as_ref().unwrap();
        assert_eq!(repair.tests, failed);
        // The log of the failed check: the third job, after questions and build.
        assert_eq!(repair.log, "logs/job-3.log");
        // The repair's commit is the one checked and pushed.
        assert_eq!(checked(&world, ticket), ["c2"]);
        assert_eq!(world.git.pushed(), [sha("c2")]);
    }
}

/// Main moves on once the claim, which merges main itself, is done: from
/// then on merging main gives `merge`.
fn main_moves_after_the_claim(world: &World, merge: MergeMain) {
    world.git.set_merge_main_after(1, merge);
}

/// A branch behind main fails a test main has fixed: main is merged in and
/// the check runs again, once, before the failure is the branch's
/// (D-241-1).
#[test]
fn repro_stale_branch_check_failure_merges_main_first() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert!(!record.contains(&"check.failed".to_string()), "{record:?}");
    assert_eq!(
        from_ci_merge(&record, 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(checked(&world, ticket), ["m1"]);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert_eq!(world.git.pushed(), [sha("m1")]);
}

/// Whatever failed, a compile error or format included, a stale branch
/// merges main first; a conflict goes to the merge repair, and the check
/// runs once more on the repaired merge.
#[test]
fn a_stale_branch_whose_merge_of_main_conflicts_is_repaired_and_checked_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    main_moves_after_the_claim(&world, conflict);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, local_failure(&[], &[]));

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert!(!record.contains(&"check.failed".to_string()), "{record:?}");
    assert_eq!(
        from_repair(&world, ticket)[..4],
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done"
        ]
    );
    assert_eq!(times(&world, ticket, "merge.repair_started"), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

/// A check that fails again on the merged tree is the branch's own: the
/// build is sent back once, as for any failed check, and main is not merged
/// a second time.
#[test]
fn a_check_that_fails_after_main_is_merged_in_goes_to_the_check_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(
        from_ci_merge(&record, 5),
        [
            "wait_ci.merged_main_before_rerun",
            "check.failed",
            "check.repaired",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(times(&world, ticket, "wait_ci.merged_main_before_rerun"), 1);
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    assert_eq!(
        builds[1].repair.as_ref().unwrap().tests,
        ["widgets::holds_three"]
    );
}

/// The merge's grant holds whatever the base shows: a failure on the merged
/// tree that main shows too still sends the build back, once.
#[test]
fn a_clean_merge_of_main_whose_check_fails_a_test_main_fails_too_sends_the_build_back() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &["widgets::holds_three"]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(
        from_ci_merge(&record, 4),
        [
            "wait_ci.merged_main_before_rerun",
            "check.failed",
            "check.repaired",
            "check.done"
        ]
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    let tickets = world.store.list_tickets().unwrap();
    assert!(!tickets.iter().any(|t| t.title.starts_with("Host fails")));
}

/// A pass that merged main before the local check and died before recording
/// it leaves the merge in the worktree: it is recorded as a merge of main,
/// not as moved by hand, so its failed check still has the merge's repair.
#[test]
fn a_merge_of_main_the_pass_died_before_recording_keeps_its_repair_at_the_local_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    world.git.set_head(sha("A"));
    world.git.merge_main_by_hand(sha("m1"));
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert!(
        !record.contains(&"worktree.moved".to_string()),
        "{record:?}"
    );
    assert_eq!(
        from_ci_merge(&record, 4),
        [
            "wait_ci.merged_main_before_rerun",
            "check.failed",
            "check.repaired",
            "check.done"
        ]
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

/// A branch that holds main's head fails a test main fails too: a base
/// failure, as before, with no merge of main.
#[test]
fn a_check_that_fails_on_main_too_on_a_branch_holding_main_is_a_base_failure() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert!(!record.contains(&"check.failed".to_string()), "{record:?}");
    assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    let tickets = world.store.list_tickets().unwrap();
    assert!(tickets.iter().any(|t| t.title.starts_with("Host fails")));
}

#[test]
fn a_check_failed_after_a_fix_round_sends_the_fix_back_with_its_findings() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "The widget drops its fourth item without an error.";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The build's check passes; the fix's fails on a test the base passes.
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    let output = local_failure(&["widgets::fourth_item"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let record = world.record(ticket);
    let fixed = record.iter().position(|name| name == "fix.done").unwrap();
    assert_eq!(
        record[fixed..fixed + 5],
        [
            "fix.done",
            "check.failed",
            "check.repaired",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    assert_eq!(fixes[1].brief, fixes[0].brief);
    assert_eq!(fixes[1].findings, fixes[0].findings);
    assert_eq!(fixes[1].findings[0].body, finding);
    let repair = fixes[1].repair.as_ref().unwrap();
    assert_eq!(repair.tests, ["widgets::fourth_item"]);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c3")]);
}

#[test]
fn a_check_that_fails_again_after_its_repair_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.repaired", "parked"]
    );
    let failures = record.iter().filter(|name| *name == "check.failed");
    assert_eq!(failures.count(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

/// A check that fails after its repair with no test named, as a compile
/// error does, parks too: no named test means no host failure to blame.
#[test]
fn a_check_that_fails_with_no_test_named_after_its_repair_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let first = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, first);
    let second = local_failure(&[], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, second);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    assert!(!record.contains(&"check.done".to_string()), "{record:?}");
    let tickets = world.store.list_tickets().unwrap();
    assert_eq!(tickets.len(), 1, "no ticket is filed");
}

/// A repair that leaves the worktree as it was says the check passes as it
/// stands: the check runs again on the same head, and when that fails too
/// the ticket parks, with no second repair (parks.md section 3a).
#[test]
fn a_repair_that_changes_nothing_parks_when_the_check_run_again_fails() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    // The repair build, the second, leaves the worktree as it was.
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains("changed nothing"), "{}", report.seen);
    assert_eq!(
        report.logs.len(),
        2,
        "the new check's log and the repaired one"
    );
    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.unchanged", "parked"]
    );
    assert!(!record.contains(&"check.repaired".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

/// The check that failed on the host passes when it runs again after a
/// repair that changed nothing: the ticket goes on to push, and does not
/// park.
#[test]
fn a_repair_that_changes_nothing_goes_on_when_the_check_run_again_passes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    conductor.run(ticket).unwrap();

    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 4),
        ["check.failed", "check.unchanged", "check.done", "push.done"]
    );
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

/// A check that fails, then a repair build that leaves the worktree as it
/// was, then the park that follows and its unpark.
fn unparked_after_a_repair_that_changed_nothing(world: &World) -> TicketId {
    let ticket = parked_after_a_repair_that_changed_nothing(world);
    unpark(world, ticket);
    ticket
}

/// A check that fails, then a repair build that leaves the worktree as it
/// was and a check run again that fails too, then the park that follows.
fn parked_after_a_repair_that_changed_nothing(world: &World) -> TicketId {
    let output = local_failure(&["widgets::holds_three"], &[]);
    parked_after_a_check_failed(world, JobState::Failed, output)
}

/// [`parked_after_a_repair_that_changed_nothing`] for a first check with
/// this result.
fn parked_after_a_check_failed(world: &World, state: JobState, output: JobOutput) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(JobKind::Check, state, output);
    // The check run after the repair fails too.
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("changed nothing"), "{}", report.seen);
    ticket
}

/// `yard unpark --recheck`, by flywheel, with `ruling` when one is given.
fn unpark_recheck(world: &World, ticket: TicketId, ruling: Option<&str>) {
    match ruling {
        None => {
            world
                .store
                .unpark_rechecking(ticket, "flywheel", true, || Ok(()))
                .unwrap();
        }
        Some(ruling) => {
            let ruled = yard::store::Ruled {
                kind: yard::store::DecisionKind::Role,
                ruling,
                doc: None,
                body: None,
                not_a_gap: false,
                proof: None,
            };
            world
                .store
                .unpark_with_ruling_rechecking(ticket, "flywheel", ruled, true, || Ok(()))
                .unwrap();
        }
    }
}

/// t-335: the check failed on the host, not the change. `--recheck` runs it
/// again with no repair; it passes, and the ticket goes on to push with no
/// build job.
#[test]
fn a_recheck_whose_check_passes_goes_on_to_push_with_no_build_job() {
    let world = World::new();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let builds = jobs_of(&world, JobKind::Build).len();
    unpark_recheck(&world, ticket, None);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.done", "push.done"],
        "{record:?}"
    );
    assert_eq!(
        jobs_of(&world, JobKind::Build).len(),
        builds,
        "no build job"
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
}

/// The check `--recheck` runs fails: the build job goes back to repair it,
/// as after a first failure, and its repair is checked.
#[test]
fn a_recheck_whose_check_fails_sends_the_build_back_to_repair() {
    let world = World::new();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    unpark_recheck(&world, ticket, None);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 4],
        ["check.failed", "check.repaired", "check.done"],
        "{record:?}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 3);
    assert!(
        builds[2].repair.is_some(),
        "the job repairs the failed check"
    );
}

/// `--recheck` with a ruling: the check runs first. A pass goes on and
/// leaves the ruling unused; a failure sends the build to repair with the
/// ruling in its brief.
#[test]
fn a_recheck_with_a_ruling_gives_the_ruling_to_the_repair_only_when_the_check_fails() {
    let ruling = "the host's cache server is restarted";

    let world = World::new();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    unpark_recheck(&world, ticket, Some(ruling));
    world.run(ticket);
    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.done", "push.done"],
        "{record:?}"
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(world.store.decisions(ticket).unwrap().len(), 1, "recorded");

    let world = World::new();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    unpark_recheck(&world, ticket, Some(ruling));
    world.run(ticket);
    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.failed", "check.repaired"],
        "{record:?}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 3);
    assert!(builds[2].repair.is_some());
    assert!(builds[2].brief.contains(ruling), "{}", builds[2].brief);
}

/// A receipt for the same tree, left by another ticket's check, does not
/// answer the check `--recheck` asks for: it runs, and its failure goes to
/// the repair.
#[test]
fn a_receipt_does_not_answer_the_check_a_recheck_asks_for() {
    let world = World::new();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let _ = earlier_receipt(&world, "test-host");
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    unpark_recheck(&world, ticket, None);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.failed", "{record:?}");
}

/// A `--recheck` check that fails only tests the base fails too still goes
/// to the repair.
#[test]
fn a_recheck_failing_only_base_tests_goes_to_repair() {
    let world = World::new();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &["widgets::holds_three"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    unpark_recheck(&world, ticket, None);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.failed", "check.repaired"],
        "{record:?}"
    );
}

#[test]
fn unparking_after_a_repair_that_changed_nothing_checks_the_same_head_again() {
    let world = World::new();
    let ticket = unparked_after_a_repair_that_changed_nothing(&world);
    let events = world.store.events(ticket).unwrap();
    let failed = events.iter().find(|e| e.name == "check.failed").unwrap();
    let head = failed.payload["commit"].as_str().unwrap().to_string();

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.done", "{record:?}");
    assert!(
        !record.contains(&"check.repaired".to_string()),
        "{record:?}"
    );
    assert_eq!(checked(&world, ticket), [head]);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
}

/// A test that passed its rerun in two check jobs on one head is two
/// sightings, though another test fails both times.
#[test]
fn a_test_that_passes_its_rerun_in_two_checks_on_one_head_is_sighted_twice() {
    let world = World::new();
    let flaky = "widgets::other";
    let (state, output) = rerun_check(&["widgets::holds_three"], &[flaky]);
    let ticket = parked_after_a_check_failed(&world, state, output);
    unpark(&world, ticket);
    let (state, output) = rerun_check(&["widgets::holds_three"], &[flaky]);
    world.jobs.script(JobKind::Check, state, output);

    world.run(ticket);

    let seen = sightings(&world, ticket);
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_ne!(seen[0]["job"], seen[1]["job"]);
    assert_eq!(seen[0]["commit"], seen[1]["commit"]);
}

/// `yard unpark --ruling` with `ruling`, by flywheel.
fn unpark_ruling(world: &World, ticket: TicketId, ruling: &str) -> String {
    let decision = world
        .store
        .unpark_with_ruling(
            ticket,
            yard::store::DecisionKind::Role,
            "flywheel",
            ruling,
            None,
            None,
            false,
            None,
            || Ok(()),
        )
        .unwrap();
    decision.name()
}

/// The `seq` of the ticket's last `parked`.
fn last_park_seq(world: &World, ticket: TicketId) -> i64 {
    let events = world.store.events(ticket).unwrap();
    events
        .iter()
        .rev()
        .find(|e| e.name == "parked")
        .unwrap()
        .seq
}

/// A ruling on the park of a check repair that changed nothing sends the
/// head's job back to repair the check, with the ruling and the park it
/// answers in its brief, not a bare rerun of the check (D-239-1).
#[test]
fn a_ruling_on_a_repair_that_changed_nothing_starts_the_check_repair_with_the_ruling() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The check fails, and fails again when it runs after the repair.
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("changed nothing"), "{}", report.seen);
    let park = last_park_seq(&world, ticket);
    let name = unpark_ruling(&world, ticket, "merge origin/main into the branch");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.repaired", "check.done"],
        "{record:?}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 3);
    let repair = &builds[2];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge origin/main into the branch"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `job_failed`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
}

/// t-276: the check fails on the host, not the change. The repair changes
/// nothing and the check fails again, so the ticket parks; a ruling sends
/// the build back to repair, and that repair changes nothing either. The
/// check runs again before any park, passes, and the ticket goes on to push.
#[test]
fn a_ruled_repair_that_changes_nothing_checks_again_and_goes_on_to_push() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    // Every repair build leaves the worktree as it was.
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) >= 1 {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("changed nothing"), "{}", report.seen);
    unpark_ruling(&world, ticket, "the host is fixed: run the check again");

    conductor.run(ticket).unwrap();

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 4],
        ["check.unchanged", "check.done", "push.done"],
        "{record:?}"
    );
    assert_eq!(record.iter().filter(|name| *name == "parked").count(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 3);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
}

#[test]
fn a_check_that_fails_again_after_that_unpark_parks_with_no_repair() {
    let world = World::new();
    let ticket = unparked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1..], ["parked"], "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
}

/// The rerun after that unpark fails on tests the base fails too, with base
/// CI green: the ticket parks, as any failed rerun does, and files no host
/// ticket.
#[test]
fn a_rerun_after_that_unpark_that_fails_on_the_base_too_parks_and_files_no_host_ticket() {
    let world = World::new();
    let ticket = unparked_after_a_repair_that_changed_nothing(&world);
    world.github.set_base(BaseCi::Green);
    let output = local_failure(&["widgets::holds_three"], &["widgets::holds_three"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    assert!(!record.contains(&"check.done".to_string()), "{record:?}");
    assert!(!record.contains(&"host.filed".to_string()), "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(world.store.list_tickets().unwrap().len(), 1);
}

#[test]
fn a_failed_check_on_a_head_no_job_made_parks_with_no_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    // Someone commits by hand; the check on that commit fails.
    world.git.set_head(sha("B"));
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    // The failure is recorded for a ruling to repair (t-711), and the
    // ticket parks on it with no repair job.
    let record = world.record(ticket);
    assert!(
        record.ends_with(&["check.failed".to_string(), "parked".to_string()]),
        "{record:?}"
    );
    assert_eq!(world.job_kinds(), [JobKind::Check]);
}

#[test]
fn a_pass_that_died_while_the_repair_ran_waits_on_that_job_and_starts_no_second() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("A"));
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
        Event::CheckFailed {
            job: JobId(3),
            commit: sha("A"),
            tests: vec!["widgets::holds_three".to_string()],
            log: "logs/check.log".to_string(),
            running: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    // The repair build started, then the conductor died with it unfinished.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Build,
        worktree: world.worktree(ticket).path,
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    let handle = world.jobs.start(&left.key, &spec).unwrap();
    world.store.set_job_handle(left.id, &handle.0).unwrap();

    assert_eq!(world.run(ticket), done());

    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "check.repaired").unwrap();
    assert_eq!(repaired.payload["job"], left.id.0);
    assert_eq!(checked(&world, ticket), ["c1"]);
}

/// The path of an empty report file: a build's report is read for the PR body.
/// It is in the world's own dir, which goes when the world drops.
fn empty_report(world: &World) -> String {
    std::fs::create_dir_all(&world.passes).unwrap();
    let path = world.passes.join("empty-report.log");
    std::fs::write(&path, "").unwrap();
    path.display().to_string()
}

/// The record of a build whose check failed with `widgets::holds_three`,
/// before any repair job: three jobs in the store, as the record names them.
fn failed_check_awaiting_repair(world: &World, ticket: TicketId) -> yard::types::RunId {
    let run = world.store.start_run(ticket, "test-host").unwrap();
    for kind in [JobKind::Questions, JobKind::Build, JobKind::Check] {
        let job = world.store.new_job(run, ticket, kind).unwrap();
        let state = JobState::Succeeded;
        world
            .store
            .finish_job(job.id, state, &empty_report(world), None)
            .unwrap();
    }
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
        Event::CheckFailed {
            job: JobId(3),
            commit: sha("A"),
            tests: vec!["widgets::holds_three".to_string()],
            log: "logs/check.log".to_string(),
            running: None,
        },
    ] {
        append(world, ticket, &event);
    }
    run
}

#[test]
fn a_commit_made_by_hand_after_check_failed_is_not_sent_to_a_repair_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("A"));
    failed_check_awaiting_repair(&world, ticket);
    // Someone commits by hand before the repair starts.
    world.git.set_head(sha("B"));

    assert_eq!(world.run(ticket), done());

    assert!(jobs_of(&world, JobKind::Build).is_empty());
    let record = world.record(ticket);
    assert!(record.contains(&"worktree.moved".to_string()));
    assert!(!record.contains(&"check.repaired".to_string()));
    assert_eq!(checked(&world, ticket), ["B"]);
}

#[test]
fn a_pass_that_died_after_the_repair_finished_takes_its_commit_and_starts_no_second() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("A"));
    let run = failed_check_awaiting_repair(&world, ticket);
    // The repair build finished and committed C; the pass died before
    // `check.repaired`.
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let state = JobState::Succeeded;
    world
        .store
        .finish_job(left.id, state, &empty_report(&world), None)
        .unwrap();
    world.git.set_head(sha("C"));
    world.git.leave_unchanged();

    assert_eq!(world.run(ticket), done());

    assert!(jobs_of(&world, JobKind::Build).is_empty());
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "check.repaired").unwrap();
    assert_eq!(repaired.payload["job"], left.id.0);
    assert_eq!(repaired.payload["commit"], "C");
    assert_eq!(checked(&world, ticket), ["C"]);
}

/// Run passes until the ticket is done or stops, showing GitHub caught up
/// with each push: every pushed commit's checks are green.
fn drive(world: &World, ticket: TicketId) -> Outcome {
    drive_with(world, &world.conductor("lane-a"), ticket)
}

/// [`drive`] with `conductor`'s passes.
fn drive_with(world: &World, conductor: &Conductor<'_>, ticket: TicketId) -> Outcome {
    for _ in 0..10 {
        let outcome = conductor.run(ticket).unwrap().outcome;
        let Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
            ..
        } = &outcome
        else {
            return outcome;
        };
        let green = FakeGitHub::snapshot(pushed, CheckState::Passed);
        world.github.set_pr(PrNumber(1), green).unwrap();
    }
    panic!("the ticket did not settle in ten passes");
}

fn append(world: &World, ticket: TicketId, event: &Event) {
    let (name, payload) = event.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
}

#[test]
fn a_question_pass_with_questions_parks_and_the_answers_reach_the_build() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let questions = JobOutput::Questions {
        questions: vec!["Does the widget refuse a fifth item or drop it?".to_string()],
        description: Default::default(),
        warning: None,
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, questions);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Questions);
    assert!(report.seen.contains("fifth item"));
    assert_eq!(world.job_kinds(), [JobKind::Questions]);
    // Parked again on the next pass, with no second question pass.
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    assert_eq!(world.job_kinds(), [JobKind::Questions]);

    // Surveyor answers with a decision and says so; the lane goes on.
    let answer = "The widget refuses a fifth item with an error";
    world
        .store
        .record_decision(
            ticket,
            yard::store::DecisionKind::Owner,
            answer,
            None,
            None,
            None,
        )
        .unwrap();
    let by = "surveyor".to_string();
    append(&world, ticket, &Event::QuestionsAnswered { by });
    assert_eq!(world.run(ticket), done());

    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        build
            .brief
            .contains(&format!("## Amendments\n\n- D-1-1 (owner): {answer}"))
    );
    let review = started.iter().find(|s| s.kind == JobKind::Review).unwrap();
    assert!(review.brief.contains(answer));
}

#[test]
fn a_behaviour_finding_blocks_and_the_scoped_verify_may_add_one_from_the_fix_diff() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "src/widget.rs:9: a fifth item is dropped silently";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Succeeded, review);
    // The first verify closes the finding and adds one the fix introduced;
    // the second closes that.
    let first = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: vec!["src/widget.rs:12: the fix leaks the handle".to_string()],
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, first);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let kinds = world.job_kinds();
    let count = |kind| kinds.iter().filter(|k| **k == kind).count();
    assert_eq!((count(JobKind::Fix), count(JobKind::Verify)), (2, 2));
    let started = world.jobs.started();
    let verifies: Vec<_> = started
        .iter()
        .filter(|s| s.kind == JobKind::Verify)
        .collect();
    assert!(verifies[0].brief.contains("`git diff c1..c2`"));
    assert!(verifies[1].brief.contains("`git diff c2..c3`"));
    assert_eq!(verifies[1].findings.len(), 1);
    assert!(verifies[1].findings[0].body.contains("leaks the handle"));
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    assert_eq!(
        world.github.statuses(),
        [(sha("c3"), ReviewStatus::Approved)]
    );
}

#[test]
fn an_undecided_user_visible_finding_holds_the_merge_until_surveyor_settles_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "UNDECIDED: does a full widget refuse or drop a fifth item?";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The fix proposed a doc line; it changes what a user sees.
    let held = JobOutput::Verify {
        quotes: quoted(&[FindingId(1)]),
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![FindingId(1)],
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, held);

    let Outcome::Park(report) = drive(&world, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Surveyor);
    assert!(report.seen.contains('1'));
    assert_eq!(world.github.statuses(), Vec::new());
    // Parked again on the next pass: no second fix starts.
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    let fixes = world.job_kinds().into_iter().filter(|k| *k == JobKind::Fix);
    assert_eq!(fixes.count(), 1);

    let settled = Event::FindingsSettled {
        findings: vec![FindingId(1)],
        by: "surveyor".to_string(),
        cause: Some(yard::store::Cause::Disputed),
    };
    let (name, payload) = settled.to_row().unwrap();
    world
        .store
        .settle_findings(ticket, &[FindingId(1)], &name, &payload)
        .unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
}

/// Finding A is held for surveyor and B stays open: the next fix is sent B
/// alone, since A waits on surveyor, not on a fix.
#[test]
fn a_finding_held_for_surveyor_is_not_sent_to_the_next_fix() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![
            (
                "UNDECIDED: does a full widget refuse or drop a fifth item?".to_string(),
                Cause::Implementation,
            ),
            (
                "src/widget.rs:9: the handle leaks".to_string(),
                Cause::Implementation,
            ),
        ],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let held = JobOutput::Verify {
        quotes: quoted(&[FindingId(1), FindingId(2)]),
        reading: None,
        open: vec![FindingId(1), FindingId(2)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![FindingId(1)],
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, held);

    drive(&world, ticket);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert!(fixes.len() >= 2, "{:?}", world.record(ticket));
    let sent: Vec<FindingId> = fixes[1].findings.iter().map(|f| f.id).collect();
    assert_eq!(sent, [FindingId(2)]);
}

/// Finding A is held for surveyor and B is not. A verify sent both is left
/// running (its pass died); surveyor settles A meanwhile; the verify then
/// answers `open: [A], surveyor: [A]`. Settlement is final: A stays closed,
/// B closes, and the ticket merges instead of parking for ever.
#[test]
fn a_verify_already_running_cannot_undo_a_settlement() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![
            (
                "UNDECIDED: does a full widget refuse a fifth item?".to_string(),
                Cause::Implementation,
            ),
            (
                "src/widget.rs:9: off by one".to_string(),
                Cause::Implementation,
            ),
        ],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let a = FindingId(1);
    // The fix is pushed; CI has not been read on it yet.
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");

    // A verify started on both findings by a pass that then died.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Verify).unwrap();
    world.store.set_job_commit(job.id, &sha("c2")).unwrap();
    let stale = JobOutput::Verify {
        quotes: quoted(&[a]),
        reading: None,
        open: vec![a],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![a],
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, stale);
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Verify,
        worktree: world.worktree(ticket).path,
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: world.store.open_findings(ticket).unwrap(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    assert_eq!(spec.findings.len(), 2);
    let handle = world.jobs.start(&job.key, &spec).unwrap();
    world.store.set_job_handle(job.id, &handle.0).unwrap();

    let settled = Event::FindingsSettled {
        findings: vec![a],
        by: "surveyor".to_string(),
        cause: Some(yard::store::Cause::Disputed),
    };
    let (name, payload) = settled.to_row().unwrap();
    world
        .store
        .settle_findings(ticket, &[a], &name, &payload)
        .unwrap();

    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    let verifies = world
        .job_kinds()
        .into_iter()
        .filter(|k| *k == JobKind::Verify);
    assert_eq!(verifies.count(), 1);
}

/// A fix job that refutes every finding changes no file. It completes with
/// the head unchanged, and the verify gets the fix report and an empty diff.
#[test]
fn a_fix_that_changes_nothing_keeps_the_head_and_the_verify_gets_its_report() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The fix leaves the worktree as it was.
    let started = |kind| {
        if kind == JobKind::Fix {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    let fixed: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "fix.done")
        .collect();
    assert_eq!(fixed.len(), 1);
    assert_eq!(fixed[0].payload["commit"], "c1");
    let report = fixed[0].payload["report"].as_str().unwrap().to_string();
    assert!(std::path::Path::new(&report).is_file(), "{report}");
    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    assert!(
        verify.brief.contains("The fix changed no file"),
        "{}",
        verify.brief
    );
    assert!(verify.brief.contains("## Fix report"));
    assert_eq!(world.git.pushed(), [sha("c1")]);
    // No `EVIDENCE` block and no commit: no new park, and nothing recorded
    // as evidence (D-144-1).
    assert!(
        !world
            .record(ticket)
            .contains(&"finding.evidence".to_string())
    );
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    let bodies = world.github.bodies();
    assert!(bodies.iter().all(|(_, body)| !body.contains("## Evidence")));
}

/// D-474-1: a direct run at the verify of a fix that changed no file stops
/// before the step writes the evidence to the PR body.
#[test]
fn a_direct_run_at_verify_writes_no_pr_body_and_leaves_the_record_as_it_is() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let started = |kind| {
        if kind == JobKind::Fix {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    world.jobs.unread(&[JobKind::Verify]);

    let stopped = conductor.run(ticket);

    assert!(
        matches!(
            stopped,
            Err(ConductorError::NeedsYardd {
                step: Step::Verify,
                ..
            })
        ),
        "{stopped:?}"
    );
    assert!(world.github.bodies().is_empty());
    let before = world.store.events(ticket).unwrap();
    world.git.locate_next(Located::Missing);
    world.github.fail_next_set_pr_body();
    assert!(matches!(
        conductor.run(ticket),
        Err(ConductorError::NeedsYardd { .. })
    ));
    assert_eq!(world.store.events(ticket).unwrap(), before);
    assert!(
        world
            .jobs
            .started()
            .iter()
            .all(|spec| spec.kind != JobKind::Verify)
    );
}

/// A pass that dies after the fix job's commit and before `fix.done` leaves
/// nothing to commit. The resumed pass takes the head from the worktree, so
/// the fix commit is pushed and the verify gets a diff, not an empty range.
#[test]
fn a_fix_committed_before_the_pass_died_is_pushed_and_verified() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The first fix job ends without `fix.done`: the pass stops there.
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let died = drive(&world, ticket);
    assert!(matches!(died, Outcome::Park(_)), "{died:?}");
    assert!(!world.record(ticket).contains(&"fix.done".to_string()));

    // The fix commit exists in the worktree; the resumed pass finds nothing
    // to commit.
    world
        .git
        .commit(&world.worktree(ticket), "the fix job's own commit")
        .unwrap();
    world.git.leave_unchanged();
    assert_eq!(drive(&world, ticket), Outcome::Done);

    let events = world.store.events(ticket).unwrap();
    let fixed = events.iter().find(|e| e.name == "fix.done").unwrap();
    assert_eq!(fixed.payload["commit"], "c2");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    assert!(verify.brief.contains("git diff c1..c2"), "{}", verify.brief);
    assert!(!verify.brief.contains("The fix changed no file"));
}

/// A pass that dies after the build job's commit and before `build.done`
/// leaves nothing to commit. The resumed pass takes the head from the
/// worktree rather than committing again, which live git refuses.
#[test]
fn a_build_committed_before_the_pass_died_is_pushed() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The first build job ends without `build.done`: the pass stops there.
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let died = drive(&world, ticket);
    assert!(matches!(died, Outcome::Park(_)), "{died:?}");
    assert!(!world.record(ticket).contains(&"build.done".to_string()));

    // The build commit exists in the worktree; the resumed pass finds
    // nothing to commit.
    world
        .git
        .commit(&world.worktree(ticket), "the build job's own commit")
        .unwrap();
    world.git.leave_unchanged();
    assert_eq!(drive(&world, ticket), Outcome::Done);

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["commit"], "c1");
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A behaviour finding the verify judges older than this change closes, and
/// a ticket is filed for it in the same transaction as `verify.done`.
#[test]
fn a_preexisting_behaviour_finding_closes_with_a_ticket_of_its_own() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "the widget crashes on an empty list (src/widget.rs)".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Succeeded, review);
    let older = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: vec![FindingId(1)],
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, older);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let names: Vec<String> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .map(|event| event.name)
        .collect();
    let filed = names.iter().position(|n| n == "finding.filed").unwrap();
    assert_eq!(names[filed + 1], "verify.done");
    let tickets = world.store.list_tickets().unwrap();
    assert_eq!(tickets.len(), 2);
    assert!(
        tickets[1]
            .title
            .contains("the widget crashes on an empty list")
    );
}

/// A behaviour review that finds `texts`, then a verify that judges every
/// one pre-existing, sees `elsewhere` and gives `titles`.
fn verify_files(world: &World, texts: &[&str], elsewhere: &[&str], titles: &[(&str, &str)]) {
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: texts
            .iter()
            .map(|text| (text.to_string(), Cause::Implementation))
            .collect(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Succeeded, review);
    let verify = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: (1..=texts.len() as i64).map(FindingId).collect(),
        causes: Vec::new(),
        elsewhere: elsewhere.iter().map(|text| text.to_string()).collect(),
        titles: titles
            .iter()
            .map(|(key, title)| (key.to_string(), title.to_string()))
            .collect(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, verify);
}

/// The titles of the tickets after the first, as filed.
fn filed_titles(world: &World) -> Vec<String> {
    let tickets = world.store.list_tickets().unwrap();
    tickets[1..]
        .iter()
        .map(|ticket| ticket.title.clone())
        .collect()
}

/// descriptions.md, section 7: yardd files a pre-existing finding and an
/// `elsewhere` string under the titles the verify gave, with the finding's
/// text first in the body; a title key naming neither is ignored and the
/// verify's event records it.
#[test]
fn a_verify_s_titles_name_the_tickets_it_files() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    verify_files(
        &world,
        &["src/widget.rs:4: the widget crashes on an empty list"],
        &["src/list.rs:9: the list loses its last item"],
        &[
            ("1", "An empty widget no longer crashes"),
            ("elsewhere:0", "A list keeps its last item"),
            ("99", "Nothing"),
            ("elsewhere:5", "Nothing either"),
        ],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert_eq!(
        filed_titles(&world),
        [
            "An empty widget no longer crashes",
            "A list keeps its last item"
        ]
    );
    let tickets = world.store.list_tickets().unwrap();
    assert!(
        tickets[1]
            .body
            .starts_with("src/widget.rs:4: the widget crashes on an empty list"),
        "{}",
        tickets[1].body
    );
    assert!(
        tickets[2]
            .body
            .starts_with("src/list.rs:9: the list loses its last item"),
        "{}",
        tickets[2].body
    );
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    let warning = verified.payload["warning"].as_str().unwrap();
    assert!(warning.contains("99, elsewhere:5"), "{warning}");
    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    assert!(
        verify
            .brief
            .contains("Each title in `titles` is at most 80 characters."),
        "{}",
        verify.brief
    );
}

/// D-506-1: a pre-existing finding or an `elsewhere` string is filed only
/// when the code it cites is on main as it says. A finding quoting a line
/// main no longer has, and a sighting in a file main lacks, close here with
/// no ticket, and `verify.done` says each was not found on main.
#[test]
fn a_finding_whose_cited_code_main_lacks_files_no_ticket() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_absent_on_main(&["let fields = text.split(',');"]);
    world.git.set_not_on_main(&["src/gone.rs", "worker.toml"]);
    verify_files(
        &world,
        &[
            "src/widget.rs:4: `let fields = text.split(',');` drops the last field",
            "src/widget.rs:9: `let n = list[0];` panics on an empty list",
            "`test_threads` in worker.toml is rejected",
            "the widget panics on an empty list",
        ],
        &[
            "src/gone.rs:3: the gone module leaks a handle",
            "src/list.rs:9: the list loses its last item",
            "`src/gone.rs` calls `old_call()` without checking its error",
            "something leaks a handle",
        ],
        &[],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let filed = world.store.list_tickets().unwrap();
    let bodies: Vec<&str> = filed[1..].iter().map(|t| t.body.as_str()).collect();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(bodies[0].starts_with("src/widget.rs:9:"), "{bodies:?}");
    assert!(bodies[1].starts_with("src/list.rs:9:"), "{bodies:?}");
    assert!(world.store.open_findings(ticket).unwrap().is_empty());
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    let warning = verified.payload["warning"].as_str().unwrap();
    assert!(warning.contains("finding 1 not found on main"), "{warning}");
    assert!(
        warning.contains("elsewhere:0 not found on main"),
        "{warning}"
    );
    assert!(!warning.contains("finding 2"), "{warning}");
    // A citation with no line number is checked too, and one citing no file
    // is not shown to hold.
    assert!(warning.contains("finding 3 not found on main"), "{warning}");
    assert!(warning.contains("finding 4 not found on main"), "{warning}");
    assert!(
        warning.contains("elsewhere:2 not found on main"),
        "{warning}"
    );
    assert!(
        warning.contains("elsewhere:3 not found on main"),
        "{warning}"
    );
}

/// D-506-1 and review-rounds.md sections 1a-1b: a finding listed as
/// pre-existing takes the cause `older` whether or not a ticket is filed. A
/// text is checked on every quoted span (backticks, single or double
/// quotes) and on every file it cites: a second span, a quoted line or a
/// second file that main lacks keeps it from being filed.
#[test]
fn a_preexisting_finding_not_found_on_main_is_older_and_every_quote_and_file_is_checked() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_absent_on_main(&["old_call()", "let n = list[0];"]);
    world.git.set_not_on_main(&["src/gone.rs"]);
    verify_files(
        &world,
        &[
            "src/widget.rs:4: `parse()` calls `old_call()` without checking it",
            "src/widget.rs:4: 'let n = list[0];' panics on an empty list",
            "src/gone.rs leaks a handle; see src/other.rs",
            "src/widget.rs:4: `parse()` leaks a handle",
        ],
        &[],
        &[],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let filed = world.store.list_tickets().unwrap();
    assert_eq!(filed.len(), 2, "{filed:?}");
    assert!(
        filed[1].body.contains("`parse()` leaks"),
        "{}",
        filed[1].body
    );
    let causes: Vec<_> = world
        .store
        .findings(ticket)
        .unwrap()
        .into_iter()
        .map(|finding| finding.cause)
        .collect();
    assert_eq!(causes, [Cause::Older; 4]);
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    let warning = verified.payload["warning"].as_str().unwrap();
    for id in 1..=3 {
        assert!(
            warning.contains(&format!("finding {id} not found on main")),
            "{warning}"
        );
    }
    assert!(!warning.contains("finding 4"), "{warning}");
    assert_eq!(verified.payload["causes"]["1"], "older", "{verified:?}");
}

/// A missing, an empty and an over-long title each fall back: to `Review
/// finding in <path>` for text with a `path:line` prefix, to the text's
/// words cut at a word otherwise, within `title_max` characters, and the
/// verify is not failed.
#[test]
fn a_missing_empty_or_long_title_falls_back_within_the_limit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let words = "the widget drops its fourth item whenever the list it was handed is \
                 already full and nobody is told (src/widget.rs)";
    let long = "é".repeat(81);
    verify_files(
        &world,
        &[
            "src/widget.rs:4: the widget crashes on an empty list",
            words,
        ],
        &["src/list.rs:9-12: the list loses its last item", words],
        &[("2", ""), ("elsewhere:0", &long), ("elsewhere:1", "  ")],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let cut = "the widget drops its fourth item whenever the list it was handed is already…";
    assert_eq!(
        filed_titles(&world),
        [
            "Review finding in src/widget.rs",
            cut,
            "Review finding in src/list.rs",
            cut
        ]
    );
    assert!(cut.chars().count() <= 80);
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    assert!(verified.payload.get("warning").is_none(), "{verified:?}");
}

/// A `titles` key spelled ` 1 ` or `elsewhere:00` names its finding: its
/// title is used and no warning is recorded. A title with a carriage return
/// is not one line and falls back.
#[test]
fn a_title_key_is_read_whatever_its_spelling_and_a_title_is_one_line() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    verify_files(
        &world,
        &[
            "src/widget.rs:4: the widget crashes on an empty list",
            "src/gadget.rs:8: the gadget hangs",
        ],
        &["src/list.rs:9: the list loses its last item"],
        &[
            (" 1 ", "An empty widget no longer crashes"),
            ("2", "first\rsecond"),
            ("elsewhere:00", "A list keeps its last item"),
        ],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert_eq!(
        filed_titles(&world),
        [
            "An empty widget no longer crashes",
            "Review finding in src/gadget.rs",
            "A list keeps its last item"
        ]
    );
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    assert!(verified.payload.get("warning").is_none(), "{verified:?}");
}

/// An imported ticket keeps a title over `title_max`; its question pass
/// sends the filer a note naming the title as too long, and the build goes
/// on.
#[test]
fn an_imported_ticket_with_a_long_title_gets_a_note_naming_it() {
    let world = World::new();
    let title = "w".repeat(81);
    let new = NewTicket {
        github_issue: Some(IssueNumber(7)),
        repo: REPO.to_string(),
        title: title.clone(),
        body: "## Problem\n\nA.\n\n## After this\n\nB.\n\n## Done when\n\n- [ ] C.".to_string(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let ticket = world
        .store
        .new_ticket_by(Some("surveyor"), &new)
        .unwrap()
        .id;
    description_is(&world, Description::Ok, None);

    assert_eq!(world.run(ticket), done());

    assert!(world.job_kinds().contains(&JobKind::Build));
    let posts = posts_on(&world, ticket);
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0].addressee, "surveyor");
    let body = &posts[0].body;
    assert!(body.contains(&title), "{body}");
    assert!(body.contains("title is too long: 81 characters"), "{body}");
    assert!(body.contains("limit of 80"), "{body}");
    assert!(!body.contains("## Problem"), "{body}");

    // A missing part and a long title go in one post.
    let new = NewTicket {
        github_issue: Some(IssueNumber(8)),
        ..new
    };
    let both = world
        .store
        .new_ticket_by(Some("surveyor"), &new)
        .unwrap()
        .id;
    description_is(&world, Description::After, None);
    assert_eq!(world.run(both), done());
    let posts = posts_on(&world, both);
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert!(
        posts[0].body.contains("`## After this`"),
        "{}",
        posts[0].body
    );
    assert!(posts[0].body.contains("too long"), "{}", posts[0].body);
}

/// Each job's model and family are recorded when it starts, and a review is
/// sent the families recorded on the build and fix jobs.
#[test]
fn a_job_records_its_model_and_a_review_is_sent_the_authors() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .use_model(JobKind::Build, "example/builder", "builders");
    world
        .jobs
        .use_model(JobKind::Review, "example/reviewer", "reviewers");

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let jobs = world.store.jobs(ticket).unwrap();
    let build = jobs.iter().find(|job| job.kind == JobKind::Build).unwrap();
    assert_eq!(build.model.as_deref(), Some("example/builder"));
    assert_eq!(build.family.as_deref(), Some("builders"));
    let review = jobs.iter().find(|job| job.kind == JobKind::Review).unwrap();
    assert_eq!(review.family.as_deref(), Some("reviewers"));
    let started = world.jobs.started();
    let review = started.iter().find(|s| s.kind == JobKind::Review).unwrap();
    assert_eq!(review.authors, ["builders"]);
}

/// An entry of `family` named `model` on provider `p-<family>`.
fn entry(model: &str, family: &str) -> yard::ports::job_runner::live::Model {
    yard::ports::job_runner::live::Model {
        harness: None,
        model: model.to_string(),
        effort: None,
        family: family.to_string(),
        provider: format!("p-{family}"),
        quota_key: None,
    }
}

/// The model recorded on the ticket's first job of `kind`.
fn model_of(world: &World, ticket: TicketId, kind: JobKind) -> Option<String> {
    let jobs = world.store.jobs(ticket).unwrap();
    jobs.into_iter().find(|job| job.kind == kind)?.model
}

/// A build takes the list of the ticket's tier when it starts, and the pick
/// is recorded on the job's row and as `job.model_picked`.
#[test]
fn a_small_ticket_builds_on_the_small_list_and_a_deep_one_on_the_deep_list() {
    let world = World::new();
    for (tier, model) in [
        (Tier::Small, "a-small"),
        (Tier::Normal, "a-medium"),
        (Tier::Deep, "a-large"),
    ] {
        world
            .jobs
            .use_list(JobKind::Build, tier, vec![entry(model, "a")]);
    }
    let small = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_tier(small, Tier::Small, "surveyor")
        .unwrap();
    let deep = world.ticket(TicketKind::Task, &[]);
    world.store.set_tier(deep, Tier::Deep, "surveyor").unwrap();

    assert_eq!(drive(&world, small), Outcome::Done);
    assert_eq!(drive(&world, deep), Outcome::Done);

    assert_eq!(
        model_of(&world, small, JobKind::Build).as_deref(),
        Some("a-small")
    );
    assert_eq!(
        model_of(&world, deep, JobKind::Build).as_deref(),
        Some("a-large")
    );
    let build = world.store.jobs(deep).unwrap();
    let build = build.iter().find(|job| job.kind == JobKind::Build).unwrap();
    assert_eq!(build.provider.as_deref(), Some("p-a"));
    let picked: Vec<_> = world
        .store
        .events(deep)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "job.model_picked")
        .collect();
    assert_eq!(picked.len(), 1, "{picked:?}");
    assert_eq!(
        picked[0].payload,
        serde_json::json!({
            "job": build.id.0, "model": "a-large", "provider": "p-a", "skipped": [],
            "revision": 1,
            "list": [{ "model": "a-large", "provider": "p-a" }],
            // The lane's first author session.
            "session": "new"
        })
    );
}

/// The tier is read at each job's start: a ticket raised to deep after its
/// build runs its fix on the deep list.
#[test]
fn a_ticket_raised_to_deep_after_its_build_runs_its_fix_on_the_deep_list() {
    let world = World::new();
    for kind in [JobKind::Build, JobKind::Fix] {
        world
            .jobs
            .use_list(kind, Tier::Normal, vec![entry("a-medium", "a")]);
        world
            .jobs
            .use_list(kind, Tier::Deep, vec![entry("a-large", "a")]);
    }
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_changed_paths(&["README.md"]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The build's diff is what touches the deep path.
    let built = |kind: JobKind| {
        if kind == JobKind::Build {
            world.git.set_changed_paths(&["yard/src/store/mod.rs"]);
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &built,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.config.deep_paths = vec!["yard/src/store".to_string()];

    drive_with(&world, &conductor, ticket);

    let raised = world.store.events(ticket).unwrap();
    assert!(raised.iter().any(|event| event.name == "tier.raised"));

    assert_eq!(
        model_of(&world, ticket, JobKind::Build).as_deref(),
        Some("a-medium")
    );
    assert_eq!(
        model_of(&world, ticket, JobKind::Fix).as_deref(),
        Some("a-large")
    );
}

/// A review skips an entry of the build's family and takes the next; a fix
/// takes the build's family when it is second on the list.
#[test]
fn a_review_skips_the_builds_family_and_a_fix_keeps_it() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-1", "a")]);
    let reviews = vec![entry("a-2", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Review, Tier::Normal, reviews);
    let fixes = vec![entry("c-1", "c"), entry("a-3", "a")];
    world.jobs.use_list(JobKind::Fix, Tier::Normal, fixes);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert_eq!(
        model_of(&world, ticket, JobKind::Review).as_deref(),
        Some("b-1")
    );
    assert_eq!(
        model_of(&world, ticket, JobKind::Fix).as_deref(),
        Some("a-3")
    );
    let events = world.store.events(ticket).unwrap();
    let skipped: Vec<_> = events
        .iter()
        .filter(|event| event.name == "job.model_picked")
        .map(|event| {
            (
                event.payload["model"].clone(),
                event.payload["skipped"].clone(),
            )
        })
        .collect();
    assert!(
        skipped.contains(&(
            serde_json::json!("b-1"),
            serde_json::json!([{"model": "a-2", "why": "family a wrote the change"}])
        )),
        "{skipped:?}"
    );
    assert!(
        skipped.contains(&(
            serde_json::json!("a-3"),
            serde_json::json!([{"model": "c-1", "why": "not the build's family a"}])
        )),
        "{skipped:?}"
    );
}

/// With no entry the family rules allow, the pass waits on `quota:<step>`
/// (models.md section 4; F-1210, F-1215), naming the families that wrote the
/// change: no park, and no job left unfinished.
#[test]
fn a_list_the_family_rules_leave_empty_is_a_wait_not_a_park() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-1", "a")]);
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("a-2", "a")]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive(&world, ticket);
    let Outcome::Wait {
        on: Wait::Quota(JobKind::Review, out),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(out, &["family a wrote the change".to_string()]);
    assert_eq!(holders_of(&world, "quota:review"), Some(vec![ticket]));
    let open = world.store.open_conditions().unwrap();
    assert_eq!(
        open[0].detail.as_deref(),
        Some(format!("Out: family a wrote the change ({ticket}).").as_str())
    );
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    let jobs = world.store.jobs(ticket).unwrap();
    assert!(jobs.iter().all(|job| job.state.is_some()), "{jobs:?}");
    assert!(
        !world
            .jobs
            .started()
            .iter()
            .any(|spec| spec.kind == JobKind::Review)
    );
}

/// An entry of `family` named `model` whose `harness` is `harness`.
fn on_harness(model: &str, family: &str, harness: &str) -> yard::ports::job_runner::live::Model {
    yard::ports::job_runner::live::Model {
        harness: Some(harness.to_string()),
        ..entry(model, family)
    }
}

/// move.md section 9: every job of a ticket marked `not-harness:<name>`,
/// its review included, skips that harness's entries; with none left the
/// ticket parks `host_fit`, the park naming the marks (models.md M6).
#[test]
fn a_not_harness_mark_keeps_every_job_off_that_harness_and_parks_with_none_left() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Build,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "fiber"),
            on_harness("b-1", "b", "codex"),
        ],
    );
    world.jobs.use_list(
        JobKind::Review,
        Tier::Normal,
        vec![
            on_harness("c-1", "c", "fiber"),
            on_harness("d-1", "d", "codex"),
        ],
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_not_harness(ticket, "fiber", false, "surveyor")
        .unwrap();

    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(
        model_of(&world, ticket, JobKind::Build).as_deref(),
        Some("b-1")
    );
    assert_eq!(
        model_of(&world, ticket, JobKind::Review).as_deref(),
        Some("d-1")
    );

    let both = world.ticket(TicketKind::Task, &[]);
    for harness in ["fiber", "codex"] {
        world
            .store
            .set_not_harness(both, harness, false, "surveyor")
            .unwrap();
    }
    let outcome = drive(&world, both);
    let Outcome::Park(report) = &outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::HostFit);
    assert!(
        report
            .seen
            .contains("a-1 (the ticket is marked not-harness:fiber)"),
        "{}",
        report.seen
    );
    assert!(world.record(both).contains(&"parked".to_string()));
    assert!(world.store.open_conditions().unwrap().is_empty());
}

/// models.md M6: a pass on a host that refuses one entry's harness, with the
/// ticket's marks passing over the rest, parks `host_fit`: the park names the
/// host and the harness, frees the ticket's lane, and opens no wait.
#[test]
fn a_pass_with_every_entry_refused_or_marked_off_parks_host_fit_and_frees_its_lane() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Build,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "claude"),
            on_harness("b-1", "b", "fiber"),
        ],
    );
    world.jobs.refuse_harness(&["claude"]);
    let lane = world.conductor("run@mac");
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_host_mark(ticket, Some("mac"), "surveyor")
        .unwrap();
    world
        .store
        .set_not_harness(ticket, "fiber", false, "surveyor")
        .unwrap();

    let outcome = drive_with(&world, &lane, ticket);
    let Outcome::Park(report) = &outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::HostFit);
    assert!(report.seen.contains("host mac"), "{}", report.seen);
    assert!(
        report
            .seen
            .contains("a-1 (this host refuses harness claude)"),
        "{}",
        report.seen
    );
    assert!(world.record(ticket).contains(&"parked".to_string()));
    assert!(!yard::dispatcher::takes_lane(&world.store, ticket).unwrap());
    assert!(world.store.open_conditions().unwrap().is_empty());
    let jobs = world.store.jobs(ticket).unwrap();
    assert!(jobs.iter().all(|job| job.state.is_some()), "{jobs:?}");
}

/// models.md M6: with one entry refused and the other out of quota, the
/// pass waits on quota: a mixed case is a section 4 wait, not a park.
#[test]
fn a_pass_with_one_entry_out_of_quota_and_the_rest_refused_waits() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Build,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "claude"),
            on_harness("b-1", "b", "fiber"),
        ],
    );
    world.jobs.refuse_harness(&["claude"]);
    world
        .store
        .quota_depleted("p-b", Timestamp(10_000_000))
        .unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = with_limits(&world).run(ticket).unwrap().outcome;
    assert!(
        matches!(
            &outcome,
            Outcome::Wait {
                on: Wait::Quota(JobKind::Build, _),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

/// A job a pass started on an entry and left with its inputs written, before
/// any supervisor took them, is discarded once the ticket is marked off that
/// entry's harness: the next pass reserves another job on an entry the mark
/// allows, not the saved order.
#[test]
fn a_saved_launch_order_on_a_harness_now_marked_off_is_discarded() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Questions,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "fiber"),
            on_harness("b-1", "b", "codex"),
        ],
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The pass picks a-1, writes its start, and dies before the runner
    // takes the job.
    world.jobs.fail_next_start(false);
    assert!(world.conductor("lane-a").run(ticket).is_err());
    let left = world.store.jobs(ticket).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].model.as_deref(), Some("a-1"));

    world
        .store
        .set_not_harness(ticket, "fiber", false, "surveyor")
        .unwrap();
    assert_eq!(world.run(ticket), done());
    let jobs = world.store.jobs(ticket).unwrap();
    assert_eq!(jobs[0].state, Some(JobState::Failed), "{jobs:?}");
    assert!(
        jobs[0]
            .log
            .as_deref()
            .is_some_and(|log| log.contains("discarded")),
        "{jobs:?}"
    );
    let questions: Vec<_> = jobs
        .iter()
        .filter(|job| job.kind == JobKind::Questions)
        .collect();
    assert_eq!(questions.len(), 2, "{jobs:?}");
    assert_ne!(questions[0].key, questions[1].key);
    assert_eq!(questions[1].model.as_deref(), Some("b-1"));
}

/// The saved order's entry may sit after the one the new pick takes: the
/// list is [codex, fiber]; a pass picks fiber while codex is marked off and
/// dies, then codex is cleared and fiber marked. The new pick takes codex and
/// passes over nothing before it, yet the saved fiber order is discarded.
#[test]
fn a_saved_launch_order_after_the_entry_now_chosen_is_discarded_when_marked_off() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Questions,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "codex"),
            on_harness("b-1", "b", "fiber"),
        ],
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_not_harness(ticket, "codex", false, "surveyor")
        .unwrap();
    world.jobs.fail_next_start(false);
    assert!(world.conductor("lane-a").run(ticket).is_err());
    let left = world.store.jobs(ticket).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].model.as_deref(), Some("b-1"));

    world
        .store
        .set_not_harness(ticket, "codex", true, "surveyor")
        .unwrap();
    world
        .store
        .set_not_harness(ticket, "fiber", false, "surveyor")
        .unwrap();
    assert_eq!(world.run(ticket), done());
    let jobs = world.store.jobs(ticket).unwrap();
    assert_eq!(jobs[0].state, Some(JobState::Failed), "{jobs:?}");
    assert!(
        jobs[0]
            .log
            .as_deref()
            .is_some_and(|log| log.contains("discarded")),
        "{jobs:?}"
    );
    let questions: Vec<_> = jobs
        .iter()
        .filter(|job| job.kind == JobKind::Questions)
        .collect();
    assert_eq!(questions.len(), 2, "{jobs:?}");
    assert_eq!(questions[1].model.as_deref(), Some("a-1"));
}

/// A mark set after the pass read the ticket's marks and before the job's
/// start is recorded is read again in the start's transaction: the job is not
/// started on the harness the mark bars; the next pick takes the other entry.
#[test]
fn a_mark_set_between_the_pick_and_the_start_keeps_the_job_off_that_harness() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Questions,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "fiber"),
            on_harness("b-1", "b", "codex"),
        ],
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    let marked = Cell::new(false);
    let before = |kind: JobKind| {
        if kind == JobKind::Questions && !marked.replace(true) {
            world
                .store
                .set_not_harness(ticket, "fiber", false, "surveyor")
                .unwrap();
        }
    };
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &before,
        die_at_start: &Cell::new(None),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert_eq!(conductor.run(ticket).unwrap(), done());
    assert!(marked.get());
    let jobs = world.store.jobs(ticket).unwrap();
    let questions: Vec<_> = jobs
        .iter()
        .filter(|job| job.kind == JobKind::Questions)
        .collect();
    assert_eq!(questions.len(), 2, "{jobs:?}");
    assert_eq!(questions[0].state, Some(JobState::Failed), "{jobs:?}");
    assert_eq!(questions[1].model.as_deref(), Some("b-1"));
    let started = world.jobs.started();
    let questions: Vec<_> = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Questions)
        .collect();
    assert_eq!(questions.len(), 1, "{questions:?}");
    assert_eq!(questions[0].not_harness, ["fiber"]);
}

/// A ticket at the CI wait on `c1`, its PR now conflicting with main.
fn conflicting_at_ci_wait(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    conflict_on(world, "c1");
    ticket
}

/// GitHub shows PR 1 at `head`, conflicting with main and so with no checks.
fn conflict_on(world: &World, head: &str) {
    let mut snapshot = FakeGitHub::snapshot(&sha(head), CheckState::Pending);
    snapshot.checks.clear();
    snapshot.mergeable = Mergeable::Conflicting;
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
}

#[test]
fn a_pr_that_conflicts_at_the_ci_wait_gets_main_merged_and_ships_the_new_head() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let before = world.record(ticket).len();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    // GitHub still shows c1 after the push of the merge: a wait.
    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        world.record(ticket)[before..],
        ["wait_ci.merged_main", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);

    let green = FakeGitHub::snapshot(&sha("m1"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
}

#[test]
fn a_merge_of_main_made_by_a_pass_that_died_is_recorded_once_and_shipped() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let before = world.record(ticket).len();
    // The pass merged main as m1 and died before its event: git now says
    // there is nothing to merge.
    world.git.merge_main_by_hand(sha("m1"));

    world.run(ticket);
    assert_eq!(
        world.record(ticket)[before..],
        ["wait_ci.merged_main", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
}

/// Merging main conflicts in `src/widget.rs`, against main commit `main1`.
fn conflict_in_widget(world: &World) {
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    });
}

/// The names in the record from `merge.repair_started` on.
fn from_repair(world: &World, ticket: TicketId) -> Vec<String> {
    let record = world.record(ticket);
    let start = record
        .iter()
        .position(|name| name == "merge.repair_started")
        .expect("a merge.repair_started");
    record[start..].to_vec()
}

#[test]
fn a_conflict_merging_main_at_the_ci_wait_is_repaired_by_a_fix_job_and_the_ticket_merges() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);

    // The fix job finishes the merge as c2; it is checked and pushed, and
    // GitHub still shows c1: a wait.
    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert_eq!(
        fixes[0].conflict,
        Some(MergeConflict {
            main: sha("main1"),
            files: vec!["src/widget.rs".to_string()],
        })
    );
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["main"], "main1");
    assert_eq!(repaired.payload["commit"], "c2");
    assert_eq!(
        repaired.payload["files"],
        serde_json::json!(["src/widget.rs"])
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);

    // The PR body says which review rule applies to the repaired head: set
    // at the repair, and again at the push that follows.
    let bodies = world.github.bodies();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert_eq!(bodies[0], bodies[1]);
    assert_eq!(bodies[0].0, PrNumber(1));
    assert!(
        bodies[0].1.starts_with("It should hold three items."),
        "{}",
        bodies[0].1
    );
    assert!(bodies[0].1.contains("src/widget.rs"), "{}", bodies[0].1);
    assert!(
        bodies[0]
            .1
            .contains("one review of the resolution reads it on c2"),
        "{}",
        bodies[0].1
    );

    let green = FakeGitHub::snapshot(&sha("c2"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
}

#[test]
fn a_repair_that_commits_no_merge_parks_with_the_worktree_as_it_was() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NoCommit);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::WaitCi);
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(
        report.seen.contains("the repair left uncommitted changes"),
        "{}",
        report.seen
    );
    assert!(!world.git.merging());
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("c1")
    );
    assert_eq!(
        from_repair(&world, ticket),
        ["merge.repair_started", "parked"]
    );
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A repair may merge a later main than the one asked for: the head is a
/// merge of the head before and a main that holds the one asked for, so it
/// is accepted, and the main it merged is the one recorded (D-399-1).
#[test]
fn a_repair_that_merges_a_newer_main_is_accepted_and_records_the_main_it_merged() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NewerMain);

    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );
    let events = world.store.events(ticket).unwrap();
    let started = events
        .iter()
        .find(|e| e.name == "merge.repair_started")
        .unwrap();
    assert_eq!(started.payload["main"], "main1");
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["main"], "main1+1");
    assert_eq!(repaired.payload["commit"], "c2");
    let head = sha("c2");
    let parents = world.git.parents(&world.worktree(ticket), &head).unwrap();
    assert_eq!(parents, [sha("c1"), sha("main1+1")]);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);

    // The PR body's note names the main merged, not the one asked for.
    let bodies = world.github.bodies();
    assert!(
        bodies[0]
            .1
            .contains("- main main1+1, conflicted in src/widget.rs"),
        "{}",
        bodies[0].1
    );

    let green = FakeGitHub::snapshot(&sha("c2"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
}

/// The newer main need not still be in main's history: a main force-pushed
/// while the repair ran leaves the merged commit off it, and the repair that
/// contains the requested main is still accepted.
#[test]
fn a_repair_that_merges_a_newer_main_no_longer_in_main_is_accepted() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NewerMainOffMain);

    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                ..
            }
        ),
        "{report:?}"
    );
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["main"], "main1+1");
}

/// A repair that merges a main older than the one asked for is refused: the
/// branch would still lack the main it conflicted with.
#[test]
fn a_repair_that_merges_an_older_main_parks_with_the_worktree_as_it_was() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::OlderMain);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(
        report.seen.starts_with(
            "merging main main1 conflicts in src/widget.rs, and the repair made no merge \
             commit: the head c2 is not a merge commit of c1 and main1 or a later main"
        ),
        "{}",
        report.seen
    );
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("c1")
    );
    assert_eq!(
        from_repair(&world, ticket),
        ["merge.repair_started", "parked"]
    );
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A repaired merge that fails the local check sends the lane's last build
/// back once, its own grant; a failure after that parks as the merge's
/// (D-241-1).
#[test]
fn a_repaired_merge_that_fails_the_local_check_twice_parks_as_a_merge_conflict() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(
        report
            .seen
            .contains("the repaired merge fails the local check"),
        "{}",
        report.seen
    );
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.failed",
            "check.repaired",
            "parked"
        ]
    );
    // The fix job is the merge's; the build answers for the merged tree.
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A ruling on that park merges current main on top of the repaired merge:
/// a conflict goes to the merge repair, with the ruling and the park it
/// answers in its brief, not a rerun of the check (D-239-1).
#[test]
fn a_ruling_on_a_repaired_merge_that_fails_the_check_repairs_a_merge_of_current_main() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    // The merge's own grant sends the build back once; the second failure parks.
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    let park = last_park_seq(&world, ticket);
    let repaired = world.git.current_head(&world.worktree(ticket)).unwrap();
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main2"),
        paths: vec!["src/widget.rs".to_string()],
    });
    let name = unpark_ruling(&world, ticket, "merge current main and keep both changes");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 5],
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done"
        ],
        "{record:?}"
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    let repair = &fixes[1];
    assert_eq!(
        repair.conflict,
        Some(MergeConflict {
            main: sha("main2"),
            files: vec!["src/widget.rs".to_string()],
        })
    );
    assert!(
        repair
            .brief
            .contains("merge current main and keep both changes"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `merge_conflict`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
    // Main went on top of the earlier repaired merge: no reset.
    let events = world.store.events(ticket).unwrap();
    let second = events
        .iter()
        .rev()
        .find(|e| e.name == "merge.repaired")
        .unwrap();
    assert_ne!(second.payload["commit"], serde_json::json!(repaired.0));
    assert_eq!(second.payload["main"], "main2");
}

/// A ruling's merge of main that finds main already in the branch has
/// nothing to merge: the check repair starts on the branch as it stands, with
/// the ruling and the park it answers in its brief, as for a check-step
/// `job_failed` park (D-239-2). It is no new park and no bare rerun.
#[test]
fn a_ruling_on_a_repaired_merge_with_main_already_merged_starts_the_check_repair() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    // The merge's own grant sends the build back once; the second failure parks.
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    let park = last_park_seq(&world, ticket);
    world.git.set_merge_main(MergeMain::UpToDate);
    let name = unpark_ruling(&world, ticket, "merge current main");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.repaired", "{record:?}");
    // The merge's fix job is the only fix; the grant and the repair go to the
    // build that answers for the merged tree.
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(
        builds.len(),
        3,
        "the build, the grant, then the check repair"
    );
    let repair = &builds[2];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge current main"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `merge_conflict`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
    // The repair came before any further check: the three earlier checks (the
    // two failures and the one on the grant's rebuilt head), and the one that
    // follows the repair.
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 4);
}

/// A `merge_conflict` park on a head no check has run on: the park of a merge
/// repair that failed, with a commit by hand since.
fn conflict_park_on_an_unchecked_head(world: &World) -> (TicketId, i64) {
    let ticket = conflicting_at_ci_wait(world);
    world.git.set_merge_main(MergeMain::UpToDate);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    let park = last_park_seq(world, ticket);
    let commit = world.git.current_head(&world.worktree(ticket)).unwrap();
    append(world, ticket, &Event::WorktreeMoved { commit });
    (ticket, park)
}

/// A `merge_conflict` park with no failed check on the head: a ruling whose
/// merge of main finds main already in the branch runs the check first, and
/// its failure starts the check repair with the ruling in its brief (P-600).
#[test]
fn a_ruling_on_a_conflict_park_with_no_failed_check_runs_the_check_then_repairs_its_failure() {
    let world = World::new();
    let (ticket, park) = conflict_park_on_an_unchecked_head(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let name = unpark_ruling(&world, ticket, "merge current main");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.failed", "check.repaired"],
        "{record:?}"
    );
    let repair = &jobs_of(&world, JobKind::Fix)[0];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge current main"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `merge_conflict`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
}

/// The same park, and the check passes: no repair starts and the ticket goes
/// on to the next step.
#[test]
fn a_ruling_on_a_conflict_park_with_no_failed_check_goes_on_when_the_check_passes() {
    let world = World::new();
    let (ticket, _) = conflict_park_on_an_unchecked_head(&world);
    unpark_ruling(&world, ticket, "merge current main");

    let report = world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.done", "{record:?}");
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::StaleConflict,
                ..
            }
        ),
        "{:?}",
        report.outcome
    );
}

/// A `merge_conflict` park on a head the local check passed on, with main
/// already in the branch.
fn conflict_park_on_a_checked_head(world: &World) -> TicketId {
    let ticket = conflicting_at_ci_wait(world);
    world.git.set_merge_main(MergeMain::UpToDate);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert_eq!(jobs_of(world, JobKind::Check).len(), 1);
    ticket
}

/// The head's check passed: a ruling does not park again. The check runs
/// again first, and a pass goes on to the next step (D-239-4, D-244-1).
#[test]
fn a_ruling_on_a_conflict_park_whose_head_passed_the_check_reruns_the_check() {
    let world = World::new();
    let ticket = conflict_park_on_a_checked_head(&world);
    unpark_ruling(&world, ticket, "merge current main");

    let report = world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.done", "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    // GitHub still reads the PR as conflicting: waited on, not parked on.
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::StaleConflict,
                ..
            }
        ),
        "{:?}",
        report.outcome
    );
}

/// The same park, and the rerun check fails: the check repair starts with the
/// ruling and the park in its brief (D-239-4, D-244-1).
#[test]
fn a_ruling_on_a_conflict_park_whose_head_passed_the_check_repairs_a_failed_rerun() {
    let world = World::new();
    let ticket = conflict_park_on_a_checked_head(&world);
    let park = last_park_seq(&world, ticket);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let name = unpark_ruling(&world, ticket, "merge current main");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.failed", "check.repaired"],
        "{record:?}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2, "the build, then its check repair");
    let repair = &builds[1];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge current main"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `merge_conflict`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
}

/// The same park, unparked with no ruling: unchanged. No check runs, and
/// GitHub's conflict with main already merged parks again.
#[test]
fn a_plain_unpark_on_a_conflict_park_whose_head_passed_the_check_is_unchanged() {
    let world = World::new();
    let ticket = conflict_park_on_a_checked_head(&world);
    unpark(&world, ticket);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(
        report
            .seen
            .contains("main is already merged into the branch"),
        "{}",
        report.seen
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
}

/// A plain unpark of a check repair that changed nothing reruns the check; the
/// rerun fails and parks; a ruling then starts the check repair, with the
/// ruling and that park in its brief, not a third bare check.
#[test]
fn a_ruling_after_a_plain_unpark_whose_rerun_failed_starts_the_check_repair() {
    let world = World::new();
    let ticket = unparked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("the rerun fails and parks");
    };
    let park = last_park_seq(&world, ticket);
    let name = unpark_ruling(&world, ticket, "merge origin/main into the branch");

    world.run(ticket);

    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 3, "build, repair, ruled repair");
    let repair = &builds[2];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge origin/main into the branch"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `job_failed`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
    let record = world.record(ticket);
    let unparked = record.iter().rposition(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.repaired", "{record:?}");
}

/// A plain unpark of that park reruns the check on the repaired merge.
#[test]
fn a_plain_unpark_of_a_repaired_merge_that_fails_the_check_reruns_the_check() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    // The merge's own grant sends the build back once; the second failure parks.
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    unpark(&world, ticket);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.done", "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

#[test]
fn a_repaired_merge_whose_failed_tests_the_base_shares_parks_whatever_base_ci_shows() {
    for base in [BaseCi::Green, BaseCi::Red, BaseCi::Pending] {
        let world = World::new();
        world.github.set_base(base);
        let ticket = conflicting_at_ci_wait(&world);
        conflict_in_widget(&world);
        for _ in 0..2 {
            let output = local_failure(&["widgets::holds_three"], &["widgets::holds_three"]);
            world.jobs.script(JobKind::Check, JobState::Failed, output);
        }

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::Check);
        assert_eq!(report.reason, ParkReason::MergeConflict);
        assert!(
            report
                .seen
                .contains("the repaired merge fails the local check"),
            "{}",
            report.seen
        );
        assert_eq!(
            from_repair(&world, ticket),
            [
                "merge.repair_started",
                "merge.repaired",
                "merge.resolved",
                "check.failed",
                "check.repaired",
                "parked"
            ]
        );
        assert!(
            world
                .store
                .list_tickets()
                .unwrap()
                .iter()
                .all(|t| !t.title.starts_with("Host fails"))
        );
    }
}

#[test]
fn a_restart_while_the_retry_of_a_refused_merge_repair_runs_waits_on_the_retry() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    refused(&world, JobKind::Fix);
    let fixes = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Fix {
            fixes.set(fixes.get() + 1);
            if fixes.get() == 2 {
                return Err(died());
            }
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert!(conductor.run(ticket).is_err());
    assert_eq!(retries(&world, ticket).len(), 1);
    assert!(world.git.merging());

    // The next pass waits on the retry, not on the refused first job, and
    // judges what the retry left.
    world.run(ticket);
    assert_eq!(count(&world, JobKind::Fix), 2);
    let record = from_repair(&world, ticket);
    assert!(record.contains(&"merge.repaired".to_string()), "{record:?}");
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
}

#[test]
fn a_pass_that_died_while_the_merge_repair_ran_waits_on_that_job_and_starts_no_second() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    let started = |kind| match kind {
        JobKind::Fix => Err(died()),
        _ => Ok(()),
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert!(conductor.run(ticket).is_err());
    assert_eq!(from_repair(&world, ticket), ["merge.repair_started"]);
    assert!(world.git.merging());

    // yardd starts again: the next pass finds the job and waits on it.
    world.run(ticket);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    let fixes: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 1);
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["job"], fixes[0].id.0);
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );
}

/// A yardd whose one build slot is taken by another job, so a build or check
/// starts only by queueing in the real gate.
struct FullHost {
    shared: yard::service::Shared,
    starts: yard::service::gate::Starts,
}

impl FullHost {
    fn new() -> FullHost {
        let shared = yard::service::Shared::new(1);
        // Another ticket's job holds the host's one job slot: a build or
        // fix job takes a job slot, not a build slot (D-178-2).
        let slots = shared.slots("test-host");
        slots.set_job_caps(Some(1), Some(1));
        let other = yard::service::gate::JobAsk {
            ticket: None,
            repo: "example/other".to_string(),
            fix: false,
        };
        slots.reserve_job("other-ticket-job", None, other);
        FullHost {
            shared,
            starts: Default::default(),
        }
    }

    /// A pass over `ticket` through the gate on this host's slots. The queue
    /// bound is short, so a start that finds the slot taken ends the pass as
    /// a wait.
    fn run(&self, world: &World, ticket: TicketId) -> Result<Report, ConductorError> {
        let slots = self.shared.slots("test-host");
        let gate = yard::service::gate::Gated {
            jobs: &world.jobs,
            slots: &slots,
            review_slots: None,
            starts: &self.starts,
            apply_caps: &|| Ok(()),
            clear: &|| {},
            need: &|_| yard::service::gate::Need::default(),
            store: &world.store,
            holder: "lane-a",
            lease: LEASE,
            queue: Duration::from_millis(1),
            retry: Duration::from_secs(30),
            spend_factor: yard::config::Limits::DEFAULT.spend_factor,
        };
        world.conductor_over("lane-a", &gate).run(ticket)
    }
}

/// yardd starts again, through the step its `main` runs: the unfinished jobs
/// the runner has no job for are ended as not started, and the slots begin
/// empty. The config names the one local host the passes run on.
fn restart_yardd(world: &World) -> FullHost {
    let text = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace("lane-host", "test-host");
    let config = yard::config::Config::parse(&text, &world.passes).unwrap();
    assert!(!config.remote("test-host"));
    let shared = yard::service::Shared::new(1);
    yard::service::reserve_at_start(&config, &world.store, &shared, &|| Ok(&world.jobs)).unwrap();
    FullHost {
        shared,
        starts: Default::default(),
    }
}

/// The jobs of `kind` on `ticket`, oldest first.
fn rows_of(world: &World, ticket: TicketId, kind: JobKind) -> Vec<yard::store::Job> {
    let rows = world.store.jobs(ticket).unwrap();
    rows.into_iter().filter(|job| job.kind == kind).collect()
}

#[test]
fn a_merge_repair_that_never_started_before_a_restart_runs_again_and_does_not_park() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);

    // The repair is queued in the gate behind a full slot; the runner never
    // starts it.
    let full = FullHost::new();
    let report = full.run(&world, ticket).unwrap();
    assert!(
        matches!(report.outcome, Outcome::Wait { .. }),
        "{:?}",
        report.outcome
    );
    assert_eq!(count(&world, JobKind::Fix), 0);
    assert_eq!(from_repair(&world, ticket), ["merge.repair_started"]);
    assert!(world.git.merging());
    assert_eq!(rows_of(&world, ticket, JobKind::Fix).len(), 1);

    let restarted = restart_yardd(&world);
    let ended = rows_of(&world, ticket, JobKind::Fix);
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].state, Some(JobState::Failed));
    assert!(ended[0].never_started(), "{:?}", ended[0].log);

    // The next pass runs the repair, and judges the job that ran.
    restarted.run(&world, ticket).unwrap();
    assert_eq!(count(&world, JobKind::Fix), 1);
    let fixes = rows_of(&world, ticket, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    let record = from_repair(&world, ticket);
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["job"], fixes[1].id.0);
}

#[test]
fn a_build_that_never_started_before_a_restart_runs_again_and_does_not_park() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    let full = FullHost::new();
    let report = full.run(&world, ticket).unwrap();
    assert!(
        matches!(report.outcome, Outcome::Wait { .. }),
        "{:?}",
        report.outcome
    );
    assert_eq!(count(&world, JobKind::Build), 0);
    // A build held for a job slot records no job (D-178-2: it waits for a
    // job slot, not a build slot), so the restart has none to end.
    assert_eq!(rows_of(&world, ticket, JobKind::Build).len(), 0);
    let restarted = restart_yardd(&world);
    assert_eq!(rows_of(&world, ticket, JobKind::Build).len(), 0);

    assert_eq!(restarted.run(&world, ticket).unwrap(), done());
    assert_eq!(count(&world, JobKind::Build), 1);
    assert_eq!(rows_of(&world, ticket, JobKind::Build).len(), 1);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

#[test]
fn a_merge_of_main_that_conflicts_three_times_gets_three_repairs_and_no_park() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    for n in 1..=3 {
        // Each conflict is against a newer main.
        conflict_against(&world, n);
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        assert!(!world.git.merging());
        let head = world.git.current_head(&world.worktree(ticket)).unwrap();
        assert_eq!(world.git.pushed().last(), Some(&head));
        conflict_on(&world, &head.0);
    }
    assert_eq!(times(&world, ticket, "merge.repair_started"), 3);
    assert_eq!(times(&world, ticket, "merge.repaired"), 3);
    assert_eq!(times(&world, ticket, "parked"), 0);
    let mains: Vec<_> = jobs_of(&world, JobKind::Fix)
        .iter()
        .map(|job| job.conflict.as_ref().unwrap().main.clone())
        .collect();
    assert_eq!(mains, [sha("main1"), sha("main2"), sha("main3")]);
}

#[test]
fn a_conflict_after_two_clean_merges_of_main_is_still_repaired() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    for (merge, head) in [("m1", "m1"), ("m2", "m2")] {
        world.git.set_merge_main(MergeMain::Merged(sha(merge)));
        world.run(ticket);
        conflict_on(&world, head);
    }
    conflict_in_widget(&world);

    world.run(ticket);
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed().len(), 4);
}

#[test]
fn three_clean_merges_of_main_in_a_row_park_nothing() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    for head in ["m1", "m2", "m3"] {
        world.git.set_merge_main(MergeMain::Merged(sha(head)));
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        conflict_on(&world, head);
    }
    assert_eq!(
        world.git.pushed(),
        [sha("c1"), sha("m1"), sha("m2"), sha("m3")]
    );
    assert_eq!(times(&world, ticket, "wait_ci.merged_main"), 3);
    assert_eq!(times(&world, ticket, "parked"), 0);
}

#[test]
fn a_resolution_in_the_worktree_after_a_failed_repair_parked_is_adopted() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NoCommit);
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    let before = world.record(ticket).len();
    // A lane agent merges main by hand as r1 and does not push: GitHub still
    // shows c1 conflicting, and git has nothing left to merge.
    world.git.set_merge_main(MergeMain::UpToDate);
    world.git.merge_main_by_hand(sha("r1"));

    world.run(ticket);
    assert_eq!(
        world.record(ticket)[before..],
        ["wait_ci.merged_main", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed().last(), Some(&sha("r1")));
}

/// A ticket whose one finding was fixed as c2, with GitHub showing c2 green
/// and then, once the verify starts, conflicting with main: the conflict is
/// first seen at the merge step. `merge` is what merging main then gives.
fn conflicting_at_merge(world: &World, merge: MergeMain) -> (TicketId, Report) {
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(world);
    // The first pass stops at the CI wait on the fix: GitHub still shows c1.
    world.run(ticket);
    let green = FakeGitHub::snapshot(&sha("c2"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green.clone()).unwrap();
    world.git.set_merge_main(merge);

    let started = |kind| {
        if kind == JobKind::Verify {
            let conflicting = PrSnapshot {
                mergeable: Mergeable::Conflicting,
                ..green.clone()
            };
            world.github.set_pr(PrNumber(1), conflicting)?;
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    (ticket, conductor.run(ticket).unwrap())
}

#[test]
fn a_pr_that_conflicts_at_the_merge_step_gets_main_merged_and_merges_with_no_new_review() {
    let world = World::new();
    let (ticket, report) = conflicting_at_merge(&world, MergeMain::Merged(sha("m1")));

    // GitHub still shows c2 after the push of the merge: a wait.
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    let green = FakeGitHub::snapshot(&sha("m1"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let verified = record
        .iter()
        .position(|name| name == "verify.done")
        .unwrap();
    assert_eq!(
        record[verified..],
        [
            "verify.done",
            "wait_ci.merged_main",
            "check.done",
            "push.done",
            "wait_ci.done",
            "merge.done",
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done",
        ]
    );
    // One review of each kind and one verify, all before the merge of main.
    let kinds = world.job_kinds();
    let count = |kind| kinds.iter().filter(|seen| **seen == kind).count();
    assert_eq!(count(JobKind::Review), 1);
    assert_eq!(count(JobKind::Verify), 1);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2"), sha("m1")]);
    assert_eq!(
        world.github.statuses(),
        [(sha("m1"), ReviewStatus::Approved)]
    );
}

#[test]
fn a_conflict_at_the_merge_step_is_repaired_and_one_review_reads_the_resolution() {
    let world = World::new();
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    let (ticket, report) = conflicting_at_merge(&world, conflict);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );

    let green = FakeGitHub::snapshot(&sha("c3"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(
        from_repair(&world, ticket)[5..8],
        ["wait_ci.done", "review.done", "merge.done"]
    );
    // A model wrote the merge: one review of its resolution, on the review
    // brief for merges, and the code and behaviour reviews stand (D-52-1).
    let kinds = world.job_kinds();
    let count = |kind| kinds.iter().filter(|seen| **seen == kind).count();
    assert_eq!(count(JobKind::Review), 2);
    assert_eq!(count(JobKind::Behaviour), 1);
    let reviews = jobs_of(&world, JobKind::Review);
    let section = reviews[1].merge_review.as_deref().unwrap();
    assert!(section.contains("`src/widget.rs`"), "{section}");
    assert!(section.contains("c3"), "{section}");
    // The title is in the brief, once, and not in the section.
    let title = world.store.ticket(ticket).unwrap().title;
    assert!(!section.contains(&title), "{section}");
    assert!(reviews[1].brief.contains(&title), "{}", reviews[1].brief);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2"), sha("c3")]);
}

#[test]
fn a_repair_at_the_merge_step_that_leaves_markers_parks_and_a_resolution_in_the_worktree_is_adopted()
 {
    let world = World::new();
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    world.git.set_repair(FakeRepair::Markers);
    let (ticket, report) = conflicting_at_merge(&world, conflict);

    let Outcome::Park(report) = report.outcome else {
        panic!("expected a park, got {report:?}");
    };
    assert_eq!(report.step, Step::Merge);
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert_eq!(
        report.seen,
        "merging main main1 conflicts in src/widget.rs, and the repair left conflict markers \
         in src/widget.rs"
    );
    // The merge commit the job left is dropped: the worktree is at c2.
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("c2")
    );
    assert!(
        !world
            .record(ticket)
            .contains(&"wait_ci.merged_main".to_string())
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);

    // A lane resolves the conflict in the worktree as r1 and unparks: the
    // conductor adopts r1 as the merge of main and ships it.
    world.git.set_merge_main(MergeMain::UpToDate);
    world.git.merge_main_by_hand(sha("r1"));
    let by = serde_json::json!({ "by": "lane" });
    world.store.append_event(ticket, "unparked", &by).unwrap();
    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                ..
            }
        ),
        "{report:?}"
    );
    let record = world.record(ticket);
    assert_eq!(
        record[record.len() - 3..],
        ["wait_ci.merged_main", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2"), sha("r1")]);

    let green = FakeGitHub::snapshot(&sha("r1"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(
        world
            .job_kinds()
            .iter()
            .filter(|kind| **kind == JobKind::Verify)
            .count(),
        1
    );
}

#[test]
fn a_head_someone_else_pushed_parks_as_head_moved_and_the_pushed_head_resumes_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The PR opens on the pushed commit, c1, with its checks still running.
    world.github.open_with(CheckState::Pending);
    let waiting = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, waiting);

    // Someone pushes c2 to the branch, a commit on top of c1. GitHub shows it.
    let outside = world.git.commit_from_outside();
    assert_eq!(outside, sha("c2"));
    let shows = FakeGitHub::snapshot(&outside, CheckState::Passed);
    world.github.set_pr(PrNumber(1), shows).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::WaitCi);
    assert_eq!(report.reason, ParkReason::HeadMoved);
    assert!(report.seen.contains("c2"), "{}", report.seen);
    assert!(report.seen.contains("c1"), "{}", report.seen);
    assert_eq!(world.record(ticket).last().unwrap(), "parked");

    // The conductor neither pushed nor merged over the outside commit.
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert!(world.github.statuses().is_empty());

    // The head goes back to the pushed commit: the same ticket carries on.
    let back = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), back).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

#[test]
fn a_moved_head_on_a_conflicting_pr_parks_before_main_is_merged() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let outside = world.git.commit_from_outside();
    conflict_on(&world, &outside.0);
    // Were main merged, it would push m1.
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::WaitCi);
    assert_eq!(report.reason, ParkReason::HeadMoved);
    let record = world.record(ticket);
    assert!(!record.contains(&"wait_ci.merged_main".to_string()));
    assert!(!record.contains(&"wait_ci.rerun".to_string()));
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// Run one ticket to done with `deep_paths` as the repo's deep prefixes.
fn run_with_deep_paths(world: &World, ticket: TicketId, deep_paths: &[&str]) -> Report {
    try_run_with_deep_paths(world, ticket, deep_paths).unwrap()
}

fn try_run_with_deep_paths(
    world: &World,
    ticket: TicketId,
    deep_paths: &[&str],
) -> Result<Report, ConductorError> {
    let conductor = Conductor {
        fresh: None,
        store: &world.store,
        github: &world.github,
        jobs: &world.jobs,
        git: &world.git,
        config: Config {
            merge_check: None,
            migrations: None,
            quota: Default::default(),
            models: Default::default(),
            holder: "lane-a".to_string(),
            host: "test-host".to_string(),
            lease: LEASE,
            passes: world.passes.clone(),
            deep_paths: deep_paths.iter().map(|path| path.to_string()).collect(),
            ci_start: CI_START,
            required_checks: Vec::new(),
            main_checks: Vec::new(),
            waits: Default::default(),
            environment_hints: Vec::new(),
            docs: Default::default(),
            merge: Default::default(),
            receipt_days: 0,
            merge_lock_lease: std::time::Duration::from_secs(60),
            pull_requests: Default::default(),
            check_timeout: std::time::Duration::from_secs(1800),
            pipelines: Default::default(),
            pr_template: Default::default(),
            briefs: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("briefs")
                .into(),
            title_max: 80,
            dispatch_stop_after: 5,
            failed_test_pattern: None,
            second_review: None,
            limits: Default::default(),
        },
    };
    conductor.run(ticket)
}

/// A ticket a `--direct`-style runner has taken to review: its jobs give no
/// review, verify or diagnose result, so the run stopped there (D-474-1).
fn direct_at_review(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.unread(&[
        JobKind::Diagnose,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Verify,
    ]);
    let stopped = world.conductor("lane-a").run(ticket);
    assert!(
        matches!(
            stopped,
            Err(ConductorError::NeedsYardd {
                step: Step::Review,
                ..
            })
        ),
        "{stopped:?}"
    );
    ticket
}

fn assert_needs_yardd_at_review(result: Result<Report, ConductorError>) {
    assert!(
        matches!(
            result,
            Err(ConductorError::NeedsYardd {
                step: Step::Review,
                ..
            })
        ),
        "{result:?}"
    );
}

#[test]
fn a_direct_run_at_review_with_a_worktree_to_reroot_leaves_the_record_as_it_is() {
    let world = World::new();
    let ticket = direct_at_review(&world);
    let before = world.store.events(ticket).unwrap();
    let started = world.jobs.started().len();
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    world.git.locate_next(Located::Rerooted {
        worktree: Worktree {
            path: "/elsewhere/worktrees/example/widgets/t-1".into(),
            branch: recorded.branch,
        },
        commit: sha("c9"),
    });

    assert_needs_yardd_at_review(world.conductor("lane-a").run(ticket));

    assert_eq!(world.store.events(ticket).unwrap(), before);
    assert_eq!(world.jobs.started().len(), started);
}

#[test]
fn a_direct_run_at_review_with_no_worktree_to_find_does_not_park() {
    let world = World::new();
    let ticket = direct_at_review(&world);
    let before = world.store.events(ticket).unwrap();
    world.git.locate_next(Located::Missing);

    assert_needs_yardd_at_review(world.conductor("lane-a").run(ticket));

    assert_eq!(world.store.events(ticket).unwrap(), before);
}

#[test]
fn a_direct_run_at_review_under_a_deep_path_does_not_raise_the_tier() {
    let world = World::new();
    let ticket = direct_at_review(&world);
    let before = world.store.events(ticket).unwrap();
    world.git.set_changed_paths(&["yard/src/store/mod.rs"]);

    assert_needs_yardd_at_review(try_run_with_deep_paths(&world, ticket, &["yard/src/store"]));

    assert_eq!(world.store.events(ticket).unwrap(), before);
}

#[test]
fn a_diff_under_a_deep_path_raises_the_tier_once_and_its_reviews_run_deep() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_changed_paths(&["yard/src/store/mod.rs", "README.md"]);

    assert_eq!(
        run_with_deep_paths(&world, ticket, &["yard/src/store"]),
        done()
    );

    let raises: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "tier.raised")
        .collect();
    assert_eq!(raises.len(), 1);
    assert_eq!(
        raises[0].payload,
        serde_json::json!({"to": "deep", "paths": ["yard/src/store/mod.rs", "README.md"]})
    );
    let specs = world.jobs.started();
    for spec in &specs {
        if matches!(spec.kind, JobKind::Review | JobKind::Behaviour) {
            assert_eq!(spec.tier, Tier::Deep, "{}", spec.kind);
        }
    }
    assert!(specs.iter().any(|spec| spec.kind == JobKind::Behaviour));
}

#[test]
fn a_diff_outside_the_deep_paths_keeps_the_set_tier_and_records_no_raise() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_changed_paths(&["yard/src/storefront.rs"]);

    assert_eq!(
        run_with_deep_paths(&world, ticket, &["yard/src/store"]),
        done()
    );

    assert!(
        !world
            .record(ticket)
            .iter()
            .any(|name| name == "tier.raised")
    );
    assert!(
        world
            .jobs
            .started()
            .iter()
            .all(|spec| spec.tier == Tier::Normal)
    );
}

#[test]
fn a_tier_set_while_the_build_runs_is_the_tier_of_the_reviews_after_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_changed_paths(&["README.md"]);
    let set_deep = |kind: JobKind| {
        if kind == JobKind::Build {
            world
                .store
                .set_tier(ticket, Tier::Deep, "surveyor")
                .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &set_deep,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    let mut outcome = conductor.run(ticket).unwrap().outcome;
    for _ in 0..10 {
        let Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
            ..
        } = &outcome
        else {
            break;
        };
        let green = FakeGitHub::snapshot(pushed, CheckState::Passed);
        world.github.set_pr(PrNumber(1), green).unwrap();
        outcome = conductor.run(ticket).unwrap().outcome;
    }

    let specs = world.jobs.started();
    let build = specs
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    assert_eq!(build.tier, Tier::Normal);
    let reviews: Vec<_> = specs
        .iter()
        .filter(|spec| matches!(spec.kind, JobKind::Review | JobKind::Behaviour))
        .collect();
    assert!(!reviews.is_empty(), "{outcome:?}");
    for spec in reviews {
        assert_eq!(spec.tier, Tier::Deep, "{}", spec.kind);
    }
}

fn unpark(world: &World, ticket: TicketId) {
    let by = "lane".to_string();
    append(
        world,
        ticket,
        &Event::Unparked {
            by,
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        },
    );
}

/// The commits the ticket's `check.done` records name, oldest first.
fn checked(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .filter(|event| event.name == "check.done")
        .map(|event| event.payload["commit"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_commit_made_in_the_worktree_after_a_parked_check_is_checked_and_pushed_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);

    // A person repairs the branch with a commit in the worktree and unparks.
    world.git.set_head(sha("h1"));
    unpark(&world, ticket);
    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let moved = record.iter().position(|name| name == "worktree.moved");
    let moved = moved.unwrap();
    assert_eq!(
        record[moved..moved + 3],
        ["worktree.moved", "check.done", "push.done"]
    );
    assert_eq!(checked(&world, ticket), ["h1"]);
    assert_eq!(world.git.pushed(), [sha("h1")]);
}

#[test]
fn a_commit_made_while_the_check_runs_is_not_recorded_as_checked() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let moved = Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Check && !moved.replace(true) {
            world.git.set_head(sha("h1"));
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert_eq!(conductor.run(ticket).unwrap(), done());

    // The first check ran on c1 and saw the head move: only the second, on
    // h1, is recorded, and only h1 is pushed.
    let kinds = world.job_kinds();
    let checks = kinds.iter().filter(|kind| **kind == JobKind::Check).count();
    assert_eq!(checks, 2);
    assert_eq!(checked(&world, ticket), ["h1"]);
    assert_eq!(world.git.pushed(), [sha("h1")]);
}

#[test]
fn a_check_left_behind_on_an_earlier_commit_is_discarded_and_the_new_head_checked() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    // A check started on A, then the conductor died with its job unfinished
    // in the store while the detached check ran on. Someone commits B.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let stale = world.store.new_job(run, ticket, JobKind::Check).unwrap();
    world.store.set_job_commit(stale.id, &sha("A")).unwrap();
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: world.worktree(ticket).path,
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    let handle = world.jobs.start(&stale.key, &spec).unwrap();
    world.store.set_job_handle(stale.id, &handle.0).unwrap();
    world.git.set_head(sha("B"));
    // t-456: the job it discards keeps what its runner reports it used.
    let usage = yard::ports::job_runner::Usage {
        input_tokens: Some(10),
        cost_usd: Some(0.5),
        cost_estimated: Some(false),
        harness: Some("claude".to_string()),
        ..Default::default()
    };
    world.jobs.use_usage(usage.clone());

    assert_eq!(world.run(ticket), done());

    // The check on A is not B's pass: it is stopped and ended, and a fresh
    // check on B is the one recorded.
    assert_eq!(world.jobs.stopped(), std::slice::from_ref(&stale.key));
    let jobs = world.store.jobs(ticket).unwrap();
    let ended = jobs.iter().find(|job| job.id == stale.id).unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert_eq!(ended.usage, usage);
    let checks = world.store.events(ticket).unwrap();
    let check = checks
        .iter()
        .find(|event| event.name == "check.done")
        .unwrap();
    assert_ne!(check.payload["job"], stale.id.0);
    assert_eq!(checked(&world, ticket), ["B"]);
    let fresh = jobs.iter().find(|job| job.commit == Some(sha("B")));
    assert_eq!(fresh.unwrap().kind, JobKind::Check);
    assert_eq!(world.git.pushed(), [sha("B")]);
}

#[test]
fn the_push_loop_from_the_incident_parks_and_after_an_unpark_reaches_the_ci_wait() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.github.open_with(CheckState::Pending);
    let pr = world.github.open_pr(&open_pr(&worktree, "c0")).unwrap();
    // The record as the incident left it: a fix at A checked at A, while the
    // worktree was at B, then B pushed again and again.
    let mut events = vec![
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree,
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("c0"),
            node: None,
        },
        Event::Checked {
            job: JobId(3),
            commit: sha("c0"),
            receipt: None,
        },
        Event::Pushed { commit: sha("c0") },
        Event::PrOpened { pr },
        Event::CiPassed { commit: sha("c0") },
        Event::Fixed {
            job: JobId(4),
            commit: sha("A"),
            round: 1,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            evidence_notes: Vec::new(),
            claims: Vec::new(),
            node: None,
        },
        Event::Checked {
            job: JobId(5),
            commit: sha("A"),
            receipt: None,
        },
    ];
    events.extend((0..5).map(|_| Event::Pushed { commit: sha("B") }));
    for event in &events {
        append(&world, ticket, event);
    }
    world.git.set_head(sha("B"));
    let pending = FakeGitHub::snapshot(&sha("B"), CheckState::Pending);
    world.github.set_pr(pr, pending).unwrap();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Push);
    assert_eq!(report.reason, ParkReason::NoProgress);
    assert!(report.seen.contains("push.done"), "{}", report.seen);
    // A pass without an unpark parks again and pushes nothing.
    assert_eq!(world.run(ticket).outcome, Outcome::Park(report));
    assert!(world.git.pushed().is_empty());

    unpark(&world, ticket);
    let waiting = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, waiting);
    let record = world.record(ticket);
    assert_eq!(record[record.len() - 2..], ["worktree.moved", "check.done"]);
    assert_eq!(checked(&world, ticket).last().unwrap(), "B");
    assert!(world.git.pushed().len() <= 1);
}

const REFUSED: &str = "hub rejected prompt: the prompt was refused\n";

fn refused(world: &World, kind: JobKind) {
    world
        .jobs
        .script_text(kind, JobState::Failed, JobOutput::None, REFUSED);
}

/// The payloads of the ticket's `job.retried` events, oldest first.
fn retries(world: &World, ticket: TicketId) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .filter(|event| event.name == "job.retried")
        .map(|event| event.payload)
        .collect()
}

fn count(world: &World, kind: JobKind) -> usize {
    world.job_kinds().iter().filter(|k| **k == kind).count()
}

#[test]
fn a_refused_prompt_is_retried_once_and_the_ticket_goes_on_when_the_retry_passes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Review), 2);
    let retries = retries(&world, ticket);
    assert_eq!(retries.len(), 1);
    let first = world.store.jobs(ticket).unwrap();
    let first = first
        .iter()
        .find(|job| job.kind == JobKind::Review)
        .unwrap();
    assert_eq!(retries[0]["job"], first.id.0);
    assert_eq!(retries[0]["kind"], "review");
    assert_eq!(retries[0]["rule"], "hub_rejected_prompt");
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

#[test]
fn a_second_refusal_parks_and_the_park_names_the_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    refused(&world, JobKind::Review);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Review);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains("retried once"), "{}", report.seen);
    assert!(
        report.seen.contains("hub_rejected_prompt"),
        "{}",
        report.seen
    );
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_job_that_failed_after_reaching_a_model_parks_with_no_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = "I read the diff.\nhub rejected prompt: quoted\nSTATUS: BLOCKED\n";
    world
        .jobs
        .script_text(JobKind::Review, JobState::Failed, JobOutput::None, text);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(report.seen, "the review job failed");
    assert_eq!(count(&world, JobKind::Review), 1);
    assert!(retries(&world, ticket).is_empty());
}

/// yardd's alerts to the role `[alerts] host` names, oldest first.
fn host_alerts(world: &World) -> Vec<String> {
    world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "switchyard",
            after: 0,
            kind: Some(yard::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd")
        .map(|post| post.body)
        .collect()
}

/// Five review jobs in a row on one host that fail before any model turn,
/// with the same error once ids and numbers are stripped, stop review on
/// that entry on that host and raise one alert (models.md, amendment
/// 2026-12-11). The build runs on there, review runs on another host, and a
/// resume lets the waiting ticket go on.
#[test]
fn five_identical_instant_failures_stop_a_step_on_its_host_and_alert_once() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    for n in 1..=5 {
        let text = format!("hub rejected prompt: request {n}0{n} was refused\n");
        world
            .jobs
            .script_text(JobKind::Review, JobState::Failed, JobOutput::None, &text);
    }
    // Each ticket's review fails, and its one retry fails too: two failures
    // a ticket, which park it.
    for _ in 0..2 {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::JobFailed);
        assert!(world.store.dispatch_stops().unwrap().is_empty());
    }
    assert!(host_alerts(&world).is_empty());

    // The fifth stops review on r-1 on this host: the ticket waits, and one
    // alert names the error.
    let third = world.ticket(TicketKind::Task, &[]);
    let report = world.run(third);
    let Outcome::Wait {
        step: Step::Review,
        on: Wait::DispatchStopped(JobKind::Review, why),
    } = &report.outcome
    else {
        panic!("expected a dispatch_stopped wait: {report:?}");
    };
    assert!(why[0].contains("dispatch stopped on test-host"), "{why:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(stops.len(), 1);
    assert_eq!(
        (stops[0].host.as_str(), stops[0].step()),
        ("test-host", "code_review:r-1".to_string())
    );
    let alerts = host_alerts(&world);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains("hub rejected prompt: request # was refused"),
        "{}",
        alerts[0]
    );
    assert_eq!(count(&world, JobKind::Review), 5);

    // Another pass there starts no review and raises no second alert; a new
    // ticket's build still runs there.
    let builds = count(&world, JobKind::Build);
    let fourth = world.ticket(TicketKind::Task, &[]);
    for ticket in [third, fourth] {
        let report = world.run(ticket);
        assert!(
            matches!(
                report.outcome,
                Outcome::Wait {
                    on: Wait::DispatchStopped(..),
                    ..
                }
            ),
            "{report:?}"
        );
    }
    assert_eq!(count(&world, JobKind::Review), 5);
    assert_eq!(count(&world, JobKind::Build), builds + 1);
    assert_eq!(host_alerts(&world).len(), 1);

    // Another host runs review on r-1 as before.
    let fifth = world.ticket(TicketKind::Task, &[]);
    let mut other = world.conductor("lane-b");
    other.config.host = "other-host".to_string();
    assert_eq!(other.run(fifth).unwrap(), done());

    // A resume ends the stop: the waiting ticket goes on.
    world
        .store
        .resume_dispatch("test-host", "code_review:r-1", "flywheel")
        .unwrap();
    assert_eq!(world.run(third), done());
    assert_eq!(host_alerts(&world).len(), 1);
}

/// A job cut before any model turn (a restart, a kill) is neither a success
/// nor a different error: four identical instant failures, a cut build and
/// one more identical failure stop the step at the fifth.
#[test]
fn a_build_cut_before_a_model_turn_leaves_the_run_of_instant_failures() {
    let world = World::new();
    let error = "hub rejected prompt: request 1 was refused";
    for n in 0..4 {
        world
            .store
            .dispatch_failed(
                "test-host",
                "build",
                "b-1",
                yard::types::JobId(2000 + n),
                error,
                5,
            )
            .unwrap();
    }
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("b-1", "b")]);
    world.jobs.use_tokens(None);
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Failed,
        JobOutput::None,
        &format!("{error}\n"),
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    let outcome = world.run(ticket).outcome;
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::DispatchStopped(JobKind::Build, _),
                ..
            }
        ),
        "{outcome:?}"
    );
    let steps: Vec<String> = world
        .store
        .dispatch_stops()
        .unwrap()
        .iter()
        .map(|stop| stop.step())
        .collect();
    assert_eq!(steps, ["build:b-1"]);
}

/// The format pipeline with its code review named `audit`.
fn audit_pipelines() -> yard::conductor::pipeline_load::RepoPipelines {
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace("code_review", "audit");
    yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    }
}

/// A review that a pipeline names `audit` stops under that name, and
/// nothing is counted for the built-in `code_review` (D-548-1: a stop is of
/// the pipeline node and model).
#[test]
fn identical_instant_failures_of_a_renamed_review_stop_it_under_its_node() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    for n in 1..=5 {
        let text = format!("hub rejected prompt: request {n}0{n} was refused\n");
        world
            .jobs
            .script_text(JobKind::Review, JobState::Failed, JobOutput::None, &text);
    }
    for _ in 0..2 {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let Outcome::Park(report) = drive_on(&world, ticket, audit_pipelines(), &|_| {}) else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::JobFailed);
    }
    let third = world.ticket(TicketKind::Task, &[]);
    let outcome = drive_on(&world, third, audit_pipelines(), &|_| {});
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Review,
                on: Wait::DispatchStopped(JobKind::Review, _),
            }
        ),
        "{outcome:?}"
    );
    let steps: Vec<String> = world
        .store
        .dispatch_stops()
        .unwrap()
        .iter()
        .map(|stop| stop.step())
        .collect();
    assert_eq!(steps, ["audit:r-1"]);
    assert_eq!(host_alerts(&world).len(), 1);
}

/// A verify of a renamed review's findings counts, and stops, under that
/// review's node: four failures there and one verify failure stop
/// `audit:v-1`, where the built-in `code_review` has none.
#[test]
fn identical_instant_failures_of_a_verify_stop_it_under_the_renamed_review() {
    let world = World::new();
    let error = "hub rejected prompt: request 1 was refused";
    for n in 0..4 {
        world
            .store
            .dispatch_failed(
                "test-host",
                "audit",
                "v-1",
                yard::types::JobId(2000 + n),
                error,
                5,
            )
            .unwrap();
    }
    world
        .jobs
        .use_list(JobKind::Verify, Tier::Normal, vec![entry("v-1", "b")]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        notes: Vec::new(),
        findings: vec![(
            "The parser splits on every comma.".to_string(),
            Cause::Implementation,
        )],
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world.jobs.script_text(
        JobKind::Verify,
        JobState::Failed,
        JobOutput::None,
        &format!("{error}\n"),
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    let outcome = drive_on(&world, ticket, audit_pipelines(), &|_| {});
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Verify,
                on: Wait::DispatchStopped(JobKind::Verify, _),
            }
        ),
        "{outcome:?}"
    );
    let steps: Vec<String> = world
        .store
        .dispatch_stops()
        .unwrap()
        .iter()
        .map(|stop| stop.step())
        .collect();
    assert_eq!(steps, ["audit:v-1"]);
    assert_eq!(host_alerts(&world).len(), 1);
}

/// The fake job runner, with its starts of `kind` refused `refuse` times, its
/// reviews sent to the review worker when `routed`, and `on_pick` called
/// after each pick of a review.
struct Sending<'a> {
    inner: &'a FakeJobRunner,
    store: &'a Store,
    kind: JobKind,
    refuse: std::cell::Cell<u32>,
    routed: bool,
    on_pick: Option<&'a dyn Fn()>,
}

impl JobRunner for Sending<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        let picked = self.inner.pick(spec);
        if let (JobKind::Review, Some(on_pick)) = (spec.kind, self.on_pick) {
            on_pick();
        }
        picked
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.inner.check_command()
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.inner.reads_result(kind)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if spec.kind == self.kind && self.refuse.get() > 0 {
            self.refuse.set(self.refuse.get() - 1);
            return Err(PortError::Failed {
                port: "job_runner",
                message: "the runner refused the job".to_string(),
            });
        }
        if self.routed && spec.kind == JobKind::Review {
            let head = spec.head.clone().unwrap_or(CommitSha(String::new()));
            self.store.order_review(key, &head).unwrap();
        }
        self.inner.start(key, spec)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.inner.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.inner.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.inner.wait(job)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        (self.routed && kind == JobKind::Review).then(|| "worker:review".to_string())
    }
}

/// A conductor over `jobs`, on `host`, that stops a step after `after`
/// instant failures.
fn stopping<'a>(
    world: &'a World,
    jobs: &'a dyn JobRunner,
    host: &str,
    after: u32,
) -> Conductor<'a> {
    let mut conductor = world.conductor_over("lane-a", jobs);
    conductor.config.host = host.to_string();
    conductor.config.dispatch_stop_after = after;
    conductor
}

/// The next `n` jobs of `kind` fail as a harness that does not start does:
/// the job's text empty, its message in the harness's own error output, no
/// tokens used.
fn fail_to_start(world: &World, kind: JobKind, n: u32) {
    for n in 0..n {
        fail_with(
            world,
            kind,
            &format!("claude {n}: No such file or directory (os error {n})"),
        );
    }
}

/// The next job of `kind` fails as one that never started does, with `error`.
fn fail_with(world: &World, kind: JobKind, error: &str) {
    world.jobs.use_tokens(None);
    world
        .jobs
        .script_text(kind, JobState::Failed, JobOutput::None, "");
    world.jobs.script_errors(kind, error);
}

/// Whether `report` is a wait on a dispatch stop at the `kind` step.
fn stopped_at(report: &Report, kind: JobKind) -> bool {
    matches!(
        &report.outcome,
        Outcome::Wait { on: Wait::DispatchStopped(at, _), .. } if *at == kind
    )
}

/// A harness that does not start leaves its message in the harness's own
/// error output and the job's text empty, with no tokens used: that is an
/// instant failure too, whatever its text says. The job that makes the stop
/// is ended, once, and not taken up again after a resume.
#[test]
fn a_harness_that_fails_to_start_stops_a_step_from_its_error_output() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    fail_to_start(&world, JobKind::Review, 2);
    let (first, second) = (
        world.ticket(TicketKind::Task, &[]),
        world.ticket(TicketKind::Task, &[]),
    );
    let report = stopping(&world, &world.jobs, "test-host", 2)
        .run(first)
        .unwrap();
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    let report = stopping(&world, &world.jobs, "test-host", 2)
        .run(second)
        .unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(stops.len(), 1);
    assert!(
        stops[0].error.contains("No such file or directory"),
        "{}",
        stops[0].error
    );
    // The job that made the stop ended, and none is left to adopt.
    let reviews: Vec<_> = world
        .store
        .jobs(second)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .collect();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].state, Some(JobState::Failed));
    assert!(
        world
            .store
            .unfinished_job(second, JobKind::Review)
            .unwrap()
            .is_none()
    );
    // After a resume the next pass starts a new job.
    world
        .store
        .resume_dispatch("test-host", "code_review:r-1", "flywheel")
        .unwrap();
    world.jobs.use_tokens(Some(100));
    assert_eq!(world.run(second), done());
    assert_eq!(count(&world, JobKind::Review), 3);
}

/// A job that goes past a model turn and ends blocked ends the run of
/// instant failures: three in all, with it between, do not stop a step that
/// stops at three in a row.
#[test]
fn a_job_that_ends_blocked_after_a_model_turn_resets_the_run() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    let fails = |at: u32| {
        fail_to_start(&world, JobKind::Review, 1);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let report = stopping(&world, &world.jobs, "test-host", 3)
            .run(ticket)
            .unwrap();
        assert!(
            matches!(report.outcome, Outcome::Park(_)),
            "{at}: {report:?}"
        );
    };
    fails(1);
    fails(2);
    // A review that took its turn, then ended blocked.
    let blocked = world.ticket(TicketKind::Task, &[]);
    world.jobs.use_tokens(Some(100));
    world.jobs.script(
        JobKind::Review,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Environment,
            text: "cargo test killed: signal 9".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        }),
    );
    let Outcome::Park(report) = stopping(&world, &world.jobs, "test-host", 3)
        .run(blocked)
        .unwrap()
        .outcome
    else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    fails(3);
    fails(4);
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    assert!(host_alerts(&world).is_empty());
    // One more is the third in a row.
    fail_to_start(&world, JobKind::Review, 1);
    let last = world.ticket(TicketKind::Task, &[]);
    let report = stopping(&world, &world.jobs, "test-host", 3)
        .run(last)
        .unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
}

/// A start the runner refuses counts once for its job, however often the next
/// pass tries it again: it is one job, and a stop needs `after` of them.
#[test]
fn a_job_refused_again_and_again_counts_once() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    let jobs = Sending {
        inner: &world.jobs,
        store: &world.store,
        kind: JobKind::Review,
        refuse: std::cell::Cell::new(3),
        routed: false,
        on_pick: None,
    };
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = stopping(&world, &jobs, "test-host", 2);
    for _ in 0..3 {
        assert!(conductor.run(ticket).is_err());
    }
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    let reviews: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .collect();
    assert_eq!(reviews.len(), 1, "one job, taken up again");
    // The job is taken at last and fails at once: still the one job.
    fail_with(&world, JobKind::Review, "the runner refused the job");
    let report = conductor.run(ticket).unwrap();
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    // Another job's failure is the second, and stops the step.
    fail_with(&world, JobKind::Review, "the runner refused the job");
    let other = world.ticket(TicketKind::Task, &[]);
    let report = conductor.run(other).unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
    assert_eq!(host_alerts(&world).len(), 1);
}

/// The refusal that makes a stop ends its job: no pass takes it up again
/// after a resume.
#[test]
fn the_refused_job_that_makes_a_stop_is_ended() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    // One job fails at once with what a refusal says; the next is refused.
    fail_with(&world, JobKind::Review, "the runner refused the job");
    let jobs = Sending {
        inner: &world.jobs,
        store: &world.store,
        kind: JobKind::Review,
        refuse: std::cell::Cell::new(0),
        routed: false,
        on_pick: None,
    };
    let first = world.ticket(TicketKind::Task, &[]);
    let conductor = stopping(&world, &jobs, "test-host", 2);
    assert!(matches!(
        conductor.run(first).unwrap().outcome,
        Outcome::Park(_)
    ));
    jobs.refuse.set(1);
    let second = world.ticket(TicketKind::Task, &[]);
    let report = conductor.run(second).unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
    assert!(
        world
            .store
            .unfinished_job(second, JobKind::Review)
            .unwrap()
            .is_none()
    );
    world
        .store
        .resume_dispatch("test-host", "code_review", "flywheel")
        .unwrap();
    world.jobs.use_tokens(Some(100));
    assert_eq!(conductor.run(second).unwrap(), done());
}

/// A review the review worker runs fails the same wherever its ticket is
/// placed: tickets on two hosts together stop it on the worker, and the stop
/// and its alert name the worker, not a ticket's host.
#[test]
fn reviews_sent_to_the_review_worker_stop_on_the_worker_not_on_a_ticket_host() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    fail_to_start(&world, JobKind::Review, 4);
    let jobs = Sending {
        inner: &world.jobs,
        store: &world.store,
        kind: JobKind::Review,
        refuse: std::cell::Cell::new(0),
        routed: true,
        on_pick: None,
    };
    // Two failures from tickets on one host, one from a ticket on another:
    // three on the worker, though no ticket host has more than two.
    for host in ["host-a", "host-a"] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let report = stopping(&world, &jobs, host, 3).run(ticket).unwrap();
        assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    }
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = stopping(&world, &jobs, "host-b", 3).run(ticket).unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(stops.len(), 1);
    assert_eq!(stops[0].host, "worker:review");
    let alerts = host_alerts(&world);
    assert_eq!(alerts.len(), 1);
    assert!(
        alerts[0].contains("yard host resume worker:review code_review:r-1"),
        "{}",
        alerts[0]
    );
    // A ticket on any other host waits at its review too.
    let other = world.ticket(TicketKind::Task, &[]);
    let report = stopping(&world, &jobs, "host-c", 3).run(other).unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
}

/// A check repair runs as a build job but is its own step: its instant
/// failures stop `repair`, not `build`, and a build that goes well between
/// does not end their run.
#[test]
fn a_check_repair_is_stopped_as_the_repair_node_not_as_a_build() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("b-1", "a")]);
    let mut report = None;
    for _ in 0..2 {
        // Each ticket's build runs and its check fails; the repair does not
        // start.
        world.jobs.use_tokens(None);
        world.jobs.script(
            JobKind::Check,
            JobState::Failed,
            timed_out(&[], &[], &[], false),
        );
        world
            .jobs
            .script(JobKind::Build, JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Build, JobState::Failed, JobOutput::None, "");
        // Error output is given a job in turn: the build's has none.
        world.jobs.script_errors(JobKind::Build, "");
        world
            .jobs
            .script_errors(JobKind::Build, "the harness did not start");
        let ticket = world.ticket(TicketKind::Task, &[]);
        report = Some(
            stopping(&world, &world.jobs, "test-host", 2)
                .run(ticket)
                .unwrap(),
        );
    }
    let report = report.unwrap();
    assert!(stopped_at(&report, JobKind::Build), "{report:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(
        stops.iter().map(|stop| stop.step()).collect::<Vec<_>>(),
        ["repair:b-1"]
    );
    assert!(
        world
            .store
            .dispatch_stopped("test-host", "build")
            .unwrap()
            .is_empty()
    );
}

/// The threshold is the one in force now: a setting changed while a pass runs
/// is the one its later failures use.
#[test]
fn a_changed_dispatch_stop_after_is_used_by_the_pass_in_progress() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    fail_to_start(&world, JobKind::Review, 2);
    let mut now = world.conductor("lane-a").config;
    now.dispatch_stop_after = 2;
    let now = std::rc::Rc::new(now);
    let fresh = || now.clone();
    let mut last = None;
    for _ in 0..2 {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let mut conductor = stopping(&world, &world.jobs, "test-host", 50);
        conductor.fresh = Some(&fresh);
        last = Some(conductor.run(ticket).unwrap());
    }
    assert!(stopped_at(&last.unwrap(), JobKind::Review));
}

/// A stop another lane records after a pick but before the start bars the
/// pick's entry: no job starts on it.
#[test]
fn a_stop_recorded_after_the_pick_keeps_the_job_from_starting() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    let landed = std::cell::Cell::new(false);
    let stop = || {
        if landed.replace(true) {
            return;
        }
        for n in 1..=5 {
            world
                .store
                .dispatch_failed(
                    "test-host",
                    "code_review",
                    "r-1",
                    yard::types::JobId(1000 + n),
                    "refused",
                    5,
                )
                .unwrap();
        }
    };
    let jobs = Sending {
        inner: &world.jobs,
        store: &world.store,
        kind: JobKind::Review,
        refuse: std::cell::Cell::new(0),
        routed: false,
        on_pick: Some(&stop),
    };
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = stopping(&world, &jobs, "test-host", 5).run(ticket).unwrap();
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::DispatchStopped(JobKind::Review, _),
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(count(&world, JobKind::Review), 0);
}

/// The second review is its own step: its instant failures stop
/// `second_review` on the model, not `code_review` on it, which keeps
/// running for other tickets.
#[test]
fn second_review_failures_stop_their_own_step_not_the_code_review() {
    use yard::ports::job_runner::JobOutput;
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    let mut last = None;
    for _ in 0..2 {
        // The first review ends well; the second fails before a model turn.
        world.jobs.script(
            JobKind::Review,
            JobState::Succeeded,
            JobOutput::Review {
                findings: Vec::new(),
                blocks_main: Vec::new(),
                notes: Vec::new(),
            },
        );
        world.jobs.script_errors(JobKind::Review, "");
        fail_with(&world, JobKind::Review, "this host refuses harness fiber");
        let ticket = world.ticket(TicketKind::Task, &[]);
        let mut conductor = second_review_conductor(&world);
        conductor.config.dispatch_stop_after = 2;
        last = Some(conductor.run(ticket).unwrap());
    }
    let last = last.unwrap();
    assert!(stopped_at(&last, JobKind::Review), "{last:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(stops.len(), 1);
    assert_eq!(
        (stops[0].node.as_str(), stops[0].model.as_str()),
        ("second_review", "c-1")
    );
    assert!(
        world
            .store
            .dispatch_stop("test-host", "code_review", "c-1")
            .unwrap()
            .is_none()
    );
}

/// A pass that dies just after the review's retry has started, with
/// `job.retried` in the record.
fn dies_once_the_retry_starts(world: &World, ticket: TicketId) {
    let reviews = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Review {
            reviews.set(reviews.get() + 1);
            if reviews.get() == 2 {
                return Err(died());
            }
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert!(matches!(
        conductor.run(ticket),
        Err(ConductorError::Port(_))
    ));
    assert_eq!(retries(world, ticket).len(), 1);
}

#[test]
fn a_pass_that_dies_between_the_refusal_and_recording_the_retry_still_retries_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    refused(&world, JobKind::Review);

    // lane-a's claim is gone when its refused review ends: it writes
    // neither the job's end nor `job.retried`.
    assert!(claim_lost(outlasted(&world, ticket, JobKind::Review)));
    assert!(retries(&world, ticket).is_empty());

    // lane-b waits on that review, records its retry, and parks when the
    // retry is refused too: two reviews, one retry.
    let Outcome::Park(report) = world.conductor("lane-b").run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("retried once"), "{}", report.seen);
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_restart_while_the_retry_runs_waits_on_it_and_retries_no_more() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    refused(&world, JobKind::Review);
    dies_once_the_retry_starts(&world, ticket);

    // The next pass, on a fresh conductor, waits on the retry it finds
    // running; refused again, it parks and starts no third run.
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("retried once"), "{}", report.seen);
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_restart_after_the_retry_is_recorded_starts_it_and_goes_on() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    dies_once_the_retry_starts(&world, ticket);

    assert_eq!(world.run(ticket), done());
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_refusal_retried_on_one_commit_is_retried_again_on_a_later_commit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "src/widget.rs:9: a fifth item is dropped silently";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Succeeded, review);
    // The first verify adds a finding, so a second fix runs on the first
    // fix's commit.
    let first = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: vec!["src/widget.rs:12: the fix leaks the handle".to_string()],
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, first);
    // Each fix is refused once, and its retry passes.
    refused(&world, JobKind::Fix);
    world
        .jobs
        .script(JobKind::Fix, JobState::Succeeded, JobOutput::None);
    refused(&world, JobKind::Fix);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert_eq!(count(&world, JobKind::Fix), 4);
    let retries = retries(&world, ticket);
    assert_eq!(retries.len(), 2, "{retries:?}");
    assert!(retries.iter().all(|retry| retry["kind"] == "fix"));
    assert_ne!(retries[0]["commit"], retries[1]["commit"]);
    assert_eq!(retries[1]["commit"], "c2");
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

#[test]
fn each_job_kind_gets_its_own_retry_on_a_commit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    refused(&world, JobKind::Behaviour);

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(count(&world, JobKind::Behaviour), 2);
    let retries = retries(&world, ticket);
    let kinds: Vec<_> = retries.iter().map(|retry| &retry["kind"]).collect();
    assert_eq!(kinds, ["review", "review-behaviour"]);
    assert_eq!(retries[0]["commit"], retries[1]["commit"]);
}

#[test]
fn a_commit_by_hand_found_at_the_merge_step_is_checked_and_reviewed_before_merge() {
    // Git has nothing to merge after the commit.
    commit_by_hand_at_the_merge_step(MergeMain::UpToDate);
}

#[test]
fn a_commit_by_hand_at_the_merge_step_is_not_hidden_under_a_merge_of_main() {
    // Main would merge cleanly onto the commit, as m1: no merge runs on it.
    commit_by_hand_at_the_merge_step(MergeMain::Merged(sha("m1")));
}

/// A PR conflicting at the merge step parks once its repair leaves markers;
/// someone commits x9 in the worktree, not a merge of main, and unparks.
/// `merge` is what merging main would then give. x9 is checked, pushed and
/// reviewed twice before merge.
fn commit_by_hand_at_the_merge_step(merge: MergeMain) {
    let world = World::new();
    world.git.set_repair(FakeRepair::Markers);
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    let (ticket, report) = conflicting_at_merge(&world, conflict);
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");

    world.git.set_merge_main(merge);
    world.git.set_head(sha("x9"));
    let by = serde_json::json!({ "by": "lane" });
    world.store.append_event(ticket, "unparked", &by).unwrap();
    world.run(ticket);
    let record = world.record(ticket);
    assert_eq!(
        record[record.len() - 3..],
        ["worktree.moved", "check.done", "push.done"]
    );
    assert!(!record.contains(&"wait_ci.merged_main".to_string()));

    let green = FakeGitHub::snapshot(&sha("x9"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    // Both reviews ran again on x9 before the merge approved it.
    let kinds = world.job_kinds();
    let count = |kind| kinds.iter().filter(|seen| **seen == kind).count();
    assert_eq!(count(JobKind::Review), 2);
    assert_eq!(count(JobKind::Behaviour), 2);
    let record = world.record(ticket);
    let moved = record.iter().position(|name| name == "worktree.moved");
    let merged = record.iter().position(|name| name == "merge.done");
    let reviews = record
        .iter()
        .enumerate()
        .filter(|(at, name)| *name == "review.done" && Some(*at) > moved && Some(*at) < merged);
    assert_eq!(reviews.count(), 2);
    assert_eq!(
        world.github.statuses(),
        [(sha("x9"), ReviewStatus::Approved)]
    );
}

/// The fake runner, except that the first time a `kind` job's result is
/// read, lane-b takes the ticket: the job has ended and lane-a has not yet
/// written what it led to, so that write fails as a crash there would.
struct LoseClaimOnResult<'a> {
    world: &'a World,
    ticket: TicketId,
    kind: JobKind,
    fired: Cell<bool>,
}

impl JobRunner for LoseClaimOnResult<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.world.jobs.start(key, spec)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.world.jobs.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.world.jobs.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.world.jobs.wait(job)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let started = self.world.jobs.started();
        let index: usize = job.0.strip_prefix("job-").unwrap().parse().unwrap();
        if started[index - 1].kind == self.kind && !self.fired.replace(true) {
            self.world.clock.advance(LEASE);
            let store = &self.world.store;
            store.claim(self.ticket, "lane-b", LEASE).unwrap();
        }
        self.world.jobs.result(job)
    }
}

/// A pass by lane-a that loses its claim once its first `kind` job has
/// ended, then lane-b's claim running out.
fn lose_claim_after(world: &World, ticket: TicketId, kind: JobKind) {
    let jobs = LoseClaimOnResult {
        world,
        ticket,
        kind,
        fired: Cell::new(false),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert!(claim_lost(conductor.run(ticket)));
    world.clock.advance(LEASE + Duration::from_secs(1));
}

#[test]
fn a_build_whose_done_event_was_lost_after_its_commit_is_recorded_with_that_commit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    lose_claim_after(&world, ticket, JobKind::Build);
    assert!(!world.record(ticket).contains(&"build.done".to_string()));
    // The lost pass committed the build's work and stopped at its next write,
    // the wip save's event, before `build.done`.
    // The commit is in the worktree: the next build job has nothing to add.
    world.git.leave_unchanged();
    world.run(ticket);

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["commit"], "c1");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

#[test]
fn a_review_whose_record_was_lost_is_not_run_a_second_time() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    lose_claim_after(&world, ticket, JobKind::Review);
    assert!(!world.record(ticket).contains(&"review.done".to_string()));
    world.run(ticket);

    assert!(world.record(ticket).contains(&"review.done".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Review).len(), 1);
}

#[test]
fn a_failed_build_whose_park_was_lost_parks_after_its_one_more_turn() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.through_tool_for(&[JobKind::Build]);
    for _ in 0..2 {
        world
            .jobs
            .script(JobKind::Build, JobState::Succeeded, JobOutput::None);
    }

    lose_claim_after(&world, ticket, JobKind::Build);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    // The next pass takes the lost build's end, which recorded no result:
    // one more turn, and no third.
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

#[test]
fn a_repair_that_changed_nothing_and_lost_its_park_parks_with_one_repair_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("A"));
    failed_check_awaiting_repair(&world, ticket);

    world.git.leave_unchanged();
    lose_claim_after(&world, ticket, JobKind::Build);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    world.git.leave_unchanged();
    // The check run again after the repair that changed nothing fails too.
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

#[test]
fn a_build_job_that_ended_with_no_done_event_is_taken_and_not_run_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    // A record from before a job ended with its event: the build job ended
    // and committed B, and the pass died before `build.done`.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let state = JobState::Succeeded;
    let asked = world
        .store
        .new_job(run, ticket, JobKind::Questions)
        .unwrap();
    assert_eq!(asked.id, JobId(1));
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    for job in [asked.id, left.id] {
        world
            .store
            .finish_job(job, state, &empty_report(&world), None)
            .unwrap();
    }
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();

    world.run(ticket);

    assert!(jobs_of(&world, JobKind::Build).is_empty());
    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["job"], left.id.0);
    assert_eq!(built.payload["commit"], "B");
}

#[test]
fn a_build_that_changes_nothing_on_a_fresh_branch_parks_nothing_built() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text: Vec<String> = (1..=25).map(|n| format!("line {n}")).collect();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        &text.join("\n"),
    );
    world.git.leave_unchanged();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.step, Step::Build);
    assert_eq!(report.reason, ParkReason::NothingBuilt);
    assert_eq!(report.seen, text[5..].join("\n"));
    assert_eq!(report.logs.len(), 1);
    let record = world.record(ticket);
    assert!(!record.contains(&"build.done".to_string()), "{record:?}");
    assert_eq!(record.last().map(String::as_str), Some("parked"));
    assert!(world.git.pushed().is_empty());
}

#[test]
fn unparking_a_nothing_built_park_runs_a_new_build_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.leave_unchanged();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);

    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "surveyor"}))
        .unwrap();
    world.git.leave_unchanged();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::NothingBuilt);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

#[test]
fn a_build_that_changes_nothing_on_a_branch_with_a_commit_records_that_head() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // A role's commit, already on the branch when the build job runs.
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();

    world.run(ticket);

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["commit"], "B");
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

/// A ticket waiting on CI at the pushed c1, whose PR then shows `head`, a
/// commit the record never pushed and not an ancestor of c1: the next pass
/// parks it `head_moved`. The worktree is clean.
fn parked_head_moved(world: &World, head: &CommitSha) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let shows = FakeGitHub::snapshot(head, CheckState::Passed);
    world.github.set_pr(PrNumber(1), shows).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    world.git.leave_unchanged();
    ticket
}

fn adopt(world: &World, ticket: TicketId) -> Result<Vec<String>, ConductorError> {
    rewritten::adopt_as(world, ticket, false)
}

#[path = "end_to_end/rewritten.rs"]
mod rewritten;

#[path = "end_to_end/ceilings_raise.rs"]
mod ceilings_raise;

/// The adoption is refused, saying `why`, and the record is as it was.
fn adoption_refused(world: &World, ticket: TicketId, why: &str) {
    let before = world.record(ticket);
    match adopt(world, ticket) {
        Err(ConductorError::Store(StoreError::Refused { reason, .. })) => {
            assert!(reason.contains(why), "{reason}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(world.record(ticket), before);
}

#[test]
fn an_adopted_hand_push_is_checked_waits_on_ci_is_reviewed_and_merges() {
    let world = World::new();
    // A role commits c2 on top of the pushed c1 in the lane's worktree and
    // pushes it.
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let by_hand = world.git.commit(&worktree, "repair by hand").unwrap();
    assert_eq!(by_hand, sha("c2"));
    let pending = FakeGitHub::snapshot(&by_hand, CheckState::Pending);
    world.github.set_pr(PrNumber(1), pending).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    // Every unpark parks again.
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "flywheel"}))
        .unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));

    world.git.leave_unchanged_for(2);
    assert_eq!(adopt(&world, ticket).unwrap(), ["head.adopted", "unparked"]);
    let adopted = world.store.events(ticket).unwrap();
    let adopted = &adopted[adopted.len() - 2].payload;
    assert_eq!(adopted["from"], "c1");
    assert_eq!(adopted["commit"], "c2");
    assert_eq!(adopted["by"], "flywheel");
    assert_eq!(adopted["note"], "repaired the lane by hand");

    // The local check runs on c2, then the ticket waits on CI there.
    let waiting = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, waiting);
    let record = world.record(ticket);
    let after = record
        .iter()
        .rposition(|name| name == "head.adopted")
        .unwrap();
    assert_eq!(record[after + 2..], ["check.done"]);

    let green = FakeGitHub::snapshot(&by_hand, CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    let tail: Vec<&str> = record[after + 3..].iter().map(String::as_str).collect();
    assert_eq!(
        tail[..4],
        ["wait_ci.done", "review.done", "review.done", "merge.done"]
    );
    // Yard pushed nothing over the hand push; the reviews' status is on c2.
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert!(
        world
            .github
            .statuses()
            .iter()
            .any(|(commit, _)| *commit == by_hand)
    );
}

#[test]
fn an_adoption_is_refused_when_the_worktree_head_is_not_the_pr_head() {
    let world = World::new();
    let outside = world.git.commit_from_outside();
    let ticket = parked_head_moved(&world, &outside);
    // The worktree is still at c1; GitHub shows the outside c2.
    adoption_refused(&world, ticket, "is not the pull request's head");
}

#[test]
fn an_adoption_is_refused_when_the_worktree_is_dirty() {
    let world = World::new();
    // The head c2 is the PR's and descends from c1; only the tree is dirty:
    // `changed` answers true.
    let (ticket, _) = hand_pushed(&world, CheckState::Pending);
    adoption_refused(&world, ticket, "uncommitted changes");
}

#[test]
fn an_adoption_is_refused_when_the_head_does_not_descend_from_the_pushed_commit() {
    let world = World::new();
    let elsewhere = sha("x1");
    let ticket = parked_head_moved(&world, &elsewhere);
    world.git.set_head(elsewhere);
    adoption_refused(
        &world,
        ticket,
        "does not descend from the last pushed commit c1",
    );
}

#[test]
fn an_adoption_is_refused_unless_the_last_record_is_a_head_moved_park() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    world.git.leave_unchanged();
    adoption_refused(&world, ticket, "is not a head_moved park");

    // A head_moved park followed by an unpark is not one either.
    let world = World::new();
    let outside = world.git.commit_from_outside();
    let ticket = parked_head_moved(&world, &outside);
    world.git.set_head(outside);
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "flywheel"}))
        .unwrap();
    adoption_refused(&world, ticket, "is not a head_moved park");
}

/// A ticket waiting on CI at c1 whose lane a role repaired by hand: c2 sits on
/// the PR (checks `state`) and in the worktree, and the ticket is parked
/// `head_moved`.
fn hand_pushed(world: &World, state: CheckState) -> (TicketId, CommitSha) {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let by_hand = world.git.commit(&worktree, "repair by hand").unwrap();
    let shows = FakeGitHub::snapshot(&by_hand, state);
    world.github.set_pr(PrNumber(1), shows).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    (ticket, by_hand)
}

#[test]
fn a_head_moved_park_handed_to_another_taker_is_still_adopted() {
    let world = World::new();
    let (ticket, _) = hand_pushed(&world, CheckState::Pending);
    world
        .store
        .move_park(ticket, "flywheel", "surveyor", "yours", || Ok(()))
        .unwrap();
    assert_eq!(world.record(ticket).last().unwrap(), "park.moved");
    world.git.leave_unchanged_for(2);
    assert_eq!(adopt(&world, ticket).unwrap(), ["head.adopted", "unparked"]);
}

#[test]
fn a_review_left_behind_on_the_old_head_is_not_recorded_on_an_adopted_head() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    // A review of c1 was started, and yardd died before it recorded one.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    world.store.set_job_commit(left.id, &sha("c1")).unwrap();
    // A role then repairs the lane by hand, and the ticket is adopted on c2.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let by_hand = world.git.commit(&worktree, "repair by hand").unwrap();
    let pending = FakeGitHub::snapshot(&by_hand, CheckState::Pending);
    world.github.set_pr(PrNumber(1), pending).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    world.git.leave_unchanged_for(2);
    adopt(&world, ticket).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let green = FakeGitHub::snapshot(&by_hand, CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    let reviews: Vec<_> = events.iter().filter(|e| e.name == "review.done").collect();
    assert_eq!(reviews.len(), 2);
    for review in reviews {
        assert_ne!(review.payload["job"], left.id.0);
        assert_eq!(review.payload["commit"], by_hand.0);
    }
    assert!(
        world
            .store
            .unfinished_job(ticket, JobKind::Review)
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_adoption_is_refused_when_the_worktree_changes_while_it_is_checked() {
    let world = World::new();
    let (ticket, _) = hand_pushed(&world, CheckState::Pending);
    // Clean at the first read, edited by the time the events are appended.
    world.git.leave_unchanged_for(1);
    adoption_refused(&world, ticket, "uncommitted changes");
}

#[test]
fn an_adoption_is_refused_when_the_head_moves_while_the_ancestry_is_fetched() {
    let world = World::new();
    let (ticket, _) = hand_pushed(&world, CheckState::Pending);
    world.git.leave_unchanged_for(2);
    // A commit lands while the recheck inside the transaction fetches.
    world.git.move_head_on_ancestor(2, sha("c9"));
    adoption_refused(&world, ticket, "moved from c2 to c9");
}

#[test]
fn a_verify_left_behind_before_an_adoption_does_not_close_the_adopted_heads_findings() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    // The fix c2 is pushed; CI has not been read on it yet.
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    // A verify of the fix on c2 finished, closing every finding, and yardd
    // died before recording it.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Verify).unwrap();
    world.store.set_job_commit(left.id, &sha("c2")).unwrap();
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Verify,
        worktree: world.worktree(ticket).path,
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: world.store.open_findings(ticket).unwrap(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    let handle = world.jobs.start(&left.key, &spec).unwrap();
    world.store.set_job_handle(left.id, &handle.0).unwrap();
    // A role repairs the lane by hand on c3, and the ticket is adopted there.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let by_hand = world.git.commit(&worktree, "repair by hand").unwrap();
    assert_eq!(by_hand, sha("c3"));
    let pending = FakeGitHub::snapshot(&by_hand, CheckState::Pending);
    world.github.set_pr(PrNumber(1), pending).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    world.git.leave_unchanged_for(2);
    adopt(&world, ticket).unwrap();
    // The review of c3 finds a new blocking defect.
    let blocking = "src/widget.rs:4: the hand repair drops the fifth item";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(blocking.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let green = FakeGitHub::snapshot(&by_hand, CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));

    // The new finding went to a fix, not to the verify left on c2.
    let fixes = jobs_of(&world, JobKind::Fix);
    let last_fix = fixes.last().unwrap();
    assert!(
        last_fix.findings.iter().any(|f| f.body == blocking),
        "{last_fix:?}"
    );
    assert!(
        world
            .store
            .open_findings(ticket)
            .unwrap()
            .iter()
            .any(|f| f.body == blocking)
    );

    // The fix c4 passes CI; a fresh verify on c4 runs, and the one left on c2
    // was discarded and recorded nothing.
    let fixed = FakeGitHub::snapshot(&sha("c4"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), fixed).unwrap();
    assert_eq!(world.run(ticket), done());
    assert!(world.jobs.stopped().contains(&left.key));
    let events = world.store.events(ticket).unwrap();
    let verifies: Vec<_> = events.iter().filter(|e| e.name == "verify.done").collect();
    assert_eq!(verifies.len(), 1);
    assert_ne!(verifies[0].payload["job"], left.id.0);
    assert_eq!(verifies[0].payload["commit"], "c4");
}

#[test]
fn a_commit_made_just_after_an_adoption_is_moved_checked_and_reviewed_before_the_merge() {
    let world = World::new();
    let (ticket, by_hand) = hand_pushed(&world, CheckState::Pending);
    world.git.leave_unchanged_for(2);
    adopt(&world, ticket).unwrap();
    // A role commits c3 between adopt's last read of the worktree and its
    // append: nothing serializes yard with an editor.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let late = world.git.commit(&worktree, "late edit").unwrap();
    assert_ne!(late, by_hand);
    // Not pushed: GitHub still shows the adopted c2.
    let green = FakeGitHub::snapshot(&by_hand, CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    // Yard pushed c3 itself; GitHub catches up.
    assert_eq!(world.git.pushed().last(), Some(&late));
    let caught_up = FakeGitHub::snapshot(&late, CheckState::Passed);
    world.github.set_pr(PrNumber(1), caught_up).unwrap();
    let passes = (0..6).take_while(|_| world.run(ticket) != done()).count();
    assert!(passes < 6, "{:?}", world.record(ticket));

    let events = world.store.events(ticket).unwrap();
    let adopted = events
        .iter()
        .rposition(|e| e.name == "head.adopted")
        .unwrap();
    let after: Vec<_> = events[adopted..].iter().collect();
    let moved = after
        .iter()
        .position(|e| e.name == "worktree.moved")
        .unwrap();
    assert_eq!(after[moved].payload["commit"], late.0);
    let checked = after.iter().position(|e| e.name == "check.done").unwrap();
    assert!(moved < checked);
    assert_eq!(after[checked].payload["commit"], late.0);
    for review in after.iter().filter(|e| e.name == "review.done") {
        assert_eq!(review.payload["commit"], late.0);
    }
    let merged = after.iter().position(|e| e.name == "merge.done").unwrap();
    assert!(checked < merged);
}

/// A ticket whose CI failed on `c1` after its rerun, parked `ci_failed`.
fn parked_ci_failed(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(world, ticket, 1, "c1", CheckState::Pending);
    let failed = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    world.github.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    ticket
}

#[test]
fn an_unpark_after_a_commit_in_the_worktree_checks_and_pushes_the_new_head() {
    let world = World::new();
    let ticket = parked_ci_failed(&world);
    // A role commits the repair in the lane's worktree and unparks.
    let worktree = world.worktree(ticket);
    let repair = world.git.commit(&worktree, "repair").unwrap();
    world.git.leave_unchanged();
    unpark(&world, ticket);
    let before = world.record(ticket).len();

    let report = world.run(ticket);

    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        world.record(ticket)[before..],
        ["worktree.moved", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), repair]);
}

#[test]
fn a_tier_set_after_the_unpark_does_not_park_ci_failed_on_the_old_head() {
    let world = World::new();
    let ticket = parked_ci_failed(&world);
    let worktree = world.worktree(ticket);
    let repair = world.git.commit(&worktree, "repair").unwrap();
    world.git.leave_unchanged();
    unpark(&world, ticket);
    world
        .store
        .set_tier(ticket, Tier::Deep, "surveyor")
        .unwrap();
    let before = world.record(ticket).len();

    let report = world.run(ticket);

    assert!(matches!(report.outcome, Outcome::Wait { .. }), "{report:?}");
    assert_eq!(
        world.record(ticket)[before..],
        ["worktree.moved", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), repair]);
}

#[test]
fn a_rate_limited_pr_read_after_the_unpark_does_not_block_recording_the_new_head() {
    let world = World::new();
    let ticket = parked_ci_failed(&world);
    let worktree = world.worktree(ticket);
    world.git.commit(&worktree, "repair").unwrap();
    world.git.leave_unchanged();
    unpark(&world, ticket);
    let before = world.record(ticket).len();
    let github = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    let conductor = Conductor {
        fresh: None,
        github: &github,
        ..world.conductor("lane-a")
    };

    let report = conductor.run(ticket).unwrap();

    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::RateLimited(_),
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(world.record(ticket)[before..], ["worktree.moved"]);
}

#[test]
fn an_unpark_with_no_new_commit_parks_ci_failed_again() {
    let world = World::new();
    let ticket = parked_ci_failed(&world);
    world.git.leave_unchanged();
    unpark(&world, ticket);
    let before = world.record(ticket).len();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(world.record(ticket)[before..], ["parked"]);
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A ticket parked `merge_conflict` at the merge step, its reviews done,
/// then a merge of main in its worktree by hand as `r1`, clean, and
/// unparked: `resolve` makes the merge. Returns the review jobs started
/// after the unpark, and the event recorded first.
fn unparked_after_a_merge_by_hand(
    resolve: fn(&FakeGit, CommitSha),
    set_tier: bool,
) -> (usize, String) {
    let world = World::new();
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    world.git.set_repair(FakeRepair::Markers);
    let (ticket, report) = conflicting_at_merge(&world, conflict);
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    let reviews = |world: &World| {
        let kinds = world.job_kinds();
        let reviews = [JobKind::Review, JobKind::Behaviour];
        kinds.iter().filter(|kind| reviews.contains(kind)).count()
    };
    let reviewed = reviews(&world);
    world.git.set_merge_main(MergeMain::UpToDate);
    resolve(&world.git, sha("r1"));
    world.git.leave_unchanged();
    unpark(&world, ticket);
    if set_tier {
        // Metadata recorded between the unpark and the next pass.
        world
            .store
            .set_tier(ticket, Tier::Deep, "surveyor")
            .unwrap();
    }
    let before = world.record(ticket).len();

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert!(world.git.pushed().contains(&sha("r1")));
    let first = world.record(ticket)[before].clone();
    (reviews(&world) - reviewed, first)
}

#[test]
fn an_unpark_after_a_merge_conflict_resolved_by_hand_runs_one_review_of_the_resolution() {
    let (reviews, first) = unparked_after_a_merge_by_hand(FakeGit::resolve_merge_by_hand, false);
    assert_eq!(first, "wait_ci.merged_main");
    assert_eq!(reviews, 1);
}

#[test]
fn a_tier_set_after_the_unpark_does_not_skip_the_look_at_a_hand_resolved_merge() {
    let (reviews, first) = unparked_after_a_merge_by_hand(FakeGit::resolve_merge_by_hand, true);
    assert_eq!(first, "wait_ci.merged_main");
    assert_eq!(reviews, 1);
}

#[test]
fn an_unpark_after_a_merge_git_reproduces_keeps_the_reviews() {
    let (reviews, first) = unparked_after_a_merge_by_hand(FakeGit::merge_main_by_hand, false);
    assert_eq!(first, "wait_ci.merged_main");
    assert_eq!(reviews, 0);
}

const EXISTING_WORK: &str = "Work on this ticket exists on this branch";

#[test]
fn a_ticket_on_a_branch_with_an_open_pr_is_built_checked_reviewed_and_merged_through_that_pr() {
    let world = World::new();
    let branch = "fix/widget-count";
    // The PR the old tools opened for the branch, at its last pushed head.
    let existing = world
        .github
        .open_pr(&OpenPr {
            draft: false,
            labels: Vec::new(),
            repo: REPO.to_string(),
            branch: branch.to_string(),
            head: sha("c0"),
            title: "Add the widget".to_string(),
            body: String::new(),
        })
        .unwrap();
    let ticket = world.moved(Moved {
        branch: Some(branch.to_string()),
        ..Moved::default()
    });

    // The push moves the branch on; GitHub shows the new head on the next read.
    let Outcome::Wait { step, .. } = world.run(ticket).outcome else {
        panic!("expected a wait for GitHub to show the pushed head");
    };
    assert_eq!(step, Step::WaitCi);
    let caught_up = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
    world.github.set_pr(existing, caught_up).unwrap();
    assert_eq!(world.run(ticket), done());

    // The worktree came from the branch, and the record holds the check,
    // both reviews and the merge, on the one PR.
    // Asked once, at the claim: the push itself guards the branch.
    assert_eq!(world.git.started_on(), [branch]);
    let record = world.record(ticket);
    for step in ["build.done", "check.done", "review.done", "merge.done"] {
        assert!(record.contains(&step.to_string()), "{step}: {record:?}");
    }
    assert_eq!(world.github.opened().len(), 1, "a second PR was opened");
    let pr = world.github.fetch_pr(REPO, existing).unwrap();
    assert_eq!(pr.state, PrState::Merged);
    assert_eq!(world.git.pushed(), [sha("c1")]);

    // The build is told of the work and its PR; the reviews are not.
    let started = world.jobs.started();
    let build = started
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    let told = format!("{EXISTING_WORK} (PR #{}).", existing.0);
    assert!(build.brief.contains(&told), "{}", build.brief);
    assert!(
        build.brief.find(&told) < build.brief.find("## Amendments"),
        "{}",
        build.brief
    );
    for spec in started.iter().filter(|spec| spec.kind != JobKind::Build) {
        assert!(!spec.brief.contains(EXISTING_WORK), "{}", spec.kind);
    }
}

#[test]
fn a_ticket_on_a_branch_with_no_pr_is_told_of_the_work_with_no_pr_number() {
    let world = World::new();
    let ticket = world.moved(Moved {
        branch: Some("fix/widget-count".to_string()),
        ..Moved::default()
    });

    assert_eq!(world.run(ticket), done());

    let started = world.jobs.started();
    let build = started
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    let told = format!("{EXISTING_WORK}. Read the diff");
    assert!(build.brief.contains(&told), "{}", build.brief);
    // The PR it opened is from the ticket's branch.
    assert_eq!(world.github.opened()[0].branch, "fix/widget-count");
}

#[test]
fn a_ticket_whose_branch_is_gone_from_the_remote_parks_and_never_starts_afresh() {
    let world = World::new();
    world.git.remove_remote_branch("fix/widget-count");
    let ticket = world.moved(Moved {
        branch: Some("fix/widget-count".to_string()),
        ..Moved::default()
    });

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Claim);
    assert_eq!(report.reason, ParkReason::BranchMissing);
    assert!(report.seen.contains("fix/widget-count"), "{}", report.seen);
    assert_eq!(world.record(ticket), ["parked"]);
    assert!(world.jobs.started().is_empty());
}

#[test]
fn a_branch_deleted_after_the_claim_parks_at_the_push_and_is_not_recreated() {
    let world = World::new();
    world
        .git
        .remove_remote_branch_after_claim("fix/widget-count");
    let ticket = world.moved(Moved {
        branch: Some("fix/widget-count".to_string()),
        ..Moved::default()
    });

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Push);
    assert_eq!(report.reason, ParkReason::BranchMissing);
    assert!(report.seen.contains("fix/widget-count"), "{}", report.seen);
    assert!(world.git.pushed().is_empty());
    assert!(world.github.opened().is_empty());
}

#[test]
fn a_ticket_imported_at_round_5_parks_round_limit_before_its_first_fix_on_yard() {
    let world = World::new();
    let ticket = world.moved(Moved {
        rounds_before: 5,
        ..Moved::default()
    });
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);

    let report = world.run(ticket);
    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park");
    };
    assert_eq!(park.step, Step::Fix);
    assert_eq!(park.reason, ParkReason::RoundLimit);
    assert!(
        park.seen.starts_with("round 6 would start"),
        "{}",
        park.seen
    );
    assert_eq!(report.alerts, [6]);
    assert!(!world.job_kinds().contains(&JobKind::Fix));
}

#[test]
fn a_task_marked_diagnose_first_is_diagnosed_before_its_build() {
    let world = World::new();
    let ticket = world.moved(Moved {
        diagnose_first: true,
        ..Moved::default()
    });

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.record(ticket)[..4],
        [
            "claim.done",
            "questions.done",
            "diagnose.done",
            "build.done"
        ]
    );
}

/// A ticket `filed_by` filed, with `body`.
fn filed(world: &World, filed_by: Option<&str>, body: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: "Add the widget".to_string(),
        body: body.to_string(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    world.store.new_ticket_by(filed_by, &new).unwrap().id
}

/// Script the next question pass to give no questions and `description`.
fn description_is(world: &World, description: Description, warning: Option<&str>) {
    let output = JobOutput::Questions {
        questions: Vec::new(),
        description,
        warning: warning.map(String::from),
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, output);
}

/// Every post on `ticket`.
fn posts_on(world: &World, ticket: TicketId) -> Vec<yard::store::Post> {
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    posts
        .into_iter()
        .filter(|post| post.ticket == Some(ticket))
        .collect()
}

/// The default roles, with `unknown_filer` taking notes no role filed.
fn unknown_filer_is(unknown_filer: &str) -> ParkRouting {
    ParkRouting {
        unknown_filer: unknown_filer.to_string(),
        ..ParkRouting::default()
    }
}

/// descriptions.md D1: a body that starts at `## Done when` gets its filer
/// one note naming both parts, and the ticket builds and merges: no park,
/// no question.
#[test]
fn a_body_that_starts_at_done_when_sends_its_filer_a_note_and_builds() {
    let world = World::new();
    let ticket = filed(
        &world,
        Some("flywheel"),
        "## Done when\n\n- [ ] It holds three items.",
    );
    description_is(&world, Description::Both, None);

    assert_eq!(world.run(ticket), done());

    let kinds = world.job_kinds();
    assert!(kinds.contains(&JobKind::Build), "{kinds:?}");
    let posts = posts_on(&world, ticket);
    assert_eq!(posts.len(), 1, "{posts:?}");
    let note = &posts[0];
    assert_eq!(note.kind, PostKind::Note);
    assert_eq!(
        (note.sender.as_str(), note.addressee.as_str()),
        ("yardd", "flywheel")
    );
    assert!(
        note.body.contains(&format!("{ticket} Add the widget")),
        "{}",
        note.body
    );
    assert!(
        note.body.contains("`## Problem` and `## After this`"),
        "{}",
        note.body
    );
    let names: Vec<String> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .map(|row| row.name)
        .collect();
    assert!(!names.iter().any(|name| name == "parked"), "{names:?}");
    let asked = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "questions.done")
        .unwrap();
    assert_eq!(asked.payload["description"], "problem,after");
    assert_eq!(
        world.store.description_notes(Timestamp(0)).unwrap(),
        [("flywheel".to_string(), 1)]
    );
}

/// A note names only the part that is missing.
#[test]
fn a_note_names_only_the_missing_part() {
    for (description, named, unnamed) in [
        (Description::Problem, "`## Problem`", "After this"),
        (Description::After, "`## After this`", "Problem"),
    ] {
        let world = World::new();
        let ticket = filed(
            &world,
            Some("surveyor"),
            "## Problem\n\nIt drops a fifth item.\n\n## Done when\n\n- [ ] Refused.",
        );
        description_is(&world, description, None);
        assert_eq!(world.run(ticket), done());
        let posts = posts_on(&world, ticket);
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(posts[0].body.contains(named), "{}", posts[0].body);
        assert!(!posts[0].body.contains(unnamed), "{}", posts[0].body);
    }
}

/// A ticket with both parts, or with their meaning under other headings,
/// reads `ok` and gets no note.
#[test]
fn a_ticket_with_both_parts_or_their_meaning_elsewhere_gets_no_note() {
    let world = World::new();
    let both = filed(
        &world,
        Some("flywheel"),
        "## Problem\n\nA fifth item is dropped.\n\n## After this\n\nIt is refused.\n\n## Done when\n\n- [ ] Refused.",
    );
    let elsewhere = filed(
        &world,
        Some("flywheel"),
        "## What happens\n\nA fifth item is dropped.\n\n## Why\n\nAfter this it is refused.\n\n## Done when\n\n- [ ] Refused.",
    );
    for ticket in [both, elsewhere] {
        description_is(&world, Description::Ok, None);
        assert_eq!(world.run(ticket), done());
        assert_eq!(posts_on(&world, ticket), []);
    }
    assert_eq!(world.store.description_notes(Timestamp(0)).unwrap(), []);
}

/// A ticket yardd filed opens with its failure: it gets no note, and none
/// is counted.
#[test]
fn a_ticket_yardd_filed_gets_no_note() {
    let world = World::new();
    let ticket = filed(
        &world,
        Some("yardd"),
        "## Done when\n\n- [ ] The test passes.",
    );
    description_is(&world, Description::Both, None);
    assert_eq!(world.run(ticket), done());
    assert_eq!(posts_on(&world, ticket), []);
    assert_eq!(world.store.description_notes(Timestamp(0)).unwrap(), []);
}

/// D-86-1: a filer that is not a configured role (`unknown`, `owner`, a
/// role since removed) has its note sent to `[tickets] unknown_filer`, and
/// each note is counted under the filer stored on the ticket.
#[test]
fn a_filer_that_is_not_a_role_has_its_note_sent_to_the_unknown_filer() {
    let world = World::routed(unknown_filer_is("switchyard"));
    let unknown = filed(&world, None, "## Done when\n\n- [ ] Three items.");
    let owner = filed(&world, Some("owner"), "## Done when\n\n- [ ] Three items.");
    let removed = filed(
        &world,
        Some("designer"),
        "## Done when\n\n- [ ] Three items.",
    );
    assert_eq!(world.store.ticket(unknown).unwrap().filed_by, "unknown");
    for ticket in [unknown, owner, removed] {
        description_is(&world, Description::After, None);
        assert_eq!(world.run(ticket), done());
        let posts = posts_on(&world, ticket);
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert_eq!(posts[0].addressee, "switchyard");
    }
    let mut counts = world.store.description_notes(Timestamp(0)).unwrap();
    counts.sort();
    assert_eq!(
        counts,
        [
            ("designer".to_string(), 1),
            ("owner".to_string(), 1),
            ("unknown".to_string(), 1)
        ]
    );
}

#[test]
fn the_repairs_of_a_failed_check_and_of_a_conflicting_merge_are_told_of_the_existing_work() {
    let branch = "fix/widget-count";
    // A failed local check sends the build back with the paragraph.
    let world = World::new();
    let ticket = world.moved(Moved {
        branch: Some(branch.to_string()),
        ..Moved::default()
    });
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    assert_eq!(world.run(ticket), done());
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    assert!(builds[1].repair.is_some());
    for build in &builds {
        assert!(build.brief.contains(EXISTING_WORK), "{}", build.brief);
    }

    // A conflicting merge of main sends a fix job with it.
    let world = World::new();
    let ticket = world.moved(Moved {
        branch: Some(branch.to_string()),
        ..Moved::default()
    });
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    conflict_on(&world, "c1");
    conflict_in_widget(&world);
    world.run(ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].conflict.is_some());
    let told = format!("{EXISTING_WORK} (PR #1).");
    assert!(fixes[0].brief.contains(&told), "{}", fixes[0].brief);
}

#[test]
fn a_moved_ticket_closed_before_its_first_claim_closes_the_pr_its_branch_already_has() {
    let world = World::new();
    let branch = "fix/widget-count";
    let existing = world
        .github
        .open_pr(&OpenPr {
            draft: false,
            labels: Vec::new(),
            repo: REPO.to_string(),
            branch: branch.to_string(),
            head: sha("c0"),
            title: "Add the widget".to_string(),
            body: String::new(),
        })
        .unwrap();
    let ticket = world.moved(Moved {
        branch: Some(branch.to_string()),
        ..Moved::default()
    });
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "won't do.".to_string(),
            by: "surveyor".to_string(),
        },
    );

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.github.fetch_pr(REPO, existing).unwrap().state,
        PrState::Closed
    );
    // The imported branch is the one cleaned up, not yard/t-<n>.
    assert_eq!(world.git.deleted_branches(), [branch]);
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

/// D-86-1 Q2: a missing or malformed `DESCRIPTION:` line reads as `ok`:
/// no note, and the warning is recorded on the pass's `questions.done`.
#[test]
fn a_description_line_that_does_not_read_sends_no_note_and_is_recorded() {
    let world = World::new();
    let ticket = filed(
        &world,
        Some("flywheel"),
        "## Done when\n\n- [ ] Three items.",
    );
    let warning = "no `DESCRIPTION:` line before the `yard-questions` block: read as ok";
    description_is(&world, Description::Ok, Some(warning));
    assert_eq!(world.run(ticket), done());
    assert_eq!(posts_on(&world, ticket), []);
    let asked = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "questions.done")
        .unwrap();
    assert_eq!(asked.payload["description"], "ok");
    assert_eq!(asked.payload["warning"], warning);
}

/// A pass that asks questions parks on them as before, and its filer's
/// note goes in with the park.
#[test]
fn a_pass_with_questions_parks_and_still_sends_the_note() {
    let world = World::new();
    let ticket = filed(
        &world,
        Some("flywheel"),
        "## Done when\n\n- [ ] Three items.",
    );
    let output = JobOutput::Questions {
        questions: vec!["Refuse or drop a fifth item?".to_string()],
        description: Description::Problem,
        warning: None,
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, output);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Questions);
    let notes: Vec<_> = posts_on(&world, ticket)
        .into_iter()
        .filter(|post| post.kind == PostKind::Note)
        .collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
}

/// An owner answer recorded in a role's session reaches the brief while it
/// counts. Once the owner retracts it, the ticket is parked again on its
/// questions, and the brief of the build that runs after the next answer
/// does not carry it.
#[test]
fn a_retracted_owner_answer_is_absent_from_the_next_brief() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let questions = JobOutput::Questions {
        questions: vec!["Does the widget refuse a fifth item or drop it?".to_string()],
        description: Description::Ok,
        warning: None,
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, questions);
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));

    let said = "Drop it silently";
    let now = world.store.now();
    let unparked = |by: &str| {
        vec![
            Event::QuestionsAnswered { by: by.to_string() }
                .to_row()
                .unwrap(),
            ("unparked".to_string(), serde_json::json!({ "by": by })),
        ]
    };
    let decision = world
        .store
        .record_owner_answer(
            &yard::store::OwnerSaid {
                ticket: Some(ticket),
                topic: None,
                text: said,
                recorded_by: "surveyor",
                said_at: now,
            },
            |_| Ok(Vec::new()),
            |_| unparked("surveyor"),
        )
        .unwrap();
    let retraction = world
        .store
        .retract_decision(&decision.name(), "owner")
        .unwrap();
    assert_eq!(retraction.reparked, Some(ticket));
    // The park is the last record, so yardd launches nothing until a
    // role answers again.
    let rows = world.store.events(ticket).unwrap();
    let last = yard::store::last_record(&rows).unwrap();
    assert_eq!(
        (last.name.as_str(), &last.payload["reason"]),
        ("parked", &serde_json::json!("questions"))
    );

    let answer = "The widget refuses a fifth item with an error";
    world
        .store
        .record_answer(
            ticket,
            yard::store::DecisionKind::Role,
            "surveyor",
            answer,
            |_| Ok(Vec::new()),
            |_| unparked("surveyor"),
        )
        .unwrap();
    assert_eq!(world.run(ticket), done());
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(build.brief.contains(answer));
    assert!(!build.brief.contains(said), "{}", build.brief);
}

/// A console answer the owner gave after an answer recorded in session
/// replaces it, and the brief carries the console answer in its place, not
/// neither.
#[test]
fn a_later_console_answer_is_carried_in_the_brief_in_place_of_the_session_answer() {
    use yard::store::{NewPost, PostKind};
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let questions = JobOutput::Questions {
        questions: vec!["Does the widget refuse a fifth item or drop it?".to_string()],
        description: Description::Ok,
        warning: None,
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, questions);
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));

    let said = "Drop it silently";
    world
        .store
        .record_owner_said(&yard::store::OwnerSaid {
            ticket: Some(ticket),
            topic: None,
            text: said,
            recorded_by: "surveyor",
            said_at: world.store.now(),
        })
        .unwrap();
    world.clock.advance(std::time::Duration::from_millis(5));
    let body = r#"{"topic": "t", "keep_list": false, "title": "Refuse?", "context": [], "options": [{"key": "A", "label": "Refuse", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
    let question = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Question,
            ticket: Some(ticket),
            reply_to: None,
            body: body.into(),
        })
        .unwrap();
    world.clock.advance(std::time::Duration::from_millis(5));
    world
        .store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question.id),
            body: "A. Refuse it with an error".into(),
        })
        .unwrap();
    let by = "surveyor".to_string();
    append(&world, ticket, &Event::QuestionsAnswered { by });
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({ "by": "surveyor" }))
        .unwrap();
    assert_eq!(world.run(ticket), done());
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        build.brief.contains("A. Refuse it with an error"),
        "{}",
        build.brief
    );
    assert!(!build.brief.contains(said), "{}", build.brief);
}

// Holes H4: a conflict with main is repaired every time.

/// A conductor whose jobs set PR 1 conflicting at its `head` when a review
/// job starts, so the merge step after the reviews reads a conflict.
fn conflicting_after_review(world: &World, ticket: TicketId) -> Report {
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    let green = FakeGitHub::snapshot(&head, CheckState::Passed);
    world.github.set_pr(PrNumber(1), green.clone()).unwrap();
    let started = |kind| {
        if kind == JobKind::Review {
            let conflicting = PrSnapshot {
                mergeable: Mergeable::Conflicting,
                ..green.clone()
            };
            world.github.set_pr(PrNumber(1), conflicting)?;
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket).unwrap()
}

#[test]
fn a_conflict_at_the_merge_step_three_times_gets_three_repairs_and_no_park() {
    let world = World::new();
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    let (ticket, report) = conflicting_at_merge(&world, conflict);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    for n in 2..=3 {
        conflict_against(&world, n);
        let report = conflicting_after_review(&world, ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    }
    assert_eq!(times(&world, ticket, "merge.repaired"), 3);
    assert_eq!(times(&world, ticket, "parked"), 0);
    // Each later repair started at the merge step, right after a review.
    let record = world.record(ticket);
    let starts: Vec<_> = record
        .iter()
        .enumerate()
        .filter(|(_, name)| *name == "merge.repair_started")
        .map(|(at, _)| record[at - 1].as_str())
        .collect();
    assert_eq!(starts[1..], ["review.done", "review.done"]);
    let mains: Vec<_> = jobs_of(&world, JobKind::Fix)
        .iter()
        .filter_map(|job| job.conflict.as_ref().map(|c| c.main.clone()))
        .collect();
    assert_eq!(mains, [sha("main1"), sha("main2"), sha("main3")]);
}

#[test]
fn a_repair_that_fails_in_each_way_parks_naming_it_and_the_next_conflict_is_repaired_again() {
    type Setup = fn(&World);
    let ways: [(&str, Setup); 5] = [
        ("the repair job failed", |world| {
            world
                .jobs
                .script(JobKind::Fix, JobState::Failed, JobOutput::None)
        }),
        ("the repair left uncommitted changes", |world| {
            world.git.set_repair(FakeRepair::NoCommit)
        }),
        ("the repair made no merge commit", |world| {
            world.git.set_repair(FakeRepair::Plain)
        }),
        (
            "the repair left conflict markers in src/widget.rs",
            |world| world.git.set_repair(FakeRepair::Markers),
        ),
        ("the repaired merge fails the local check", |world| {
            // The first failure spends the merge's grant to the build.
            for _ in 0..2 {
                let output = local_failure(&["widgets::holds_three"], &[]);
                world.jobs.script(JobKind::Check, JobState::Failed, output);
            }
        }),
    ];
    for (way, setup) in ways {
        let world = World::new();
        let ticket = conflicting_at_ci_wait(&world);
        conflict_in_widget(&world);
        setup(&world);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("{way}: expected a park");
        };
        assert_eq!(report.reason, ParkReason::MergeConflict, "{way}");
        assert!(
            report.seen.starts_with(&format!(
                "merging main main1 conflicts in src/widget.rs, and {way}"
            )),
            "{way}: {}",
            report.seen
        );

        // After the unpark, the next conflict, against a newer main, is
        // repaired again.
        world.git.set_repair(FakeRepair::Merged);
        unpark(&world, ticket);
        conflict_against(&world, 2);
        let repaired = times(&world, ticket, "merge.repaired");
        for _ in 0..3 {
            if times(&world, ticket, "merge.repaired") == repaired + 1 {
                break;
            }
            // GitHub shows the last head pushed, conflicting.
            let pushed = world.git.pushed().last().unwrap().clone();
            conflict_on(&world, &pushed.0);
            let report = world.run(ticket);
            assert!(
                !matches!(report.outcome, Outcome::Park(_)),
                "{way}: {report:?}"
            );
        }
        let fixes = jobs_of(&world, JobKind::Fix);
        let last = fixes.iter().rev().find_map(|job| job.conflict.clone());
        assert_eq!(last.map(|c| c.main), Some(sha("main2")), "{way}");
        assert_eq!(times(&world, ticket, "parked"), 1, "{way}");
    }
}

/// The payload of the ticket's last `merge.resolved`.
fn last_resolved(world: &World, ticket: TicketId) -> serde_json::Value {
    let events = world.store.events(ticket).unwrap();
    let resolved = events.iter().rev().find(|e| e.name == "merge.resolved");
    resolved.expect("a merge.resolved").payload.clone()
}

/// A ticket whose code and behaviour reviews ran, then a conflict in
/// `src/widget.rs` at the merge step, repaired under `measure` with `remerge`
/// as the resolution's shape, then CI green on the repaired head and the
/// ticket run to done.
fn repaired_to_done(
    world: &World,
    measure: MergeMeasure,
    remerge: (Vec<Remerged>, &[&str], Vec<Undone>),
) -> TicketId {
    let (remerged, binary, undone) = remerge;
    world.git.set_remerge(remerged, binary, undone);
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(world);
    world.run(ticket);
    let green = FakeGitHub::snapshot(&sha("c2"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green.clone()).unwrap();
    conflict_in_widget(world);
    let started = |kind| {
        if kind == JobKind::Verify {
            let conflicting = PrSnapshot {
                mergeable: Mergeable::Conflicting,
                ..green.clone()
            };
            world.github.set_pr(PrNumber(1), conflicting)?;
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.config.merge = measure;
    let report = conductor.run(ticket).unwrap();
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(times(world, ticket, "merge.repaired"), 1);
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    let green = FakeGitHub::snapshot(&head, CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    ticket
}

fn widget(added: u32, removed: u32) -> Remerged {
    Remerged {
        path: "src/widget.rs".to_string(),
        conflicted: true,
        added,
        removed,
    }
}

/// The reviews that ran: code reviews, behaviour reviews and `merge`
/// reviews.
fn reviews_run(world: &World) -> (usize, usize, usize) {
    let reviews = jobs_of(world, JobKind::Review);
    let merge = reviews.iter().filter(|r| r.merge_review.is_some()).count();
    let behaviour = jobs_of(world, JobKind::Behaviour).len();
    (reviews.len() - merge, behaviour, merge)
}

#[test]
fn a_resolution_that_keeps_both_sides_records_nothing_added_or_dropped_and_gets_the_merge_review() {
    let world = World::new();
    let ticket = repaired_to_done(
        &world,
        MergeMeasure::default(),
        (vec![widget(0, 0)], &[], vec![]),
    );
    let resolved = last_resolved(&world, ticket);
    assert_eq!(resolved["added"], 0);
    assert_eq!(resolved["dropped"], 0);
    assert!(resolved["full"].is_null(), "{resolved}");
    assert_eq!(reviews_run(&world), (1, 1, 1));
}

#[test]
fn a_resolution_past_a_measure_gets_the_code_and_behaviour_reviews_and_no_merge_review() {
    let other = Remerged {
        path: "src/other.rs".to_string(),
        conflicted: false,
        added: 1,
        removed: 0,
    };
    // The measure, the resolution's shape, and the counts it records.
    type Case = (
        &'static str,
        Vec<Remerged>,
        &'static [&'static str],
        u64,
        u64,
    );
    let cases: [Case; 4] = [
        ("added", vec![widget(101, 0)], &[], 101, 0),
        ("dropped", vec![widget(0, 101)], &[], 0, 101),
        ("unconflicted", vec![widget(0, 0), other], &[], 1, 0),
        ("binary", vec![], &["src/widget.rs"], 0, 0),
    ];
    for (full, remerged, binary, added, dropped) in cases {
        let world = World::new();
        let ticket = repaired_to_done(&world, MergeMeasure::default(), (remerged, binary, vec![]));
        let resolved = last_resolved(&world, ticket);
        assert_eq!(resolved["full"], full, "{resolved}");
        assert_eq!(resolved["added"], added, "{full}: {resolved}");
        assert_eq!(resolved["dropped"], dropped, "{full}: {resolved}");
        assert_eq!(reviews_run(&world), (2, 2, 0), "{full}");
    }
}

#[test]
fn the_repo_s_globs_leave_a_file_out_of_the_counts_or_make_any_change_to_it_full() {
    let measure = MergeMeasure {
        limit: 30,
        uncounted: vec![Glob::parse("Cargo.lock").unwrap()],
        always_full: vec![Glob::parse("docs/*.md").unwrap()],
    };
    let lock = Remerged {
        path: "yard/Cargo.lock".to_string(),
        conflicted: true,
        added: 500,
        removed: 500,
    };
    let world = World::new();
    let ticket = repaired_to_done(&world, measure.clone(), (vec![lock], &[], vec![]));
    let resolved = last_resolved(&world, ticket);
    assert_eq!(
        (&resolved["added"], &resolved["dropped"]),
        (&0.into(), &0.into())
    );
    assert!(resolved["full"].is_null(), "{resolved}");

    let doc = Remerged {
        path: "docs/contracts.md".to_string(),
        conflicted: true,
        added: 1,
        removed: 0,
    };
    let world = World::new();
    let ticket = repaired_to_done(&world, measure, (vec![doc], &[], vec![]));
    assert_eq!(last_resolved(&world, ticket)["full"], "always_full");
    assert_eq!(reviews_run(&world), (2, 2, 0));
}

#[test]
fn the_merge_review_lists_what_the_resolution_undid_under_who_made_it() {
    let world = World::new();
    let undone = vec![
        Undone {
            file: "src/widget.rs".to_string(),
            restored: false,
            main: Some("Widgets hold four".to_string()),
            line: "pub const HOLDS: u32 = 4;".to_string(),
        },
        Undone {
            file: "src/widget.rs".to_string(),
            restored: true,
            main: None,
            line: "fn old_helper() {}".to_string(),
        },
    ];
    let ticket = repaired_to_done(
        &world,
        MergeMeasure::default(),
        (vec![widget(1, 1)], &[], undone),
    );
    let reviews = jobs_of(&world, JobKind::Review);
    let section = reviews
        .iter()
        .find_map(|review| review.merge_review.as_deref())
        .expect("a merge review");
    assert!(
        section.contains(
            "dropped, a line added by main's commit \"Widgets hold four\": \
             `pub const HOLDS: u32 = 4;`"
        ),
        "{section}"
    );
    assert!(
        section.contains(&format!(
            "restored, a line deleted by this ticket ({ticket}): `fn old_helper() {{}}`"
        )),
        "{section}"
    );
}

#[test]
fn the_pr_body_lists_each_repaired_merge_and_the_review_it_had() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_against(&world, 1);
    world.run(ticket);
    let first = world.git.current_head(&world.worktree(ticket)).unwrap();
    conflict_on(&world, &first.0);
    conflict_against(&world, 2);
    world.git.set_remerge(vec![widget(101, 0)], &[], vec![]);
    world.run(ticket);
    let second = world.git.current_head(&world.worktree(ticket)).unwrap();

    let (_, body) = world.github.bodies().pop().expect("a PR body");
    let one = format!(
        "- main main1, conflicted in src/widget.rs, repaired as {first}: one review of the \
         resolution reads it on {first}"
    );
    assert!(body.contains(&one), "{body}");
    let two = format!(
        "- main main2, conflicted in src/widget.rs, repaired as {second}: the code and \
         behaviour reviews ran again on {second}"
    );
    assert!(body.contains(&two), "{body}");
}

#[test]
fn the_third_and_sixth_repair_on_a_ticket_each_report_to_the_taker_of_merge_conflicts() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    world
        .git
        .set_diff_stat("4 files changed, 90 insertions(+), 7 deletions(-)");
    let reports = || {
        world
            .store
            .read_posts(&PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(PostKind::Report),
                open_questions: false,
            })
            .unwrap()
    };
    let mut seen = Vec::new();
    for n in 1..=6 {
        conflict_against(&world, n);
        world.run(ticket);
        let head = world.git.current_head(&world.worktree(ticket)).unwrap();
        conflict_on(&world, &head.0);
        seen.push(reports().len());
    }
    assert_eq!(seen, [0, 0, 1, 1, 1, 2]);
    let posts = reports();
    for (post, count) in posts.iter().zip([3, 6]) {
        assert_eq!(post.sender, "yardd");
        assert_eq!(post.ticket, Some(ticket));
        assert!(
            post.body
                .contains(&format!("has had {count} conflicts with main repaired")),
            "{}",
            post.body
        );
        assert!(
            post.body.contains("4 files changed, 90 insertions(+)"),
            "{}",
            post.body
        );
        assert!(
            post.body.contains("main main3: src/widget.rs"),
            "{}",
            post.body
        );
    }
}

#[test]
fn a_third_repair_whose_report_cannot_be_made_is_not_recorded_and_reports_once_retried() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let reports = || {
        world
            .store
            .read_posts(&PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(PostKind::Report),
                open_questions: false,
            })
            .unwrap()
            .len()
    };
    for n in 1..=2 {
        conflict_against(&world, n);
        world.run(ticket);
        let head = world.git.current_head(&world.worktree(ticket)).unwrap();
        conflict_on(&world, &head.0);
    }
    conflict_against(&world, 3);
    world.git.fail_next_diff_stat();
    let _ = world.conductor("lane-a").run(ticket);
    assert_eq!(times(&world, ticket, "merge.repaired"), 2);
    assert_eq!(reports(), 0);
    // The worker is back, the job's commit is in the worktree: the repair is
    // judged again and reports with it.
    world.git.leave_unchanged();
    world.run(ticket);
    assert_eq!(times(&world, ticket, "merge.repaired"), 3);
    assert_eq!(reports(), 1);
}

#[test]
fn a_conflict_against_the_same_main_after_an_unpark_gets_a_new_repair_job() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NoCommit);
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);

    unpark(&world, ticket);
    world.git.set_repair(FakeRepair::Merged);
    conflict_in_widget(&world);
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
    assert_eq!(times(&world, ticket, "merge.repaired"), 1);
}

/// parks.md section 2: a job that ends `STATUS: BLOCKED environment:` or
/// `denied:` parks with that reason for switchyard, with what it said in
/// `seen`, and no fix, check or second job starts.
#[test]
fn a_blocked_job_of_each_kind_parks_to_switchyard_and_starts_no_fix() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    let cases = [
        (
            Blocked {
                kind: BlockedKind::Environment,
                text: "cargo test killed: signal 9".to_string(),
                command: None,
                cwd: None,
                refused: None,
                reading: Some("available memory 12 MB (read by the worker)".to_string()),
            },
            ParkReason::Environment,
            "environment",
            vec![
                "cargo test killed: signal 9",
                "host reading: available memory 12 MB (read by the worker)",
                "job: ",
                "model: ",
                "head: ",
                "log: ",
            ],
        ),
        (
            Blocked {
                kind: BlockedKind::Denied,
                text: "git push | cwd: /lane | refused by: no pushes".to_string(),
                command: Some("git push".to_string()),
                cwd: Some("/lane".to_string()),
                refused: Some("no pushes".to_string()),
                reading: None,
            },
            ParkReason::Denied,
            "denied",
            vec![
                "command: git push",
                "cwd: /lane",
                "refused: no pushes",
                "model: ",
                "head: ",
                "log: ",
            ],
        ),
    ];
    for (blocked, reason, name, wanted) in cases {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.jobs.script(
            JobKind::Build,
            JobState::Failed,
            JobOutput::Blocked(blocked),
        );
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!((report.step, report.reason), (Step::Build, reason));
        for part in wanted {
            assert!(report.seen.contains(part), "{part} not in {}", report.seen);
        }
        let parked = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .rfind(|row| row.name == "parked")
            .unwrap();
        assert_eq!(parked.payload["reason"], name);
        assert_eq!(parked.payload["for"], "switchyard");
        // The build was the last job: no retry, no check, no fix.
        let kinds = world.job_kinds();
        assert_eq!(kinds.last(), Some(&JobKind::Build), "{kinds:?}");
        assert_eq!(
            kinds.iter().filter(|kind| **kind == JobKind::Build).count(),
            1
        );
        assert!(!kinds.contains(&JobKind::Fix) && !kinds.contains(&JobKind::Check));
    }
}

/// D-304-5: the park alert's Cause of a stop the conductor wrote: the
/// stopping job's stored summary, else the per-reason cause, else the
/// reason's headline. The stops here are the conductor's own `parked` rows;
/// none has a `summary` property.
#[test]
fn a_park_names_the_cause_of_the_stopping_job_then_of_the_reason_then_its_headline() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Build,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Environment,
            text: "cargo test killed: signal 9".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        }),
    );
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    let cause = |ticket| {
        let parks = world.store.parks().unwrap();
        parks
            .into_iter()
            .find(|park| park.ticket == ticket)
            .unwrap()
            .cause
    };
    // The job wrote no summary: the reason's headline.
    assert_eq!(
        cause(ticket),
        "The machine or a tool failed, not the change"
    );
    // A job that ended through `yard job end` with a summary, then a stop: the
    // notice and the row name that summary.
    let said = world.ticket(TicketKind::Task, &[]);
    let run = world.store.start_run(said, "lane-host").unwrap();
    let job = world.store.new_job(run, said, JobKind::Build).unwrap();
    let form = serde_json::json!({
        "blocked": {"kind": "environment", "details": "cargo was killed."},
        "summary": "the box was overloaded"});
    world
        .store
        .end_job_with_form(said, Some(&job.key), &job.key, "blocked", &form.to_string())
        .unwrap();
    world
        .store
        .append_event(
            said,
            "parked",
            &serde_json::json!({"step": "build", "reason": "environment", "seen": "x", "logs": []}),
        )
        .unwrap();
    assert_eq!(cause(said), "the box was overloaded");

    // A park no job wrote names what the stop recorded: the short commit.
    let waiting = no_checks_at_the_pushed_head(&world);
    world.clock.advance(CI_START + Duration::from_secs(90));
    let Outcome::Park(report) = world.run(waiting).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert_eq!(cause(waiting), "no check started on c1");
}

/// parks.md section 3: after every job but a review or verify the worktree
/// is saved to the wip ref and the save is recorded (a reviewer's strays are
/// discarded, never saved: pipeline.md, D-640-1); the branch itself is
/// pushed only at the push step.
#[test]
fn every_job_is_followed_by_a_wip_save_and_the_branch_is_pushed_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    let saves: Vec<_> = events.iter().filter(|e| e.name == "wip.saved").collect();
    let kinds = world.job_kinds();
    let authors: Vec<_> = (1..=kinds.len() as i64)
        .zip(&kinds)
        .filter(|(_, kind)| !matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify))
        .map(|(job, _)| Some(job))
        .collect();
    assert!(authors.len() < kinds.len(), "{kinds:?}");
    assert_eq!(saves.len(), authors.len());
    assert_eq!(world.git.wip_saves().len(), authors.len());
    let after: Vec<_> = saves
        .iter()
        .map(|e| e.payload["after_job"].as_i64())
        .collect();
    assert_eq!(after, authors);
    assert!(saves.iter().all(|e| e.payload["commit"].is_string()));
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A build that succeeded is saved after the conductor commits what it left,
/// so the saved commit is the one `build.done` records, not the head before.
#[test]
fn a_successful_builds_save_is_the_commit_build_done_records() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    let build = built.payload["job"].as_i64().unwrap();
    let saved = events
        .iter()
        .find(|e| e.name == "wip.saved" && e.payload["after_job"].as_i64() == Some(build))
        .unwrap();
    assert_eq!(saved.payload["commit"], built.payload["commit"]);
}

/// A save that fails is recorded as `wip.failed` with its error and fails
/// no job: the ticket goes on as it would have.
#[test]
fn a_failed_wip_save_is_recorded_and_the_ticket_goes_on() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.fail_next_wip_save();

    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    let names: Vec<_> = events.iter().map(|e| e.name.as_str()).collect();
    let failed = names.iter().position(|name| *name == "wip.failed").unwrap();
    assert_eq!(names[failed + 1], "questions.done");
    let payload = &events[failed].payload;
    assert_eq!(payload["after_job"], 1);
    assert!(
        payload["error"].as_str().unwrap().contains("workflow"),
        "{payload}"
    );
    assert_eq!(
        names.iter().filter(|name| **name == "wip.failed").count(),
        1
    );
}

/// A world whose record is a file, so a second connection can add a trigger.
fn file_world(name: &str) -> (World, rusqlite::Connection) {
    let dir = passes_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let world = World {
        passes: dir,
        store: Store::open(&path, clock.clone()).unwrap(),
        clock,
        github: FakeGitHub::new(),
        jobs: FakeJobRunner::new(),
        git: FakeGit::new(),
    };
    (world, rusqlite::Connection::open(&path).unwrap())
}

/// contracts.md, Conductor rule 11: a fix job's end and its `fix.done` are one
/// write, the wip save's record included. When `fix.done` cannot be written,
/// the job stays unfinished and the next pass adopts it: no second fix job.
#[test]
fn a_fix_whose_done_write_fails_is_adopted_not_started_again() {
    let (world, other) = file_world("wip-atomic");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    other
        .execute_batch(
            "CREATE TRIGGER stop BEFORE INSERT ON events WHEN NEW.name = 'fix.done'
             BEGIN SELECT RAISE(ABORT, 'stopped'); END;",
        )
        .unwrap();
    let error = world.conductor("lane-a").run(ticket).unwrap_err();
    assert!(error.to_string().contains("stopped"), "{error}");
    let fix = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == JobKind::Fix)
        .unwrap();
    assert_eq!(fix.state, None, "the fix's end went in without fix.done");
    let saved_for_fix = |name: &str| {
        let events = world.store.events(ticket).unwrap();
        events
            .iter()
            .filter(|e| e.name == name && e.payload["after_job"].as_i64() == Some(fix.id.0))
            .count()
    };
    assert_eq!(saved_for_fix("wip.saved"), 0);

    other.execute_batch("DROP TRIGGER stop;").unwrap();
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(saved_for_fix("wip.saved"), 1);
}

/// A build or fix that succeeded but whose commit fails is still saved: its
/// dirty worktree goes to the wip ref and the record says so, and the job
/// stays unfinished for the next pass to commit.
#[test]
fn a_commit_that_fails_after_a_build_still_saves_the_work() {
    let (world, _other) = file_world("wip-commit");
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.fail_next_commit();
    let error = world.conductor("lane-a").run(ticket).unwrap_err();
    assert!(error.to_string().contains("pre-commit hook"), "{error}");
    let build = (world.store.jobs(ticket).unwrap().into_iter())
        .find(|job| job.kind == JobKind::Build)
        .unwrap();
    let events = world.store.events(ticket).unwrap();
    let saved: Vec<_> = events
        .iter()
        .filter(|e| e.name == "wip.saved" && e.payload["after_job"] == build.id.0)
        .collect();
    assert_eq!(saved.len(), 1, "{events:?}");
    assert_eq!(build.state, None);
}

/// parks.md section 2: a blocked merge repair parks to switchyard, and the
/// plain unpark merges main again and sends a new job, not the failed one.
#[test]
fn a_blocked_merge_repair_gets_a_new_job_after_the_unpark() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    for (kind, reason) in [
        (BlockedKind::Environment, ParkReason::Environment),
        (BlockedKind::Denied, ParkReason::Denied),
    ] {
        let world = World::new();
        let ticket = ci_failed_after_main_moved(&world);
        conflict_against(&world, 1);
        let blocked = Blocked {
            kind,
            text: "stopped by the host".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        };
        world
            .jobs
            .script(JobKind::Fix, JobState::Failed, JobOutput::Blocked(blocked));
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, reason);
        assert!(!world.git.merging());
        assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);

        world.append(
            ticket,
            &Event::Unparked {
                by: "switchyard".to_string(),
                ruling: None,
                findings: Vec::new(),
                not_a_gap: false,
                causes: Default::default(),
                ci_job: None,
                waive_proof: false,
                recheck: false,
            },
        );
        conflict_against(&world, 1);
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
        assert_eq!(times(&world, ticket, "merge.repaired"), 1);
    }
}

/// A blocked merge repair whose work could not be saved to the wip ref is not
/// reset: `reset --hard` would discard it with no copy.
#[test]
fn a_blocked_merge_repair_whose_save_failed_is_not_reset() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);
    conflict_against(&world, 1);
    let blocked = Blocked {
        kind: BlockedKind::Denied,
        text: "git push | cwd: /lane | refused by: no pushes".to_string(),
        command: Some("git push".to_string()),
        cwd: Some("/lane".to_string()),
        refused: Some("no pushes".to_string()),
        reading: None,
    };
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::Blocked(blocked));
    world.git.fail_next_wip_saves(2);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Denied);
    assert!(
        world.git.merging(),
        "the worktree was reset with no saved copy"
    );
    let events = world.store.events(ticket).unwrap();
    let failed = events.iter().filter(|e| e.name == "wip.failed").count();
    assert_eq!(failed, 1);
}

/// The fake job runner, with `pick` running `before` first: it runs after
/// the pass built the job's brief and before the job's start is recorded.
struct EditAtPick<'a> {
    inner: &'a FakeJobRunner,
    before: &'a dyn Fn(JobKind),
    /// Fail the next start of this kind, as a pass that died after recording
    /// the start and before the job's supervisor took it.
    die_at_start: &'a Cell<Option<JobKind>>,
}

impl JobRunner for EditAtPick<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        (self.before)(spec.kind);
        self.inner.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if self.die_at_start.get() == Some(spec.kind) {
            self.die_at_start.set(None);
            return Err(PortError::Failed {
                port: "job_runner",
                message: "the pass died".to_string(),
            });
        }
        self.inner.start(key, spec)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.inner.can_resume(job)
    }
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.inner.resume(key, from, spec, prompt)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.inner.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.inner.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.inner.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }
}

/// Descriptions D3: an edit that lands after the pass built the build's
/// brief and before the build's start is recorded reaches the build. The
/// brief begins with the new text and keeps what followed the old, and the
/// start event names the revision it was built from.
#[test]
fn an_edit_between_the_brief_and_the_start_reaches_the_job() {
    let world = World::new();
    world.jobs.use_model(JobKind::Questions, "q-1", "a");
    world.jobs.use_model(JobKind::Build, "b-1", "a");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let edited = Cell::new(false);
    let before = |kind: JobKind| {
        if kind == JobKind::Build && !edited.replace(true) {
            // The build's job row is reserved: a job of the ticket has not
            // ended, so the edit needs `running`.
            let edit = |running| yard::store::TicketEdit {
                at: Some(1),
                title: Some("The widget holds four items"),
                body: Some("It should hold four items."),
                by: "surveyor",
                running,
            };
            let refused = world.store.edit_ticket(ticket, &edit(false)).unwrap_err();
            assert!(refused.to_string().contains("--running"), "{refused}");
            world.store.edit_ticket(ticket, &edit(true)).unwrap();
        }
    };
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &before,
        die_at_start: &Cell::new(None),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert_eq!(conductor.run(ticket).unwrap(), done());
    assert!(edited.get());

    let started = world.jobs.started();
    let questions = started
        .iter()
        .find(|s| s.kind == JobKind::Questions)
        .unwrap();
    assert!(
        questions
            .brief
            .starts_with("Add the widget\n\nIt should hold three items.\n\n## Amendments"),
        "{}",
        questions.brief
    );
    assert_eq!(questions.revision, 1);
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        build.brief.starts_with(
            "The widget holds four items\n\nIt should hold four items.\n\n## Amendments"
        ),
        "{}",
        build.brief
    );
    assert!(!build.brief.contains("three items"), "{}", build.brief);
    assert_eq!(build.revision, 2);
    // Every job after the build was built from the new text.
    for spec in &started {
        if spec.kind != JobKind::Questions && spec.kind != JobKind::Check {
            assert_eq!(spec.revision, 2, "{:?}", spec.kind);
        }
    }

    let revisions: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "job.model_picked")
        .map(|event| event.payload["revision"].clone())
        .collect();
    assert_eq!(
        revisions[..2],
        [serde_json::json!(1), serde_json::json!(2)],
        "{revisions:?}"
    );
    // The checks have no model to pick: each records its start with the
    // revision its brief was built from, all after the edit.
    let checks: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "job.started")
        .map(|event| event.payload["revision"].clone())
        .collect();
    assert!(!checks.is_empty());
    assert!(
        checks.iter().all(|r| *r == serde_json::json!(2)),
        "{checks:?}"
    );
    // The PR opened later in the same pass carries the new title and body.
    let opened = world.github.opened();
    assert_eq!(opened[0].title, "The widget holds four items");
    assert!(
        opened[0].body.starts_with("It should hold four items."),
        "{}",
        opened[0].body
    );
    // The edit is in the record, with the text it replaced.
    let edit = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "ticket.edited")
        .unwrap();
    assert_eq!(edit.payload["title"], "Add the widget");
    assert_eq!(edit.payload["body"], "It should hold three items.");
    assert_eq!(edit.payload["revision"], 2);
}

/// An edit made at `kind`'s `n`th pick (from 1), with `--running`.
fn edit_at<'a>(
    world: &'a World,
    ticket: TicketId,
    kind: JobKind,
    n: usize,
) -> impl Fn(JobKind) + 'a {
    let seen = Cell::new(0);
    move |picked| {
        if picked == kind {
            seen.set(seen.get() + 1);
            if seen.get() == n {
                let edit = yard::store::TicketEdit {
                    at: Some(1),
                    title: Some("The widget holds four items"),
                    body: Some("It should hold four items."),
                    by: "surveyor",
                    running: true,
                };
                world.store.edit_ticket(ticket, &edit).unwrap();
            }
        }
    }
}

/// An edit that lands after a merge review's brief and section were built and
/// before its start leaves the reviewer one title: the section carries none,
/// and the brief holds the new one.
#[test]
fn an_edit_before_a_merge_review_starts_leaves_the_reviewer_one_title() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    world.run(ticket);
    let green = FakeGitHub::snapshot(&sha("c2"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green.clone()).unwrap();
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    });
    let edit = edit_at(&world, ticket, JobKind::Review, 1);
    let before = |kind: JobKind| {
        if kind == JobKind::Verify {
            let conflicting = PrSnapshot {
                mergeable: Mergeable::Conflicting,
                ..green.clone()
            };
            world.github.set_pr(PrNumber(1), conflicting).unwrap();
        }
        edit(kind);
    };
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &before,
        die_at_start: &Cell::new(None),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket).unwrap();
    let green = FakeGitHub::snapshot(&sha("c3"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    conductor.run(ticket).unwrap();

    let reviews = jobs_of(&world, JobKind::Review);
    let merge = &reviews[1];
    let section = merge.merge_review.as_deref().unwrap();
    assert_eq!(merge.revision, 2);
    assert!(merge.brief.starts_with("The widget holds four items"));
    assert!(!section.contains("Add the widget"), "{section}");
    assert!(
        !section.contains("The widget holds four items"),
        "{section}"
    );
}

/// A title edit that lands after the PR step read the ticket and before
/// GitHub opened the PR reaches the PR's title, not only its body.
#[test]
fn an_edit_while_the_pr_opens_reaches_its_title() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let edit = || {
        let edit = yard::store::TicketEdit {
            at: Some(1),
            title: Some("The widget holds four items"),
            body: None,
            by: "surveyor",
            running: true,
        };
        world.store.edit_ticket(ticket, &edit).unwrap();
    };
    let github = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &edit,
        before_merge: &|| {},
    };
    let conductor = Conductor {
        fresh: None,
        github: &github,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket).unwrap();
    assert_eq!(world.github.opened()[0].title, "Add the widget");
    // The first write is the PR step's; the second is the merge step's,
    // which writes the PR's title again from the ticket (t-644).
    let edited = (PrNumber(1), "The widget holds four items".to_string());
    assert_eq!(world.github.titles(), [edited.clone(), edited]);
}

/// A title edit made while an earlier pass opened the PR, which died before
/// `open_pr.done`: the edit is the ticket's revision when the retry starts, and
/// `open_pr` sets only the body on the PR it finds. The title is set anyway.
#[test]
fn a_retry_of_the_pr_step_sets_the_edited_title_on_the_pr_it_finds() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let pr = world.github.open_pr(&open_pr(&worktree, "c1")).unwrap();
    let edit = yard::store::TicketEdit {
        at: Some(1),
        title: Some("The widget holds four items"),
        body: None,
        by: "surveyor",
        running: true,
    };
    world.store.edit_ticket(ticket, &edit).unwrap();

    assert_eq!(world.run(ticket), done());
    // The first write is the retried PR step's; the second is the merge
    // step's, which writes the PR's title again from the ticket (t-644).
    let edited = (pr, "The widget holds four items".to_string());
    assert_eq!(world.github.titles(), [edited.clone(), edited]);
}

/// A check has no model to pick, so its start is `job.started`: the check's
/// brief is built again from an edit that landed before it.
#[test]
fn an_edit_before_a_check_starts_reaches_the_check_and_its_start_names_the_revision() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let before = edit_at(&world, ticket, JobKind::Check, 1);
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &before,
        die_at_start: &Cell::new(None),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert_eq!(conductor.run(ticket).unwrap(), done());
    let check = world
        .jobs
        .started()
        .into_iter()
        .find(|spec| spec.kind == JobKind::Check)
        .unwrap();
    assert_eq!(check.revision, 2);
    assert!(
        check
            .brief
            .starts_with("The widget holds four items\n\nIt should hold four items."),
        "{}",
        check.brief
    );
    let job = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == JobKind::Check)
        .unwrap();
    let started: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "job.started" && event.payload["job"] == job.id.0)
        .map(|event| event.payload["revision"].clone())
        .collect();
    assert_eq!(started, [serde_json::json!(2)]);
}

/// The start of a build is recorded for revision 1 and the pass dies before
/// the job's supervisor takes it, leaving inputs for revision 1. An edit then
/// lands. The job is discarded and a new one starts on the new text, so no
/// start event names a revision the job's inputs do not hold.
#[test]
fn a_job_whose_inputs_were_written_for_an_older_revision_is_discarded_not_started() {
    let world = World::new();
    world.jobs.use_model(JobKind::Questions, "q-1", "a");
    world.jobs.use_model(JobKind::Build, "b-1", "a");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let die = Cell::new(Some(JobKind::Build));
    let nothing = |_: JobKind| {};
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &nothing,
        die_at_start: &die,
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let died = conductor.run(ticket);
    assert!(
        died.is_err() || matches!(died.as_ref().unwrap().outcome, Outcome::Park(_)),
        "{died:?}"
    );
    let first = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == JobKind::Build)
        .unwrap();
    assert!(first.handle.is_none());
    let edit = yard::store::TicketEdit {
        at: Some(1),
        title: Some("The widget holds four items"),
        body: Some("It should hold four items."),
        by: "surveyor",
        running: true,
    };
    world.store.edit_ticket(ticket, &edit).unwrap();
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({ "by": "surveyor" }))
        .ok();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(!matches!(outcome, Outcome::Park(_)), "{outcome:?}");

    let builds: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Build)
        .collect();
    assert!(builds.len() >= 2, "{builds:?}");
    assert_eq!(builds[0].id, first.id);
    assert_eq!(builds[0].state, Some(JobState::Failed));
    assert!(world.jobs.stopped().contains(&first.key));
    let build = world
        .jobs
        .started()
        .into_iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    assert_eq!(build.revision, 2);
    // No job's start is recorded for two revisions.
    let mut seen = std::collections::HashMap::new();
    for event in world.store.events(ticket).unwrap() {
        if event.name == "job.model_picked" {
            let revision = event.payload["revision"].as_i64().unwrap();
            let job = event.payload["job"].as_i64().unwrap();
            assert_eq!(*seen.entry(job).or_insert(revision), revision);
        }
    }
}

/// Identities ticket 3: every job starts with a lane token of its own,
/// minted under the pass's claim, and every one dies with the claim at
/// `after_merge.done`.
#[test]
fn each_job_starts_with_its_own_lane_token_and_every_one_dies_at_after_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The gate mints the token, once a start is let through.
    let slots = yard::service::gate::BuildSlots::new(8);
    let starts = yard::service::gate::Starts::default();
    let gate = yard::service::gate::Gated {
        jobs: &world.jobs,
        slots: &slots,
        review_slots: None,
        starts: &starts,
        apply_caps: &|| Ok(()),
        clear: &|| {},
        store: &world.store,
        holder: "lane-a",
        lease: LEASE,
        queue: LEASE / 2,
        retry: LEASE,
        spend_factor: yard::config::Limits::DEFAULT.spend_factor,
        need: &|_| yard::service::gate::Need::default(),
    };
    let conductor = world.conductor_over("lane-a", &gate);
    assert_eq!(conductor.run(ticket).unwrap(), done());

    let started = world.jobs.started();
    let tokens: Vec<String> = started
        .iter()
        .map(|spec| spec.token.clone().expect("a job with no token").0)
        .collect();
    let distinct: std::collections::HashSet<&String> = tokens.iter().collect();
    assert_eq!(distinct.len(), tokens.len());
    let mut gens = std::collections::HashSet::new();
    for (spec, token) in started.iter().zip(&tokens) {
        // A review or verify gets a reviewer job's token, good only for its
        // own `yard job end` (`docs/design/pipeline.md`, P4).
        let reviewer = matches!(
            spec.kind,
            JobKind::Review | JobKind::Behaviour | JobKind::Verify
        );
        let (prefix, identity) = match reviewer {
            true => ("yard_reviewer_", "reviewer:t-1"),
            false => ("yard_lane_", "lane:t-1"),
        };
        assert!(token.starts_with(prefix), "{token}");
        let row = world
            .store
            .token_by_hash(&yard::service::actor::hash(token))
            .unwrap()
            .expect("the token's row");
        assert_eq!(row.identity, identity);
        assert!(row.scope.get("job").is_some(), "{:?}", row.scope);
        assert_eq!(row.ticket, Some(ticket));
        gens.insert(row.claim_gen.expect("a gen"));
        assert!(!world.store.token_used(row.id, "socket:1").unwrap());
    }
    assert_eq!(gens.len(), 1);
    assert!(started.iter().any(|spec| spec.kind == JobKind::Review));
    assert!(world.store.live_tokens().unwrap().is_empty());
}

/// t-161, D-161-1: a push that edits a workflow parks for the holder of the
/// `workflows` grant, and its unpark records the role's push.
mod workflow_edit {
    use super::*;
    use yard::ports::git::WorkflowFile;
    use yard::store::{DecisionKind, NewPost, QuestionBody};

    const CI: &str = "on: push\npermissions:\n  contents: read\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test\n";
    const PATH: &str = ".github/workflows/ci.yml";

    /// A world whose store reads the remote branch's head from `remote`.
    fn world(remote: Arc<Mutex<Option<CommitSha>>>) -> World {
        let mut world = World::new();
        let store = std::mem::replace(
            &mut world.store,
            Store::in_memory(world.clock.clone()).unwrap(),
        );
        world.store = store.with_branch_heads(Arc::new(move |repo, branch| {
            assert_eq!(repo, REPO);
            assert!(!branch.is_empty());
            Ok(remote.lock().unwrap().clone())
        }));
        world
    }

    fn file(head: &str, remote: Option<&str>) -> WorkflowFile {
        WorkflowFile {
            path: PATH.to_string(),
            head: Some(head.to_string()),
            remote: remote.map(str::to_string),
            base: Some(CI.to_string()),
        }
    }

    fn held(world: &World, ticket: TicketId) -> serde_json::Value {
        let rows = world.store.events(ticket).unwrap();
        rows.into_iter()
            .rfind(|row| row.name == "push.held")
            .unwrap()
            .payload
    }

    fn refused(world: &World, ticket: TicketId) -> String {
        match world.store.unpark(ticket, "switchyard", || Ok(())) {
            Err(StoreError::Refused { reason, .. }) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_workflow_edit_parks_before_the_push_and_its_unpark_goes_on_at_the_pr() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_workflow_files(&[file(&edited, None)]);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::Push);
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert!(report.seen.contains(PATH), "{}", report.seen);
        assert!(report.seen.contains("--workflows"), "{}", report.seen);
        assert_eq!(world.git.pushed(), Vec::<CommitSha>::new());
        assert_eq!(
            world.record(ticket)[3..],
            ["check.done", "push.held", "parked"]
        );
        // The park alert's Cause names the held workflow.
        let parks = world.store.parks().unwrap();
        assert_eq!(parks[0].cause, format!("it edits {PATH}"));
        let payload = held(&world, ticket);
        assert_eq!(payload["commit"], "c1");
        assert_eq!(payload["paths"], serde_json::json!([PATH]));
        assert_eq!(payload["question"], serde_json::Value::Null);

        // The role has not pushed, or pushed something else: refused, naming
        // both heads.
        assert!(refused(&world, ticket).contains("workflow push is not recorded"));
        *remote.lock().unwrap() = Some(sha("c0"));
        let reason = refused(&world, ticket);
        assert!(reason.contains("c0") && reason.contains("c1"), "{reason}");

        // The role pushed the held head: the unpark records the push.
        *remote.lock().unwrap() = Some(sha("c1"));
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        assert_eq!(
            world.record(ticket)[5..],
            ["parked", "push.done", "unparked"]
        );
        // The release writes the publish node's result as the conductor does.
        let released = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .rfind(|row| row.name == "push.done")
            .unwrap();
        assert_eq!(released.payload["node"], "publish");
        assert_eq!(released.payload["outcome"], "done");

        // The next pass opens the PR for the role's push. Its fix rounds
        // find the workflow already on the remote and do not park again.
        world
            .git
            .set_workflow_files(&[file(&edited, Some(&edited))]);
        assert_eq!(world.run(ticket), done());
        assert_eq!(world.git.pushed(), Vec::<CommitSha>::new());
        assert_eq!(world.github.opened()[0].head, sha("c1"));
        let record = world.record(ticket);
        let at = record.iter().position(|name| name == "unparked").unwrap();
        assert_eq!(record[at + 1], "open_pr.done");
        assert_eq!(record.iter().filter(|name| *name == "parked").count(), 1);
    }

    /// A branch that merged a base whose workflow changed holds those lines
    /// at its head and not on its remote branch: the push compares against
    /// the base, finds no change of the branch's own, and pushes.
    #[test]
    fn a_workflow_change_that_came_from_merging_the_base_is_pushed_not_parked() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote);
        let ticket = world.ticket(TicketKind::Task, &[]);
        // The head equals the base's file; the remote branch has the older one.
        let older = CI.replace("cargo test", "cargo test --lib");
        world.git.set_workflow_files(&[file(CI, Some(&older))]);

        assert_eq!(world.run(ticket), done());
        assert_eq!(world.git.pushed(), [sha("c1")]);
        let record = world.record(ticket);
        assert!(!record.contains(&"push.held".to_string()), "{record:?}");
        assert!(!record.contains(&"parked".to_string()), "{record:?}");
    }

    /// The same branch, after it edits the workflow on top of the merged
    /// base, parks: the edit is its own.
    #[test]
    fn a_workflow_edit_on_top_of_a_merged_base_still_parks() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        // The remote branch holds the merged base's file.
        world.git.set_workflow_files(&[file(&edited, Some(CI))]);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::Push);
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert_eq!(world.git.pushed(), Vec::<CommitSha>::new());
        assert_eq!(held(&world, ticket)["paths"], serde_json::json!([PATH]));
    }

    #[test]
    fn a_permissions_change_waits_for_the_owners_approving_answer() {
        let remote = Arc::new(Mutex::new(Some(sha("c1"))));
        let world = world(remote);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        let payload = held(&world, ticket);
        assert_eq!(payload["permissions"], serde_json::json!([PATH]));
        let question = payload["question"].as_i64().unwrap();
        let post = world.store.post(question).unwrap();
        assert_eq!(post.addressee, "owner");
        assert_eq!(post.kind, PostKind::Question);
        let body = QuestionBody::parse(&post.body).unwrap();
        assert!(body.keep_list);
        // The card shows the change against the base branch's file: the
        // job's new block, the scope in words, and the diff.
        assert!(
            body.title
                .ends_with(&format!("({ticket}): a workflow's permissions change")),
            "{}",
            body.title
        );
        let file = &body.context[0];
        assert!(
            file.contains("jobs:\n  test:\n    permissions:\n      issues: write\n"),
            "{file}"
        );
        assert!(file.contains("- issues is added with write"), "{file}");
        assert!(file.contains("- contents is removed"), "{file}");
        assert_eq!(body.context[1], "Widens: issues.");
        assert!(body.options.iter().all(|option| !option.recommended));
        assert_eq!(body.diffs[0].path, PATH);
        assert!(body.diffs[0].text.contains("+      issues: write\n"));

        // A ratified team decision, a role's note: neither is the owner's.
        world
            .store
            .record_decision(
                ticket,
                DecisionKind::Team,
                "push it",
                None,
                Some("switchyard"),
                Some("surveyor"),
            )
            .unwrap();
        assert!(refused(&world, ticket).contains("owner's approving answer"));
        let note = world.store.record_answer(
            ticket,
            DecisionKind::Role,
            "switchyard",
            "pushed",
            |_| Ok(Vec::new()),
            |_| vec![("unparked".to_string(), serde_json::json!({}))],
        );
        assert!(matches!(note, Err(StoreError::Refused { .. })), "{note:?}");

        // The owner's console answer approving it lifts the hold.
        let answer = world
            .store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some("yardd".to_string()),
                kind: PostKind::Answer,
                ticket: Some(ticket),
                reply_to: Some(question),
                body: "A. Approve the push".to_string(),
            })
            .unwrap();
        world
            .store
            .record_owner_write(answer.id, "phone", true)
            .unwrap();
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["push.done", "unparked"]);
    }

    /// A branch that put a workflow back to the base branch's content passes
    /// the blob compare; GitHub may still refuse the push for want of
    /// `workflows`. That parks `workflow_edit` with no question, and the
    /// role's push is recorded at the unpark like any other.
    #[test]
    fn a_push_github_refuses_for_the_workflows_permission_parks_without_a_question() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.git.refuse_next_push_for_workflows();

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::Push);
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert!(report.seen.contains(PATH), "{}", report.seen);
        let payload = held(&world, ticket);
        assert_eq!(payload["commit"], "c1");
        assert_eq!(payload["paths"], serde_json::json!([PATH]));
        assert_eq!(payload["question"], serde_json::Value::Null);

        assert!(refused(&world, ticket).contains("workflow push is not recorded"));
        *remote.lock().unwrap() = Some(sha("c1"));
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        assert_eq!(world.run(ticket), done());
        assert_eq!(world.github.opened()[0].head, sha("c1"));
    }

    /// `yard unpark --ruling` releases the park like a bare unpark: through
    /// the remote branch check. A branch absent at the park and still absent
    /// is nothing pushed: the ruling is taken, and no push is recorded.
    #[test]
    fn an_unpark_with_a_ruling_checks_the_remote_head_too() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_workflow_files(&[file(&edited, None)]);
        world.run(ticket);

        let unpark = || {
            world.store.unpark_with_ruling(
                ticket,
                DecisionKind::Role,
                "switchyard",
                "pushed it",
                None,
                None,
                false,
                None,
                || Ok(()),
            )
        };
        // Pushed elsewhere since the park: refused.
        *remote.lock().unwrap() = Some(sha("c0"));
        assert!(matches!(unpark(), Err(StoreError::Refused { .. })));
        // Still absent: nothing pushed, so the ruling sends it back.
        *remote.lock().unwrap() = None;
        unpark().unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["parked", "unparked"]);
        world.run(ticket);
        *remote.lock().unwrap() = Some(sha("c2"));
        // Pushed after the send-back: a ruling is refused, a plain unpark goes on.
        assert!(matches!(unpark(), Err(StoreError::Refused { .. })));
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["push.done", "unparked"]);
    }

    /// A confirmed owner answer recorded in a role's session on the ticket,
    /// that holds and names `permissions`, counts as the owner's approval
    /// (identities.md, section 4a, D-269-1). A pending one does not, nor one
    /// naming `spend`, one on another ticket, one naming no keep-list item
    /// (whatever its words), or one the owner retracted.
    #[test]
    fn an_owner_answer_recorded_in_session_lifts_the_permissions_hold() {
        use yard::store::{KeepItem, Terms};
        let remote = Arc::new(Mutex::new(Some(sha("c1"))));
        let world = world(remote);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let other = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);
        world.run(ticket);
        let question = held(&world, ticket)["question"].as_i64().unwrap();
        let record = |on: Option<TicketId>, topic: Option<i64>, item: Option<KeepItem>| {
            world.clock.advance(std::time::Duration::from_millis(5));
            world
                .store
                .record_owner_said_with(
                    &yard::store::OwnerSaid {
                        ticket: on,
                        topic,
                        text: "A. Approve the push",
                        recorded_by: "switchyard",
                        said_at: world.store.now(),
                    },
                    &Terms {
                        asked: Some("May the workflow change be pushed?"),
                        covers: Some("the held push"),
                        keep_list: item,
                        ..Terms::default()
                    },
                )
                .unwrap()
                .name()
        };
        let confirm = |name: &str| world.store.confirm_decision(name, "owner").unwrap();
        let waits = |world: &World| refused(world, ticket).contains("owner's approving answer");

        // On the question, with no keep-list item: pending, and confirmed it
        // still approves nothing.
        let words = record(None, Some(question), None);
        assert!(waits(&world));
        confirm(&words);
        assert!(waits(&world));
        for (on, item) in [(ticket, KeepItem::Spend), (other, KeepItem::Permissions)] {
            let name = record(Some(on), None, Some(item));
            confirm(&name);
            assert!(waits(&world), "{name}");
        }
        let approval = record(Some(ticket), None, Some(KeepItem::Permissions));
        assert!(waits(&world), "pending approves nothing");
        confirm(&approval);
        // The owner takes it back: it no longer counts.
        world.store.retract_decision(&approval, "owner").unwrap();
        assert!(waits(&world));
        let approval = record(Some(ticket), None, Some(KeepItem::Permissions));
        assert!(waits(&world));
        confirm(&approval);
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["push.done", "unparked"]);
    }

    const RULING: &str = "Leave the workflow as it is; run the new test from the existing job.";

    /// `yard unpark --ruling` by switchyard, as the console's unpark with a
    /// note records it.
    fn rule(world: &World, ticket: TicketId) -> Result<yard::store::Decision, StoreError> {
        world.store.unpark_with_ruling(
            ticket,
            DecisionKind::Role,
            "switchyard",
            RULING,
            None,
            None,
            false,
            None,
            || Ok(()),
        )
    }

    fn ruling_refused(world: &World, ticket: TicketId) -> String {
        match rule(world, ticket) {
            Err(StoreError::Refused { reason, .. }) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// A ticket parked `workflow_edit` at the push of `c1`, with the remote
    /// branch at `remote` when the compare read it.
    fn parked_edit(world: &World, remote: Option<&str>) -> TicketId {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_remote_head(remote);
        world.git.set_workflow_files(&[file(&edited, None)]);
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        ticket
    }

    fn fixes(world: &World) -> Vec<yard::ports::job_runner::JobSpec> {
        world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Fix)
            .collect()
    }

    fn facts(world: &World, ticket: TicketId) -> yard::conductor::Facts {
        let events: Vec<Event> = world
            .store
            .events(ticket)
            .unwrap()
            .iter()
            .map(|row| Event::from_row(row).unwrap())
            .collect();
        yard::conductor::Facts::fold(&events)
    }

    /// parks.md section 3b, the first table's second row: a ruling with
    /// nothing pushed starts one fix job with the ruling and the paths in
    /// its brief. A fix that takes the change out goes to the check and is
    /// pushed with the conductor's token, and it is no review round.
    #[test]
    fn a_ruling_with_nothing_pushed_sends_the_change_back_to_a_fix_job() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = parked_edit(&world, None);
        assert_eq!(held(&world, ticket)["remote"], serde_json::Value::Null);

        let decision = rule(&world, ticket).unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["parked", "unparked"]);
        assert_eq!(
            world.store.decisions(ticket).unwrap()[0].name(),
            decision.name()
        );

        // The fix takes the workflow change out.
        world.git.set_workflow_files(&[file(CI, None)]);
        world.run(ticket);
        let fixes = fixes(&world);
        assert_eq!(fixes.len(), 1);
        let brief = &fixes[0].brief;
        assert!(brief.contains(RULING), "{brief}");
        assert!(brief.contains(&decision.name()), "{brief}");
        assert!(
            brief.contains("## The workflow change was sent back"),
            "{brief}"
        );
        assert!(brief.contains(PATH), "{brief}");
        assert!(fixes[0].findings.is_empty());
        let record = world.record(ticket);
        let fixed = record.iter().position(|name| name == "fix.done").unwrap();
        let after = &record[fixed..];
        assert!(after.contains(&"check.done".to_string()), "{record:?}");
        assert!(after.contains(&"push.done".to_string()), "{record:?}");
        assert_eq!(world.git.pushed(), [sha("c2")]);
        assert_eq!(record.iter().filter(|name| *name == "parked").count(), 1);
        // No review asked for it: the round count stays where it was.
        assert_eq!(facts(&world, ticket).fixes, 0);
    }

    /// A fix that keeps the workflow change parks `workflow_edit` again at
    /// the push, holding its own head.
    #[test]
    fn a_fix_that_keeps_the_workflow_change_parks_again() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = parked_edit(&world, None);
        rule(&world, ticket).unwrap();

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert_eq!(report.step, Step::Push);
        assert_eq!(fixes(&world).len(), 1);
        assert_eq!(held(&world, ticket)["commit"], "c2");
        assert!(world.git.pushed().is_empty());
        assert_eq!(facts(&world, ticket).fixes, 0);
    }

    /// The first row: the remote branch at the held head releases the park
    /// by a plain unpark. A ruling is refused, so a send-back whose head
    /// was pushed after the card was drawn does not go on with the change
    /// (t-618).
    #[test]
    fn a_ruling_after_the_held_head_was_pushed_is_refused_and_a_plain_unpark_goes_on() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = parked_edit(&world, None);
        *remote.lock().unwrap() = Some(sha("c1"));

        let reason = ruling_refused(&world, ticket);
        assert!(reason.contains("already on the remote"), "{reason}");
        assert!(world.store.parked(ticket).unwrap());
        assert!(!world.record(ticket).contains(&"push.done".to_string()));

        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["push.done", "unparked"]);
        world.git.set_workflow_files(&[file(
            &CI.replace("cargo test", "cargo test --all"),
            Some(&CI.replace("cargo test", "cargo test --all")),
        )]);
        assert_eq!(world.run(ticket), done());
        assert!(fixes(&world).is_empty());
        assert_eq!(world.github.opened()[0].head, sha("c1"));
    }

    /// The third row: a plain unpark with nothing pushed is refused, naming
    /// both shas.
    #[test]
    fn a_plain_unpark_with_nothing_pushed_is_refused_naming_both_shas() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote);
        let ticket = parked_edit(&world, Some("c0"));
        assert_eq!(held(&world, ticket)["remote"], "c0");

        let reason = refused(&world, ticket);
        assert!(
            reason.contains("at c0") && reason.contains("c1"),
            "{reason}"
        );
        assert_eq!(world.record(ticket).last().unwrap(), "parked");
    }

    /// The fourth row: a commit pushed between the park and the unpark that
    /// is not the held head refuses a plain unpark and a ruling alike,
    /// naming the three shas.
    #[test]
    fn a_push_of_another_commit_since_the_park_is_refused_naming_three_shas() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote.clone());
        let ticket = parked_edit(&world, Some("c0"));
        *remote.lock().unwrap() = Some(sha("c9"));

        for reason in [refused(&world, ticket), ruling_refused(&world, ticket)] {
            for named in ["c9", "c1", "c0"] {
                assert!(reason.contains(named), "{named}: {reason}");
            }
        }
        assert!(world.store.decisions(ticket).unwrap().is_empty());
        assert_eq!(world.record(ticket).last().unwrap(), "parked");
        assert!(fixes(&world).is_empty());
    }

    /// The remote at the park is read from `push.held`: after yardd starts
    /// again, whatever git reads now, a ruling with the branch where it was
    /// starts the fix job.
    #[test]
    fn after_a_restart_a_ruling_still_starts_the_fix_job() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote);
        let ticket = parked_edit(&world, Some("c0"));
        world.git.set_remote_head(Some("c5"));

        let restarted = restart_yardd(&world);
        rule(&world, ticket).unwrap();
        world.git.set_workflow_files(&[file(CI, None)]);
        restarted.run(&world, ticket).unwrap();
        assert_eq!(fixes(&world).len(), 1);
    }

    /// A `push.held` from before `remote` was kept refuses a ruling: nothing
    /// says whether anything was pushed.
    #[test]
    fn a_push_held_without_the_remote_refuses_a_ruling() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        let (name, payload) = Event::Parked(yard::conductor::ParkReport {
            step: Step::Push,
            reason: ParkReason::WorkflowEdit,
            seen: "The push of c1 edits a workflow".to_string(),
            logs: Vec::new(),
        })
        .to_row()
        .unwrap();
        let held = serde_json::json!({
            "commit": "c1",
            "branch": "yard/t-1",
            "paths": [PATH],
            "permissions": [],
            "question": null,
        });
        world
            .store
            .append_event(ticket, "push.held", &held)
            .unwrap();
        world.store.append_event(ticket, &name, &payload).unwrap();

        let reason = ruling_refused(&world, ticket);
        assert!(reason.contains("close the ticket"), "{reason}");
        assert!(reason.contains("push c1"), "{reason}");
        assert!(world.store.decisions(ticket).unwrap().is_empty());
    }

    /// A `permissions:` question the park opened is closed by yardd once the
    /// ticket's next push holds no `permissions:` change, here a push held
    /// again for a workflow edit of another kind.
    #[test]
    fn a_withdrawn_permissions_change_closes_its_question() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);
        world.run(ticket);
        let first = held(&world, ticket)["question"].as_i64().unwrap();
        assert!(world.store.topic(first).unwrap().open);

        rule(&world, ticket).unwrap();
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_workflow_files(&[file(&edited, None)]);
        world.run(ticket);
        assert_eq!(held(&world, ticket)["question"], serde_json::Value::Null);
        let topic = world.store.topic(first).unwrap();
        assert!(!topic.open);
        let closed = topic.replies.last().unwrap();
        assert_eq!(closed.kind, PostKind::Closed);
        assert_eq!(closed.sender, "yardd");
        assert!(closed.body.contains("withdrawn"), "{}", closed.body);
    }

    /// The owner's approval of one park's question does not carry to a
    /// later park: a later `permissions:` change asks again, and its unpark
    /// waits on the new answer.
    #[test]
    fn an_earlier_approving_answer_does_not_satisfy_a_later_park() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);
        world.run(ticket);
        let first = held(&world, ticket)["question"].as_i64().unwrap();
        let answer = world
            .store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some("yardd".to_string()),
                kind: PostKind::Answer,
                ticket: Some(ticket),
                reply_to: Some(first),
                body: "A. Approve the push".to_string(),
            })
            .unwrap();
        world
            .store
            .record_owner_write(answer.id, "phone", true)
            .unwrap();

        // A ruling sends the change back; the fix keeps the `permissions:`
        // change, and the push parks again.
        rule(&world, ticket).unwrap();
        world.run(ticket);
        let second = held(&world, ticket)["question"].as_i64().unwrap();
        assert_ne!(second, first);
        let pushed = held(&world, ticket)["commit"].as_str().unwrap().to_string();
        *remote.lock().unwrap() = Some(sha(&pushed));
        assert!(refused(&world, ticket).contains(&format!("question {second}")));
    }

    /// A question also closes when the next push goes through with no
    /// workflow change at all.
    #[test]
    fn a_push_with_no_workflow_change_closes_the_parks_question() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);
        world.run(ticket);
        let question = held(&world, ticket)["question"].as_i64().unwrap();
        rule(&world, ticket).unwrap();
        world.git.set_workflow_files(&[file(CI, None)]);
        world.run(ticket);
        assert_eq!(world.git.pushed(), [sha("c2")]);
        assert!(!world.store.topic(question).unwrap().open);
    }

    /// A ticket parked at its push, then closed: the close's save holds the
    /// workflow change too.
    fn closing_with_edit(world: &World) -> TicketId {
        let ticket = parked_edit(world, None);
        world.git.set_closed_workflows(&[PATH]);
        world
            .store
            .request_close(
                ticket,
                "close.requested",
                &serde_json::json!({"reason": "split into t-9.", "by": "coordinator"}),
            )
            .unwrap();
        ticket
    }

    /// parks.md section 3b, closing the ticket: the save is compared first,
    /// and a workflow change parks `workflow_edit` with no push tried. A
    /// ruling on that park is refused and leaves it as it is (D-262-1); an
    /// unpark before the taker's push is refused by GitHub and leaves the
    /// park with the refusal; an unpark after it saves with yardd's token
    /// and finishes the close, the worktree changed since included.
    #[test]
    fn a_close_whose_save_changes_a_workflow_parks_for_the_taker_and_closes_after_its_push() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = closing_with_edit(&world);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert_eq!(report.step, Step::AfterMerge);
        for named in ["refs/yard/closed/t-1", "saved-t-1", PATH] {
            assert!(report.seen.contains(named), "{named}: {}", report.seen);
        }
        assert_eq!(world.git.save_attempts(), 0);
        let events = world.store.events(ticket).unwrap();
        let park = events.last().unwrap();
        // The reason's taker, not the closer.
        assert_eq!(park.payload["for"], "switchyard");
        let close_held = events.iter().rfind(|row| row.name == "close.held").unwrap();
        assert_eq!(close_held.payload["commit"], "saved-t-1");
        assert!(world.git.has_worktree(ticket));
        assert_ne!(
            world.store.ticket(ticket).unwrap().state,
            TicketState::Closed
        );

        // D-262-1: a ruling is refused, names both ways on, and the park
        // stays as it is.
        let before = world.store.events(ticket).unwrap().len();
        let reason = ruling_refused(&world, ticket);
        assert!(reason.contains("refs/yard/closed/t-1"), "{reason}");
        assert!(reason.contains("yard park move"), "{reason}");
        assert_eq!(world.store.events(ticket).unwrap().len(), before);
        assert!(world.store.decisions(ticket).unwrap().is_empty());
        assert!(world.store.parked(ticket).unwrap());

        // Unparked before anyone pushed: GitHub refuses the save, and the
        // ticket parks again with the refusal.
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert!(report.seen.contains("refusing to allow"), "{}", report.seen);
        assert_eq!(world.git.save_attempts(), 1);
        assert!(world.git.has_worktree(ticket));

        // The taker pushes the commit to the ref; the worktree changes
        // after; the unpark saves again and the close goes on.
        world.git.push_closed_by_hand(ticket, &[PATH]);
        world.git.set_uncommitted(&["src/late.rs"]);
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        world.run(ticket);
        // The save is of the worktree as it is now, not the taker's snapshot.
        assert_eq!(world.git.saved_paths(ticket), vec!["src/late.rs"]);
        let record = world.record(ticket);
        let unparked = record.iter().rposition(|name| name == "unparked").unwrap();
        assert!(
            record[unparked..].contains(&"close.saved".to_string()),
            "{record:?}"
        );
        assert_eq!(record.last().unwrap(), "after_merge.done");
        assert_eq!(
            world.store.ticket(ticket).unwrap().state,
            TicketState::Closed
        );
        assert!(!world.git.has_worktree(ticket));
    }

    /// A save GitHub refuses for want of `workflows` that the compare did
    /// not foresee parks `workflow_edit` with GitHub's message.
    #[test]
    fn a_save_github_refuses_for_workflows_parks_workflow_edit_with_its_message() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = parked_edit(&world, None);
        world
            .store
            .request_close(
                ticket,
                "close.requested",
                &serde_json::json!({"reason": "not wanted.", "by": "coordinator"}),
            )
            .unwrap();
        world.git.refuse_next_save_for_workflows();

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert_eq!(report.step, Step::AfterMerge);
        assert!(report.seen.contains("refusing to allow"), "{}", report.seen);
        assert!(report.seen.contains(PATH), "{}", report.seen);
        assert_eq!(world.git.save_attempts(), 1);
    }

    /// `yard park bundle`'s store half: the park's commit and the ref to
    /// push it to, for its taker only; refused on any other park.
    #[test]
    fn a_bundle_is_the_parks_commit_for_its_taker_only() {
        let world = world(Arc::new(Mutex::new(None)));
        let other = world.ticket(TicketKind::Task, &[]);
        let ticket = parked_edit(&world, None);
        let taker = world.store.events(ticket).unwrap().last().unwrap().payload["for"]
            .as_str()
            .unwrap()
            .to_string();

        let (commit, to) = world.store.bundle_commit(ticket, &taker).unwrap();
        assert_eq!(commit, sha("c1"));
        assert_eq!(to, "refs/heads/yard/t-2");
        let refused = world.store.bundle_commit(ticket, "flywheel").unwrap_err();
        assert!(refused.to_string().contains("only its taker"), "{refused}");
        let refused = world.store.bundle_commit(other, &taker).unwrap_err();
        assert!(
            refused.to_string().contains("not parked workflow_edit"),
            "{refused}"
        );

        // The close's park holds the commit its save would have pushed.
        world.git.set_closed_workflows(&[PATH]);
        world
            .store
            .request_close(
                ticket,
                "close.requested",
                &serde_json::json!({"reason": "split.", "by": "coordinator"}),
            )
            .unwrap();
        world.run(ticket);
        let (commit, to) = world.store.bundle_commit(ticket, &taker).unwrap();
        assert_eq!(commit, sha("saved-t-2"));
        assert_eq!(to, "refs/yard/closed/t-2");

        // Released, it holds nothing to bundle.
        world.store.unpark(ticket, &taker, || Ok(())).unwrap();
        assert!(world.store.bundle_commit(ticket, &taker).is_err());
    }

    #[test]
    fn a_new_workflow_with_no_permissions_key_asks_the_owner() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        let bare = "on: push\njobs:\n  a:\n    runs-on: x\n";
        world.git.set_workflow_files(&[WorkflowFile {
            path: ".github/workflows/new.yml".to_string(),
            head: Some(bare.to_string()),
            remote: None,
            base: None,
        }]);
        world.run(ticket);
        assert!(held(&world, ticket)["question"].is_i64());
    }
}

// Order O6 (`docs/design/order.md`, section 4): what fails on a red main is
// main's, not the ticket's.

/// The PR at `head` with each check in `failed` failed on Actions run 1.
fn failing(head: &str, failed: &[&str]) -> yard::ports::github::PrSnapshot {
    let mut snapshot = FakeGitHub::snapshot(&sha(head), CheckState::Failed);
    let check = snapshot.checks[0].clone();
    snapshot.checks = failed
        .iter()
        .map(|name| yard::ports::github::Check {
            name: name.to_string(),
            ..check.clone()
        })
        .collect();
    snapshot
}

/// A ticket whose PR at `c1` waited on its checks and now fails `failed`,
/// with main red at `m-red`, failing `on_main`.
fn failing_on_red_main(world: &World, failed: &[&str], on_main: &[&str]) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::ChecksPending,
            ..
        }
    ));
    world.github.set_main_red("m-red", on_main);
    world
        .github
        .set_pr(PrNumber(1), failing("c1", failed))
        .unwrap();
    ticket
}

fn waits_main_red(outcome: &Outcome, what: &str) -> bool {
    matches!(outcome, Outcome::Wait { on: Wait::MainRed(on), .. } if on == what)
}

#[test]
fn a_head_failing_only_what_fails_on_a_red_main_waits_and_is_checked_again_once_it_is_green() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci"]);

    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    // Waiting again changes nothing: no rerun, fix or park.
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    assert!(world.github.reruns().is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    // The wait holds `main:<repo>` for the ticket (D-147-1).
    let open = world.store.open_conditions().unwrap();
    let main = open.iter().find(|c| c.name == format!("main:{REPO}"));
    assert_eq!(main.map(|c| c.tickets.clone()), Some(vec![ticket]));

    // Main is green with its fix: merged in, checked, pushed and waited on.
    world.github.set_base(BaseCi::Green);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(
        from_ci_merge(&world.record(ticket), 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    assert!(world.github.reruns().is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
}

#[test]
fn a_second_check_failing_on_main_later_joins_what_the_head_waits_on() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci"]);
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");

    // `lint` fails on main too now, and on the head.
    world.github.set_main_red("m-red-2", &["ci", "lint"]);
    world
        .github
        .set_pr(PrNumber(1), failing("c1", &["ci", "lint"]))
        .unwrap();
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci, lint"), "{outcome:?}");
    assert!(world.github.reruns().is_empty());
}

#[test]
fn a_head_failing_a_check_that_passes_on_a_red_main_goes_on_as_on_a_green_one() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci", "lint"], &["ci"]);

    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(world.github.reruns(), [sha("c1")]);
}

#[test]
fn only_main_checks_count_as_what_fails_on_a_red_main() {
    fn main_checks(world: &World) -> Conductor<'_> {
        let mut conductor = world.conductor("lane-a");
        conductor.config.main_checks = vec!["ci".to_string()];
        conductor
    }
    // `lint` fails on main, but main's redness is `ci`'s: a head failing
    // only `lint` is the ticket's to fix.
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["lint"], &["ci", "lint"]);
    let outcome = main_checks(&world).run(ticket).unwrap().outcome;
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(outcome, rerun);

    // A head failing only `ci` waits on main.
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci", "lint"]);
    let outcome = main_checks(&world).run(ticket).unwrap().outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    assert!(world.github.reruns().is_empty());
}

#[test]
fn a_fix_that_ends_blocked_on_a_red_main_counts_no_round_and_its_check_runs_again_once_main_is_green()
 {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("The widget drops items.".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The build's check passes; the fix's fails, as main's does.
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    let output = local_failure(&["widgets::on_main"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world
        .jobs
        .script(JobKind::Fix, JobState::Succeeded, JobOutput::None);
    let blocked = JobOutput::MainRed {
        what: "widgets::on_main fails on main".to_string(),
    };
    world.jobs.script(JobKind::Fix, JobState::Failed, blocked);
    // Main turns red once the fix round is under way.
    world.github.set_main_red("m-red", &["ci"]);

    let outcome = drive(&world, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    let record = world.record(ticket);
    let fixed = record.iter().position(|name| name == "fix.done").unwrap();
    assert_eq!(
        record[fixed..],
        ["fix.done", "check.failed", "check.main_red"]
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    assert!(fixes[1].brief.contains("Main is red"), "{}", fixes[1].brief);
    assert!(
        fixes[1].brief.contains("m-red: ci fail"),
        "{}",
        fixes[1].brief
    );
    assert!(!fixes[0].brief.contains("Main is red"));

    // Green: main is merged in and the check runs on the merge, with no
    // second repair and no new round.
    world.github.set_base(BaseCi::Green);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert_eq!(drive(&world, ticket), Outcome::Done);
    let record = world.record(ticket);
    let blocked = record.iter().position(|n| n == "check.main_red").unwrap();
    assert_eq!(
        record[blocked..blocked + 4],
        [
            "check.main_red",
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
    let rounds = record.iter().filter(|name| *name == "fix.done").count();
    assert_eq!(rounds, 1);
}

#[test]
fn a_local_failure_the_base_shares_while_main_is_red_waits_for_main_and_is_checked_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The failed test fails on the base too, and main's CI is red, so the
    // host is not at fault: no host ticket, no fix and no park.
    let output = local_failure(&["widgets::on_main"], &["widgets::on_main"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world.github.set_main_red("m-red", &["ci"]);

    let outcome = drive(&world, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    let record = world.record(ticket);
    assert_eq!(record.last().unwrap(), "check.main_red");
    assert!(!record.contains(&"parked".to_string()));
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(
        world
            .store
            .list_tickets()
            .unwrap()
            .iter()
            .all(|t| !t.title.starts_with("Host fails"))
    );

    world.github.set_base(BaseCi::Green);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert_eq!(drive(&world, ticket), Outcome::Done);
    let record = world.record(ticket);
    let blocked = record.iter().position(|n| n == "check.main_red").unwrap();
    assert_eq!(
        record[blocked + 1],
        "wait_ci.merged_main_before_rerun",
        "{record:?}"
    );
}

/// A ticket whose fix round's local check failed and whose repair is next,
/// with main red at `m-red`, failing `ci`. The repair jobs are the caller's
/// to script.
fn repair_due_on_red_main(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("The widget drops items.".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    let output = local_failure(&["widgets::on_main"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world
        .jobs
        .script(JobKind::Fix, JobState::Succeeded, JobOutput::None);
    world.github.set_main_red("m-red", &["ci"]);
    ticket
}

fn blocked_on_main() -> JobOutput {
    JobOutput::MainRed {
        what: "widgets::on_main fails on main".to_string(),
    }
}

#[test]
fn a_repair_retried_after_a_refusal_that_ends_blocked_on_main_counts_no_round_and_does_not_park() {
    let world = World::new();
    let ticket = repair_due_on_red_main(&world);
    // The repair's first job never reaches a model; its retry is blocked.
    refused(&world, JobKind::Fix);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, blocked_on_main());

    let outcome = drive(&world, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    let record = world.record(ticket);
    assert_eq!(record.last().unwrap(), "check.main_red");
    assert!(!record.contains(&"parked".to_string()));
    assert_eq!(retries(&world, ticket).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 3);
    assert_eq!(record.iter().filter(|name| *name == "fix.done").count(), 1);
}

#[test]
fn a_repair_that_fails_for_another_reason_parks_after_one_job() {
    let world = World::new();
    let ticket = repair_due_on_red_main(&world);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);

    let Outcome::Park(report) = drive(&world, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
}

#[test]
fn a_repair_blocked_on_main_waits_through_a_pending_main_and_goes_on_only_when_it_is_green() {
    let world = World::new();
    let ticket = repair_due_on_red_main(&world);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, blocked_on_main());
    let outcome = drive(&world, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    let checks = jobs_of(&world, JobKind::Check).len();

    // Main has a new commit whose checks are still running, none failed
    // yet: it is not green, so the ticket keeps waiting.
    world.github.set_main_red("m-new", &[]);
    world.github.set_base(BaseCi::Pending);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let outcome = world.run(ticket).outcome;
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MainRed(_),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), checks);
    assert!(
        !world
            .record(ticket)
            .contains(&"wait_ci.merged_main_before_rerun".to_string())
    );

    world.github.set_base(BaseCi::Green);
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert!(
        world
            .record(ticket)
            .contains(&"wait_ci.merged_main_before_rerun".to_string())
    );
}

/// repos.md section 4: a check that is still running is not red, nor is one
/// that failed outside `main_checks`. A wait on a red main ends once the
/// counted failure is gone, though an unrelated check still runs.
#[test]
fn a_repair_blocked_on_main_goes_on_when_only_an_outside_check_failed_and_others_still_run() {
    let world = World::new();
    let ticket = repair_due_on_red_main(&world);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, blocked_on_main());
    let mut conductor = world.conductor("lane-a");
    conductor.config.main_checks = vec!["ci".to_string()];
    let outcome = drive_with(&world, &conductor, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");

    // `nightly` failed on main's new head and another check still runs: GitHub
    // reads it as pending, and no check of `main_checks` failed.
    world.github.set_main_red("m-new", &["nightly"]);
    world.github.set_base(BaseCi::Pending);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    drive_with(&world, &conductor, ticket);
    assert!(
        world
            .record(ticket)
            .contains(&"wait_ci.merged_main_before_rerun".to_string())
    );
}

#[test]
fn a_head_failing_what_failed_on_a_main_still_running_other_checks_waits_for_it() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci"]);
    // GitHub reports a main with one failed and one running check as pending.
    world.github.set_base(BaseCi::Pending);

    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    assert!(world.github.reruns().is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
}

#[test]
fn a_ticket_that_stops_waiting_on_main_while_main_stays_red_stops_holding_its_condition() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci"]);
    let holders = |world: &World| {
        let open = world.store.open_conditions().unwrap();
        let main = open.iter().find(|c| c.name == format!("main:{REPO}"));
        main.map(|c| c.tickets.clone())
    };
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    assert_eq!(holders(&world), Some(vec![ticket]));

    // Main's newest red commit now fails `lint` and passes `ci`, so the
    // head's `ci` failure is its own again and goes the normal way.
    world.github.set_main_red("m-red-2", &["lint"]);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(holders(&world), None);
}

/// The limit message the quota tests' jobs print, with the reset they
/// capture.
const LIMIT: &str = r"usage limit reached(?: until (?P<reset>\d+))?";

/// `world`'s conductor, with [`LIMIT`] as the one limit pattern.
fn with_limits(world: &World) -> Conductor<'_> {
    let mut conductor = world.conductor("lane-a");
    conductor.config.quota.limit_patterns = vec![LIMIT.to_string()];
    conductor
}

/// A `kind` job that fails on its provider's limit, with `text` its output.
fn hits_limit(world: &World, kind: JobKind, text: &str) {
    world
        .jobs
        .script_text(kind, JobState::Failed, JobOutput::None, text);
}

/// The models of the ticket's `kind` jobs, oldest first.
fn models_of(world: &World, ticket: TicketId, kind: JobKind) -> Vec<String> {
    let jobs = world.store.jobs(ticket).unwrap();
    jobs.into_iter()
        .filter(|job| job.kind == kind)
        .filter_map(|job| job.model)
        .collect()
}

/// The `rule` of each of the ticket's `job.retried`, oldest first.
fn retry_rules(world: &World, ticket: TicketId) -> Vec<String> {
    retries(world, ticket)
        .iter()
        .map(|retry| retry["rule"].as_str().unwrap().to_string())
        .collect()
}

fn holders_of(world: &World, name: &str) -> Option<Vec<TicketId>> {
    let open = world.store.open_conditions().unwrap();
    open.into_iter()
        .find(|open| open.name == name)
        .map(|open| open.tickets)
}

/// M2 (moved from M1, D-56-1): with every entry of the ticket's tier
/// depleted, the ticket waits on `quota:build` and no other tier's entry is
/// used.
#[test]
fn with_every_entry_of_its_tier_depleted_a_ticket_waits_and_takes_no_other_tier() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-medium", "a")]);
    let deep = vec![entry("d-large", "d"), entry("e-large", "e")];
    world.jobs.use_list(JobKind::Build, Tier::Deep, deep);
    let later = Timestamp(10_000_000);
    world.store.quota_depleted("p-d", later).unwrap();
    world.store.quota_depleted("p-e", later).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_tier(ticket, Tier::Deep, "surveyor")
        .unwrap();

    let outcome = with_limits(&world).run(ticket).unwrap().outcome;

    let Outcome::Wait {
        step: Step::Build,
        on: Wait::Quota(JobKind::Build, out),
    } = &outcome
    else {
        panic!("expected a quota wait at the build: {outcome:?}");
    };
    assert_eq!(out.len(), 2, "{out:?}");
    assert!(models_of(&world, ticket, JobKind::Build).is_empty());
    assert!(!world.job_kinds().contains(&JobKind::Build));
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    assert_eq!(holders_of(&world, "quota:build"), Some(vec![ticket]));
    let open = world.store.open_conditions().unwrap();
    let detail = open[0].detail.as_deref().unwrap();
    assert!(detail.contains("p-d depleted until"), "{detail}");
}

/// F-3290: a ticket whose first job was ended unstarted for want of an
/// entry has started no work, so a `critical` reading still keeps it from
/// launching on the next pass: the pass waits again and runs no job.
#[test]
fn a_first_job_that_waited_on_critical_quota_waits_again_on_the_next_pass() {
    let world = World::new();
    // The ticket's first job is its questions pass: it and the build share
    // the one entry whose provider is critical.
    for kind in [JobKind::Questions, JobKind::Build] {
        world
            .jobs
            .use_list(kind, Tier::Normal, vec![entry("c-1", "c")]);
    }
    world
        .store
        .set_quota_reading(&yard::store::QuotaReading {
            provider: "p-c".to_string(),
            status: "critical".to_string(),
            left: Some(5),
            resets_at: None,
            at: Timestamp(1_000),
            source: "feed".to_string(),
        })
        .unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);

    for pass in 1..=2 {
        let outcome = with_limits(&world).run(ticket).unwrap().outcome;
        assert!(
            matches!(
                outcome,
                Outcome::Wait {
                    on: Wait::Quota(JobKind::Questions, _),
                    ..
                }
            ),
            "pass {pass}: {outcome:?}"
        );
    }
    assert!(world.job_kinds().is_empty(), "{:?}", world.job_kinds());
}

/// A job that fails on its provider's limit marks the provider depleted
/// until the reset its message gives, and starts again on the next entry as
/// `job.retried` with `rule` `quota`.
#[test]
fn a_limit_failure_moves_the_next_job_to_the_second_entry() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached until 7200\n");

    let outcome = with_limits(&world).run(ticket).unwrap().outcome;

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1", "b-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota"]);
    let reading = world.store.quota_readings().unwrap();
    assert_eq!(reading.len(), 1);
    assert_eq!(reading[0].provider, "p-a");
    assert_eq!(reading[0].status, "depleted");
    assert_eq!(reading[0].resets_at, Some(Timestamp(7_200_000)));
    // A later ticket's build skips the depleted entry from the start.
    let next = world.ticket(TicketKind::Task, &[]);
    assert_eq!(
        with_limits(&world).run(next).unwrap().outcome,
        Outcome::Done
    );
    assert_eq!(models_of(&world, next, JobKind::Build), ["b-1"]);
}

/// A provider with no reading is tried after one known to have room, and a
/// limit on the known one retries on the unknown one, earlier in the list.
#[test]
fn a_limit_on_the_healthy_entry_retries_on_the_unknown_one_before_it() {
    let world = World::new();
    let list = vec![entry("u-1", "u"), entry("h-1", "h")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    world
        .store
        .set_quota_reading(&yard::store::QuotaReading {
            provider: "p-h".to_string(),
            status: "healthy".to_string(),
            left: Some(80),
            resets_at: None,
            at: Timestamp(1_000),
            source: "feed".to_string(),
        })
        .unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");

    assert_eq!(
        with_limits(&world).run(ticket).unwrap().outcome,
        Outcome::Done
    );

    assert_eq!(models_of(&world, ticket, JobKind::Build), ["h-1", "u-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota"]);
    // No reset in the message: out for `backoff_minutes` from now.
    let reading = world.store.quota_readings().unwrap();
    // The feed's reading is kept beside the job's, which is the one that holds.
    let healthy = reading
        .iter()
        .find(|r| r.provider == "p-h" && r.source == "job")
        .unwrap();
    assert_eq!(healthy.status, "depleted");
    assert_eq!(healthy.resets_at, Some(Timestamp(1_000 + 30 * 60_000)));
}

/// models.md M3: a limit whose message gives no reset takes the feed's
/// reset time for the provider, not `backoff_minutes`.
#[test]
fn a_limit_with_no_reset_in_its_message_takes_the_feeds_reset() {
    let world = World::new();
    let list = vec![entry("h-1", "h"), entry("u-1", "u")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let reading = |provider: &str, left, reset| yard::store::QuotaReading {
        provider: provider.to_string(),
        status: "healthy".to_string(),
        left: Some(left),
        resets_at: Some(Timestamp(reset)),
        at: Timestamp(1_000),
        source: "feed".to_string(),
    };
    let feed = [
        reading("p-h", 40, 9_000_000),
        reading("p-h#weekly", 40, 9_000_000),
        reading("p-h#session", 60, 4_000_000),
    ];
    world.store.set_feed_readings(&feed).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");

    assert_eq!(
        with_limits(&world).run(ticket).unwrap().outcome,
        Outcome::Done
    );

    assert_eq!(models_of(&world, ticket, JobKind::Build), ["h-1", "u-1"]);
    let readings = world.store.quota_readings().unwrap();
    let hit = readings
        .iter()
        .find(|r| r.provider == "p-h" && r.source == "job")
        .unwrap();
    assert_eq!(
        (hit.status.as_str(), hit.source.as_str()),
        ("depleted", "job")
    );
    assert_eq!(hit.resets_at, Some(Timestamp(9_000_000)));
}

/// models.md section 2, D-183-1: a limit whose message gives no reset takes
/// the reset of the quota of the entry the job ran on, from the list its
/// pipeline node named (`models = "diagnose"`), not its kind's list. The
/// node's list has the entry on `weekly`; the build list has the same model
/// on `session`.
#[test]
fn a_limit_on_a_node_s_own_list_takes_the_reset_of_that_entry_s_quota() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("h-1", "h")]);
    let reading = |provider: &str, reset| yard::store::QuotaReading {
        provider: provider.to_string(),
        status: "healthy".to_string(),
        left: Some(40),
        resets_at: Some(Timestamp(reset)),
        at: Timestamp(1_000),
        source: "feed".to_string(),
    };
    world
        .store
        .set_feed_readings(&[
            reading("p-h", 4_000_000),
            reading("p-h#weekly", 9_000_000),
            reading("p-h#session", 4_000_000),
        ])
        .unwrap();
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    let on = |quota_key: &str| {
        let listed = yard::config::Model {
            model: "h-1".to_string(),
            effort: None,
            family: "h".to_string(),
            provider: Some("p-h".to_string()),
            quota_key: Some(quota_key.to_string()),
            display: None,
            harness: None,
        };
        yard::config::Step(yard::config::Tiers {
            small: vec![listed.clone()],
            normal: vec![listed.clone()],
            deep: vec![listed],
        })
    };
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace(
            "brief = \"build\"\ndone = \"format\"",
            "brief = \"build\"\nmodels = \"diagnose\"\ndone = \"format\"",
        );
    let mut conductor = with_limits(&world);
    conductor.config.models.build = on("session");
    conductor.config.models.diagnose = on("weekly");
    conductor.config.pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };

    conductor.run(ticket).unwrap();

    assert_eq!(models_of(&world, ticket, JobKind::Build), ["h-1"]);
    let readings = world.store.quota_readings().unwrap();
    let hit = readings
        .iter()
        .find(|r| r.provider == "p-h" && r.source == "job")
        .unwrap();
    assert_eq!(hit.status, "depleted");
    assert_eq!(hit.resets_at, Some(Timestamp(9_000_000)));
}

/// A single-table config with no `provider`: the entry draws on
/// `model:<model>`. Its limit makes the ticket wait, and a second ticket
/// waits too, with no job started to fail.
#[test]
fn a_single_entry_with_no_provider_that_hits_a_limit_waits_and_fails_no_second_job() {
    let world = World::new();
    let only = yard::ports::job_runner::live::Model {
        model: "m-1".to_string(),
        effort: None,
        family: "a".to_string(),
        provider: "model:m-1".to_string(),
        quota_key: None,
        harness: None,
    };
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![only]);
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");

    let conductor = with_limits(&world);
    let waits = |outcome: Outcome| {
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Build,
                on: Wait::Quota(JobKind::Build, _),
            }
        )
    };
    assert!(waits(conductor.run(first).unwrap().outcome));
    assert!(waits(conductor.run(second).unwrap().outcome));

    assert_eq!(models_of(&world, first, JobKind::Build), ["m-1"]);
    assert!(models_of(&world, second, JobKind::Build).is_empty());
    assert_eq!(count(&world, JobKind::Build), 1);
    assert_eq!(retry_rules(&world, first), ["quota"]);
    let reading = world.store.quota_readings().unwrap();
    assert_eq!(reading[0].provider, "model:m-1");
    assert_eq!(holders_of(&world, "quota:build"), Some(vec![first, second]));
    for ticket in [first, second] {
        assert!(!world.record(ticket).contains(&"parked".to_string()));
    }

    // After the backoff both build, and the condition closes.
    world.clock.advance(Duration::from_secs(31 * 60));
    assert_eq!(conductor.run(first).unwrap().outcome, Outcome::Done);
    assert_eq!(conductor.run(second).unwrap().outcome, Outcome::Done);
    assert_eq!(holders_of(&world, "quota:build"), None);
}

/// A hub refusal never reached a model: it is retried once on the same
/// entry, marks no provider, and a limit retry does not spend it.
#[test]
fn a_hub_refusal_is_retried_once_on_the_same_model() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    refused(&world, JobKind::Build);

    assert_eq!(
        with_limits(&world).run(ticket).unwrap().outcome,
        Outcome::Done
    );

    assert_eq!(
        models_of(&world, ticket, JobKind::Build),
        ["a-1", "b-1", "b-1"]
    );
    assert_eq!(
        retry_rules(&world, ticket),
        ["quota", "hub_rejected_prompt"]
    );
    let reading = world.store.quota_readings().unwrap();
    assert_eq!(reading.len(), 1, "{reading:?}");
}

/// F-1209, F-1213: a quota retry never takes an entry the job already hit a
/// limit on. With no backoff the reading never keeps the entry out, so the
/// bound is the list's length: one entry is started once, and the pass waits.
#[test]
fn a_limit_with_no_backoff_does_not_start_the_same_entry_again() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-1", "a")]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    let mut conductor = with_limits(&world);
    conductor.config.quota.backoff_minutes = 0;

    let outcome = conductor.run(ticket).unwrap().outcome;

    let Outcome::Wait {
        step: Step::Build,
        on: Wait::Quota(JobKind::Build, out),
    } = &outcome
    else {
        panic!("expected a quota wait at the build: {outcome:?}");
    };
    assert_eq!(out, &["a-1 hit its limit on this job".to_string()]);
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota"]);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    // The next pass is a new job: it may start the entry again.
    assert_eq!(conductor.run(ticket).unwrap().outcome, Outcome::Done);
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1", "a-1"]);
}

/// The same with two entries: each is started once, in list order, and the
/// pass then waits though both readings have already lapsed.
#[test]
fn a_limit_on_every_entry_with_no_backoff_ends_after_the_list_s_length() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    let mut conductor = with_limits(&world);
    conductor.config.quota.backoff_minutes = 0;

    let outcome = conductor.run(ticket).unwrap().outcome;

    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::Quota(JobKind::Build, _),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1", "b-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota", "quota"]);
}

/// F-1211: tickets waiting on different providers under one `quota:<step>`
/// are all named by its alert, whichever waited last.
#[test]
fn a_quota_wait_names_the_providers_of_every_ticket_that_holds_it() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Small, vec![entry("s-1", "s")]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Deep, vec![entry("d-1", "d")]);
    let later = Timestamp(10_000_000);
    world.store.quota_depleted("p-s", later).unwrap();
    world.store.quota_depleted("p-d", later).unwrap();
    let small = world.ticket(TicketKind::Task, &[]);
    let deep = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_tier(small, Tier::Small, "surveyor")
        .unwrap();
    world.store.set_tier(deep, Tier::Deep, "surveyor").unwrap();

    let conductor = with_limits(&world);
    conductor.run(small).unwrap();
    conductor.run(deep).unwrap();
    conductor.run(small).unwrap();

    assert_eq!(holders_of(&world, "quota:build"), Some(vec![small, deep]));
    let open = world.store.open_conditions().unwrap();
    let detail = open[0].detail.as_deref().unwrap();
    assert!(detail.contains("p-s depleted until"), "{detail}");
    assert!(detail.contains("p-d depleted until"), "{detail}");

    // A provider that is back leaves the sentence, and the other stays.
    world.clock.step(later);
    world
        .store
        .quota_depleted("p-d", Timestamp(20_000_000))
        .unwrap();
    conductor.run(deep).unwrap();
    let open = world.store.open_conditions().unwrap();
    let detail = open[0].detail.as_deref().unwrap();
    assert!(!detail.contains("p-s depleted"), "{detail}");
    assert!(detail.contains("p-d depleted until"), "{detail}");
}

/// F-1238: a builtin harness writes its limit message to its error output
/// and leaves the job's text empty: the message is read there, and the
/// next job starts on the second entry.
#[test]
fn a_limit_message_in_the_harness_error_output_moves_the_next_job() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "");
    world
        .jobs
        .script_errors(JobKind::Build, "provider error: usage limit reached\n");

    let outcome = with_limits(&world).run(ticket).unwrap().outcome;

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1", "b-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota"]);
    let reading = world.store.quota_readings().unwrap();
    assert_eq!(reading[0].provider, "p-a");
}

/// F-1244: a failed job's output that cannot be read is an error of the
/// pass, not a job that hit no limit: nothing is parked, and the next pass
/// reads it again.
#[test]
fn an_unreadable_failed_job_output_parks_nothing_and_marks_nothing() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "");
    // A directory where the error output should be a file.
    let dir = hermetic::temp_root().display().to_string();
    world.jobs.script_errors_at(JobKind::Build, &dir);

    let error = with_limits(&world).run(ticket).unwrap_err();

    assert!(error.to_string().contains("cannot be read"), "{error}");
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    assert!(world.store.quota_readings().unwrap().is_empty());
}

/// F-1240: a hub refusal retries on the entry it ran on, though an entry
/// before it has come back from its limit while the job ran.
#[test]
fn a_hub_refusal_is_retried_on_its_entry_though_the_first_entry_is_back() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    world.store.quota_depleted("p-a", Timestamp(5_000)).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Build);
    let clock = world.clock.clone();
    world
        .jobs
        .on_start(JobKind::Build, move |_| clock.step(Timestamp(10_000)));

    assert_eq!(
        with_limits(&world).run(ticket).unwrap().outcome,
        Outcome::Done
    );

    assert_eq!(models_of(&world, ticket, JobKind::Build), ["b-1", "b-1"]);
    assert_eq!(retry_rules(&world, ticket), ["hub_rejected_prompt"]);
}

/// The fake runner as a pass sees it once review trust is on: each review
/// and verify record is written as `by`, as the review worker's are, and
/// the review job after the first `reviews` fails, so a pass whose records
/// do not count ends instead of reviewing the same head forever. With
/// `trust_at_behaviour`, trust is off until the behaviour job starts, which
/// turns it on there: records before it have no actor.
struct RecordedBy<'a> {
    inner: &'a FakeJobRunner,
    store: &'a Store,
    by: Option<&'a str>,
    reviews: usize,
    started: Cell<usize>,
    trust_at_behaviour: Option<&'a Store>,
    /// Records carry `by` only once trust is on, as a lane's had no actor
    /// before it.
    once_trusted: bool,
}

impl JobRunner for RecordedBy<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        self.inner.pick(spec)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if let Some(store) = self.trust_at_behaviour
            && spec.kind == JobKind::Behaviour
            && !store.review_trusted().unwrap()
        {
            store.trust_reviews("admin").unwrap();
        }
        // As the review worker's runner and yardd's handler of its answer do:
        // the launch's nonce goes on the row as it goes out, and the job's
        // receipt is written from the worker's `started`, which carries it.
        let marks = self.recorded_by(spec.kind).is_some();
        let head = spec.head.clone().unwrap_or(CommitSha(String::new()));
        let nonce = marks.then(|| self.store.order_review(key, &head).unwrap());
        let started = (|| {
            if spec.kind == JobKind::Review {
                if self.started.get() == self.reviews {
                    return Err(died());
                }
                self.started.set(self.started.get() + 1);
            }
            self.inner.start(key, spec)
        })();
        if let (Some(nonce), Ok(_)) = (nonce, &started) {
            let answer = yard::store::ReviewAnswer {
                key: key.to_string(),
                nonce,
                head: head.0,
            };
            let how = yard::store::ReceiptAnswer::Started;
            self.store
                .record_receipt(&answer, how, "worker:review@test", 0)
                .unwrap()
                .unwrap();
        }
        started
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.inner.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.inner.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.inner.wait(job)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        let reviews = matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
        let trusted = self
            .trust_at_behaviour
            .or(self.once_trusted.then_some(self.store))
            .is_none_or(|store| store.review_trusted().unwrap());
        self.by.filter(|_| reviews && trusted).map(str::to_string)
    }
}

/// The actors of the ticket's `review.done` records, oldest first.
fn review_actors(world: &World, ticket: TicketId) -> Vec<Option<String>> {
    let rows = world.store.events(ticket).unwrap();
    rows.into_iter()
        .filter(|row| row.name == "review.done")
        .map(|row| row.payload["by"].as_str().map(str::to_string))
        .collect()
}

/// Identities 6: once `yard review trust-on` has run, the review worker's
/// records take the ticket to the merge and `yard/review` is posted on its
/// head; a record written as admin, or with no actor, does not count, so the
/// head is reviewed again and nothing is posted; one from a lane or a
/// lane-host worker is refused and never written.
#[test]
fn after_trust_on_only_the_review_workers_records_post_yard_review() {
    let world = World::new();
    world.store.trust_reviews("admin").unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let jobs = RecordedBy {
        inner: &world.jobs,
        store: &world.store,
        by: Some("worker:review"),
        reviews: usize::MAX,
        started: Cell::new(0),
        trust_at_behaviour: None,
        once_trusted: false,
    };
    let report = world.conductor_over("lane-a", &jobs).run(ticket).unwrap();
    assert_eq!(report, done());
    assert_eq!(
        world.github.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
    let by = Some("worker:review".to_string());
    assert_eq!(review_actors(&world, ticket), [by.clone(), by]);

    for written in [None, Some("admin")] {
        let world = World::new();
        world.store.trust_reviews("admin").unwrap();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let jobs = RecordedBy {
            inner: &world.jobs,
            store: &world.store,
            by: written,
            reviews: 1,
            started: Cell::new(0),
            trust_at_behaviour: None,
            once_trusted: false,
        };
        let _ = world.conductor_over("lane-a", &jobs).run(ticket);
        assert_eq!(world.github.statuses(), [], "{written:?}");
        // Its record is kept with its real actor, and the head is reviewed
        // again, which is the second review this runner refuses.
        let actors = review_actors(&world, ticket);
        assert!(!actors.is_empty(), "{written:?}");
        assert!(
            actors.iter().all(|by| by.as_deref() == written),
            "{written:?}: {actors:?}"
        );
        assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    }

    for refused in ["lane:t-1", "worker:box"] {
        let world = World::new();
        world.store.trust_reviews("admin").unwrap();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let jobs = RecordedBy {
            inner: &world.jobs,
            store: &world.store,
            by: Some(refused),
            reviews: 1,
            started: Cell::new(0),
            trust_at_behaviour: None,
            once_trusted: false,
        };
        let _ = world.conductor_over("lane-a", &jobs).run(ticket);
        assert_eq!(world.github.statuses(), [], "{refused}");
        assert_eq!(review_actors(&world, ticket), [], "{refused}");
    }
}

/// D-63-1, item 3: a ticket past review when trust-on runs has no record
/// that counts, so its head is reviewed again before the merge, and only
/// the review worker's records post `yard/review`.
#[test]
fn a_ticket_reviewed_before_trust_on_is_reviewed_again_on_the_same_head() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The first review runs as today, with no actor; trust-on comes as the
    // behaviour review starts, whose record is the review worker's.
    let jobs = RecordedBy {
        inner: &world.jobs,
        store: &world.store,
        by: Some("worker:review"),
        reviews: usize::MAX,
        started: Cell::new(0),
        trust_at_behaviour: Some(&world.store),
        once_trusted: false,
    };
    let report = world.conductor_over("lane-a", &jobs).run(ticket).unwrap();
    assert_eq!(report, done());
    let by = Some("worker:review".to_string());
    // The first review's record does not count: the same head is reviewed
    // again before the merge.
    assert_eq!(review_actors(&world, ticket), [None, by.clone(), by]);
    let reviews = world.job_kinds();
    let reviews = reviews.iter().filter(|kind| **kind == JobKind::Review);
    assert_eq!(reviews.count(), 2);
    assert_eq!(
        world.github.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
}

/// D-63-1, item 3: a review started on a lane host before `trust-on`, found
/// unfinished by a pass after it, is stopped where it runs and ended, since
/// its result would not count. The review is sent again to the review
/// worker, which is marked as the one the worker was sent, and only that job
/// is.
#[test]
fn a_review_left_behind_from_before_trust_on_is_discarded_and_sent_to_the_review_worker() {
    let world = World::new();
    world.store.trust_reviews("admin").unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let stale = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Review,
        worktree: world.worktree(ticket).path,
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        not_harness: Vec::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    let handle = world.jobs.start(&stale.key, &spec).unwrap();
    world.store.set_job_handle(stale.id, &handle.0).unwrap();
    let jobs = RecordedBy {
        inner: &world.jobs,
        store: &world.store,
        by: Some("worker:review"),
        reviews: usize::MAX,
        started: Cell::new(0),
        trust_at_behaviour: None,
        once_trusted: false,
    };
    let report = world.conductor_over("lane-a", &jobs).run(ticket).unwrap();
    assert_eq!(report, done());

    assert_eq!(world.jobs.stopped(), std::slice::from_ref(&stale.key));
    let all = world.store.jobs(ticket).unwrap();
    let ended = all.iter().find(|job| job.id == stale.id).unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert!(!world.store.job_to_review_worker(stale.id).unwrap());
    // It never had a receipt, so it got no token and its end counts nothing.
    assert_eq!(world.store.review_receipt(stale.id).unwrap(), None);
    let grant = world
        .store
        .review_grant("example/widgets", Some(&stale.key));
    assert!(grant.unwrap().is_err());
    let sent: Vec<_> = all
        .iter()
        .filter(|job| world.store.job_to_review_worker(job.id).unwrap())
        .map(|job| job.kind)
        .collect();
    assert!(sent == [JobKind::Review, JobKind::Behaviour], "{sent:?}");
    // Its records are the review worker's, and the head is approved.
    let by = Some("worker:review".to_string());
    assert!(
        review_actors(&world, ticket)
            .iter()
            .all(|actor| *actor == by)
    );
    assert_eq!(
        world.github.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
}

/// A world whose store is a file, so a hold can open the same store on its
/// own thread, as `yard review trust-on` reaches `yardd`'s.
fn world_on_file() -> (World, std::path::PathBuf) {
    let mut world = World::new();
    let path = world.passes.join("yard.db");
    std::fs::create_dir_all(&world.passes).unwrap();
    world.store = Store::open(&path, world.clock.clone()).unwrap();
    (world, path)
}

/// `yard review trust-on` from another opener of the store at `path`.
fn trust_on_at(path: &std::path::Path, limit: Duration) -> Result<yard::store::Trust, String> {
    let store = Store::open(path, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
    yard::conductor::review_gate::trust_on(&store, &[], &|_| Ok(false), limit, "admin")
}

/// The review worker's runner over `world`, as `trust-on` leaves it.
fn review_worker_runs(world: &World) -> RecordedBy<'_> {
    RecordedBy {
        inner: &world.jobs,
        store: &world.store,
        by: Some("worker:review"),
        reviews: usize::MAX,
        started: Cell::new(0),
        trust_at_behaviour: None,
        once_trusted: true,
    }
}

fn named(world: &World, ticket: TicketId, name: &str) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    let named = events.into_iter().filter(|event| event.name == name);
    named.map(|event| event.payload).collect()
}

/// The amendment of 2026-12-06: a pass that read its events before
/// `trust-on` and reaches the post of `yard/review` after it does not post,
/// and writes `review.pass_fenced`. The pass is held between its read and
/// the post while `trust-on` runs.
#[test]
fn a_pass_that_read_before_trust_on_does_not_post_after_it() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let trusted = Arc::new(AtomicBool::new(false));
    let seen = trusted.clone();
    gate.hold_before_check(Some(Box::new(move |act| {
        if act == Act::Post && !seen.swap(true, Ordering::SeqCst) {
            trust_on_at(&path, Duration::from_secs(5)).unwrap();
        }
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    gate.hold_before_check(None);
    assert!(
        trusted.load(Ordering::SeqCst),
        "the pass never reached the post"
    );
    assert_eq!(world.github.statuses(), []);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    let fenced = named(&world, ticket, "review.pass_fenced");
    assert_eq!(fenced.len(), 1, "{fenced:?}");
    assert_eq!(fenced[0]["about"], "post yard/review");
    assert_eq!(fenced[0]["read"], 0);
    assert_eq!(fenced[0]["now"], 1);
}

/// The amendment of 2026-12-06: a pass that read its events before
/// `trust-on` and reaches the merge after it does not merge, and writes
/// `review.pass_fenced`. Its head's `yard/review` was posted under the lower
/// counter, so the next pass does not merge it either: review and verify are
/// asked for again, and the head is posted again under the new counter
/// before it is merged.
#[test]
fn a_pass_that_read_before_trust_on_does_not_merge_after_it_and_the_head_is_reviewed_again() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let trusted = Arc::new(AtomicBool::new(false));
    let seen = trusted.clone();
    gate.hold_before_check(Some(Box::new(move |act| {
        if act == Act::Merge && !seen.swap(true, Ordering::SeqCst) {
            trust_on_at(&path, Duration::from_secs(5)).unwrap();
        }
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    assert!(
        trusted.load(Ordering::SeqCst),
        "the pass never reached the merge"
    );
    // Posted under the counter it read; not merged after trust-on.
    assert_eq!(
        world.github.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    let fenced = named(&world, ticket, "review.pass_fenced");
    assert_eq!(fenced.len(), 1, "{fenced:?}");
    assert_eq!(fenced[0]["about"], "merge");
    let reviews_before = world.job_kinds().len();

    let report = world.conductor_over("lane-a", &jobs).run(ticket).unwrap();
    gate.hold_before_check(None);
    assert_eq!(report, done());
    let asked = named(&world, ticket, "review.asked_again");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["commit"], "c1");
    assert_eq!(asked[0]["epoch"], 1);
    // The records from before trust-on have no actor and do not count, so
    // the head is reviewed by the review worker; its `yard/review` is still
    // the one posted under the lower counter, so before the merge review
    // and the behaviour review are asked for again, and the head is posted
    // again under the new counter.
    let again = &world.job_kinds()[reviews_before..];
    let twice = [JobKind::Review, JobKind::Behaviour].repeat(2);
    assert_eq!(again, twice);
    let rows = world.store.events(ticket).unwrap();
    let at = |name: &str| rows.iter().rposition(|row| row.name == name).unwrap();
    assert!(at("review.asked_again") < at("review.done"));
    assert!(at("review.done") < at("merge.done"));
    assert_eq!(
        world.github.statuses(),
        [
            (sha("c1"), ReviewStatus::Approved),
            (sha("c1"), ReviewStatus::Approved)
        ]
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// A head whose `yard/review` was posted with no counter recorded, and on
/// which no merge was refused, is not merged on that status: review and
/// verify are asked for again, and no merge is sent until the head is posted
/// again under the counter. The counter's record is lost between the post
/// and the merge.
#[test]
fn a_head_with_no_recorded_counter_is_reviewed_again_and_not_merged_on() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    world.store.trust_reviews("admin").unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let lost = Arc::new(AtomicBool::new(false));
    let seen = lost.clone();
    gate.hold_before_check(Some(Box::new(move |act| {
        if act == Act::Merge && !seen.swap(true, Ordering::SeqCst) {
            let raw = rusqlite::Connection::open(&path).unwrap();
            raw.execute("DELETE FROM review_posts", []).unwrap();
        }
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    gate.hold_before_check(None);
    assert!(lost.load(Ordering::SeqCst));
    // No merge was refused on the head: only the missing counter says to ask.
    assert!(!world.record(ticket).contains(&"merge.refused".to_string()));
    let asked = named(&world, ticket, "review.asked_again");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["commit"], "c1");
    let kinds = world.job_kinds();
    let count = |want: JobKind| kinds.iter().filter(|kind| **kind == want).count();
    assert_eq!(count(JobKind::Review), 2, "{kinds:?}");
    assert_eq!(count(JobKind::Behaviour), 2, "{kinds:?}");
    // No verify job is ordered: the ticket has no finding to verify, so the
    // verify record is the one the asking again discards, with the review's.
    // The merge came only after the head was reviewed again and posted under
    // the counter: nothing merged on the unrecorded status.
    let rows = world.store.events(ticket).unwrap();
    let at = |name: &str| rows.iter().rposition(|row| row.name == name).unwrap();
    assert!(at("review.asked_again") < at("review.done"));
    assert!(at("review.done") < at("merge.done"));
    let first_ask = rows
        .iter()
        .position(|row| row.name == "review.asked_again")
        .unwrap();
    assert!(
        rows[first_ask..]
            .iter()
            .take_while(|row| row.name != "review.done")
            .all(|row| row.name != "merge.done"),
        "no merge sent before the head was reviewed again"
    );
    assert_eq!(world.github.statuses().len(), 2);
}

/// The amendment of 2026-12-06: a pass held after its second read of the
/// counter, under the gate, has decided on the counter it read, and
/// `trust-on` returns only once that pass's call has returned: no post goes
/// out after `trust-on` on a decision made before it.
#[test]
fn trust_on_returns_only_after_a_post_under_way_has_returned() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let done_rx_held = Arc::new(Mutex::new(done_rx));
    let done_rx = done_rx_held.clone();
    let thread = Arc::new(Mutex::new(None));
    let spawned = thread.clone();
    let watched = gate.clone();
    gate.hold_after_check(Some(Box::new(move |act| {
        if act != Act::Post || spawned.lock().unwrap().is_some() {
            return;
        }
        let path = path.clone();
        let done_tx = done_tx.clone();
        *spawned.lock().unwrap() = Some(std::thread::spawn(move || {
            let trust = trust_on_at(&path, Duration::from_secs(30));
            done_tx.send(trust.is_ok()).unwrap();
        }));
        // trust-on waits for this post, which is under way: hold the post
        // until trust-on is waiting on the gate, and check it has not
        // returned meanwhile.
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while watched.waiting() == 0 {
            assert!(std::time::Instant::now() < until, "trust-on never waited");
            std::thread::yield_now();
        }
        assert_eq!(watched.under_way(), 1);
        assert!(
            done_rx_held.lock().unwrap().try_recv().is_err(),
            "trust-on returned while a post was under way"
        );
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    gate.hold_after_check(None);
    // Posted on the decision made under the gate before trust-on.
    assert_eq!(
        world.github.statuses()[0],
        (sha("c1"), ReviewStatus::Approved)
    );
    assert!(
        done_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
    );
    thread.lock().unwrap().take().unwrap().join().unwrap();
    assert!(world.store.review_trusted().unwrap());
}

/// The amendment of 2026-12-06: `trust-on` waits for a call under way no
/// longer than a call to GitHub may take, and then is refused, raising
/// nothing; the pass's post, decided before it, goes out.
#[test]
fn trust_on_waits_for_a_post_under_way_no_longer_than_its_limit() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let refused = Arc::new(Mutex::new(None));
    let seen = refused.clone();
    gate.hold_after_check(Some(Box::new(move |act| {
        if act == Act::Post && seen.lock().unwrap().is_none() {
            let path = path.clone();
            let trust = std::thread::spawn(move || trust_on_at(&path, Duration::from_millis(100)));
            *seen.lock().unwrap() = Some(trust.join().unwrap());
        }
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    gate.hold_after_check(None);
    let refused = refused
        .lock()
        .unwrap()
        .take()
        .expect("the post was never held");
    let error = refused.unwrap_err();
    assert!(error.contains("still under way"), "{error}");
    assert!(!world.store.review_trusted().unwrap());
    assert_eq!(world.store.review_epoch().unwrap(), 0);
    assert_eq!(
        world.github.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
}

/// Appends a `placement.moved` to the ticket's own host with `saved`, as
/// `yard ticket mark <t> host:<name>` writes it (parks.md section 3).
fn moved(world: &World, ticket: TicketId, saved: &str) {
    let events = world.store.events(ticket).unwrap();
    let placed = events.iter().find(|event| event.name == "placed").unwrap();
    let host = placed.payload["host"].as_str().unwrap();
    let payload =
        serde_json::json!({ "from": "gone", "to": host, "by": "flywheel", "saved": saved });
    world
        .store
        .append_event(ticket, "placement.moved", &payload)
        .unwrap();
}

#[test]
fn a_move_from_the_branch_relocates_without_the_saved_work() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let before = world.git.located_from_saved().len();
    moved(&world, ticket, "branch");

    assert_eq!(world.run(ticket), done());
    let from_saved = world.git.located_from_saved().split_off(before);
    assert!(!from_saved.is_empty());
    assert!(from_saved.iter().all(|saved| !saved), "{from_saved:?}");
}

#[test]
fn a_move_removes_the_worktree_this_host_holds_from_an_earlier_stay_once() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    moved(&world, ticket, "abc123");
    world.git.locate_next(Located::Rerooted {
        worktree: recorded,
        commit: sha("c1"),
    });
    // Without the move the run removes the worktree once, when it closes.
    let control = World::new();
    let other = parked_at_check(&control);
    assert_eq!(control.run(other), done());

    assert_eq!(world.run(ticket), done());
    assert_eq!(world.git.removed().len(), control.git.removed().len() + 1);
    // The new worktree is recorded: a later pass leaves it alone.
    let record = world.record(ticket);
    assert!(
        record.contains(&"worktree.rerooted".to_string()),
        "{record:?}"
    );
    let moved_at = record.iter().position(|name| name == "placement.moved");
    let rerooted_at = record.iter().position(|name| name == "worktree.rerooted");
    assert!(moved_at < rerooted_at, "{record:?}");
}

#[test]
fn a_move_with_nothing_saved_and_nothing_pushed_starts_a_fresh_worktree() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    moved(&world, ticket, "none");
    world.git.locate_next(Located::Missing);
    let made = world.git.worktree_calls();
    let fresh = world.git.fresh_worktree_calls();

    assert_eq!(world.run(ticket), done());
    assert!(world.git.worktree_calls() > made);
    // t-461: the fresh worktree never reads the wip ref, which a save that
    // failed or went unrecorded may have moved.
    assert_eq!(world.git.fresh_worktree_calls(), fresh + 1);
    assert!(
        world
            .record(ticket)
            .contains(&"worktree.rerooted".to_string())
    );

    // A move with saved work and nothing pushed still parks.
    let world = World::new();
    let ticket = parked_at_check(&world);
    moved(&world, ticket, "abc123");
    world.git.locate_next(Located::Missing);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
}

/// t-396: every wip save failed and nothing was pushed. The move with
/// `--from-branch` records `saved: none`, and the next pass makes a fresh
/// worktree instead of parking for the old host's.
#[test]
fn a_move_after_every_save_failed_starts_a_fresh_worktree() {
    let world = World::new();
    world.git.fail_next_wip_saves(u32::MAX);
    let ticket = parked_at_check(&world);
    let events = world.store.events(ticket).unwrap();
    assert!(events.iter().any(|event| event.name == "wip.failed"));
    assert!(!events.iter().any(|event| event.name == "wip.saved"));
    let host = events
        .iter()
        .find(|event| event.name == "placed")
        .unwrap()
        .payload["host"]
        .as_str()
        .unwrap()
        .to_string();
    world.git.fail_next_wip_saves(0);

    world
        .store
        .move_placement(ticket, &host, &host, "flywheel", true)
        .unwrap();
    let moved = world.store.events(ticket).unwrap();
    let moved = moved
        .iter()
        .rfind(|event| event.name == "placement.moved")
        .unwrap();
    assert_eq!(moved.payload["saved"], "none");
    // This world's conductor claims under its own holder name, not the
    // host's: the mark the move set is not what is under test.
    world.store.set_host_mark(ticket, None, "flywheel").unwrap();
    world.git.locate_next(Located::Missing);
    let made = world.git.worktree_calls();

    assert_eq!(world.run(ticket), done());
    assert!(world.git.worktree_calls() > made);
    assert!(
        world
            .record(ticket)
            .contains(&"worktree.rerooted".to_string())
    );
    // A local ticket branch this host kept is dropped, not reused.
    assert_eq!(world.git.located_starts().last(), Some(&Start::Base));
}

/// D-396-1: a move that gave later jobs' work up names its start, and the
/// new host starts from that commit, not the mutable wip ref, and resets a
/// local ticket branch it kept to it.
#[test]
fn a_move_that_gave_work_up_starts_from_the_commit_it_recorded() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let events = world.store.events(ticket).unwrap();
    let placed = events.iter().find(|event| event.name == "placed").unwrap();
    let host = placed.payload["host"].as_str().unwrap();
    let payload = serde_json::json!({
        "from": "gone", "to": host, "by": "flywheel", "saved": "abc123", "after_job": 1
    });
    world
        .store
        .append_event(ticket, "placement.moved", &payload)
        .unwrap();

    assert_eq!(world.run(ticket), done());
    let starts = world.git.located_starts();
    assert_eq!(
        starts.iter().find(|start| **start != Start::Wip),
        Some(&Start::Commit(CommitSha("abc123".into())))
    );
}

#[test]
fn a_move_from_a_saved_commit_relocates_from_the_saved_work() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let before = world.git.located_from_saved().len();
    moved(&world, ticket, "abc123");

    assert_eq!(world.run(ticket), done());
    let from_saved = world.git.located_from_saved().split_off(before);
    assert!(!from_saved.is_empty());
    assert!(from_saved.iter().all(|saved| *saved), "{from_saved:?}");
}

/// The world's conductor with the repo's `merge_check` set.
fn merge_checked(world: &World) -> Conductor<'_> {
    merge_checked_as(world, "lane-a")
}

/// Main moves on, as `merge`, after the claim found it in the branch.
fn main_moves_before_the_merge(world: &World, merge: MergeMain) {
    world.git.set_merge_main_after(1, merge);
}

/// The check jobs that ran the repo's `merge_check`.
fn merge_checks(world: &World) -> Vec<JobSpec> {
    let checks = jobs_of(world, JobKind::Check);
    checks
        .into_iter()
        .filter(|spec| spec.command.is_some())
        .collect()
}

/// [`merge_checked`] claiming as `holder`.
fn merge_checked_as<'a>(world: &'a World, holder: &str) -> Conductor<'a> {
    let conductor = world.conductor(holder);
    Conductor {
        config: Config {
            merge_check: Some("scripts/merge-check.sh".to_string()),
            migrations: None,
            ..conductor.config.clone()
        },
        ..conductor
    }
}

const MERGE_LOCK: Duration = Duration::from_secs(60);

fn repo_of(world: &World, ticket: TicketId) -> String {
    world.store.ticket(ticket).unwrap().repo
}

/// A wait at the merge step on `repo`'s merge lock, held by `holder`.
fn waits_on_merge_lock(outcome: &Outcome, repo: &str, holder: TicketId) -> bool {
    matches!(
        outcome,
        Outcome::Wait {
            step: Step::Merge,
            on: Wait::Held(_, yard::ports::HeldBy::MergeLock { repo: held, holder: by }),
        } if held == repo && *by == holder
    )
}

/// A merge-checking conductor whose merge lock lasts `lease`.
fn merge_checked_for<'a>(world: &'a World, lease: Duration) -> Conductor<'a> {
    let conductor = merge_checked(world);
    Conductor {
        config: Config {
            merge_lock_lease: lease,
            pull_requests: Default::default(),
            ..conductor.config.clone()
        },
        ..conductor
    }
}

/// The fake clock runs on in steps inside the lease, `steps` of them, and
/// each waits until the lock's keeper has renewed it, as a clock that runs
/// continuously gives it time to. The lock's end is read through `db`.
fn run_clock_on(clock: &FakeClock, db: &std::path::Path, steps: u32) {
    let db = rusqlite::Connection::open(db).unwrap();
    for _ in 0..steps {
        clock.advance(Duration::from_millis(200));
        let want = clock.now().0 + 250;
        let start = std::time::Instant::now();
        loop {
            let ends: i64 = db
                .query_row("SELECT expires_at FROM merge_locks", [], |row| row.get(0))
                .unwrap();
            if ends >= want {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no renewal");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// t-473: two tickets merging into one repo at once run their check and
/// merge one after the other. The first is inside its merge call while the
/// clock runs on past several leases: its lock holds, and the second waits,
/// with no check run, no refusal and no park. Once the first has merged, the
/// second reads main as the first left it and checks against that.
#[test]
fn two_tickets_merging_into_one_repo_check_and_merge_one_after_the_other() {
    use std::sync::mpsc::channel;
    const LEASE: Duration = Duration::from_millis(300);
    let (second_world, _) = file_world("overlap-b");
    let db = second_world.passes.join("yard.db");
    let clock = second_world.clock.clone();
    let first = second_world.ticket(TicketKind::Task, &[]);
    let second = second_world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&second_world, first);
    let (in_merge, merge_called) = channel::<()>();
    let (release, released) = channel::<()>();

    let first_pass = {
        let (db, clock) = (db.clone(), clock.clone());
        std::thread::spawn(move || {
            let world = World {
                passes: passes_dir("overlap-a"),
                store: Store::open(&db, clock.clone()).unwrap(),
                clock: clock.clone(),
                github: FakeGitHub::new(),
                jobs: FakeJobRunner::new(),
                git: FakeGit::new(),
            };
            // The local check, then the merge check, during which the clock
            // runs on past the lease.
            world.jobs.on_start(JobKind::Check, |_| {});
            let (clock, db) = (clock.clone(), db.clone());
            world.jobs.on_start(JobKind::Check, move |_| {
                run_clock_on(&clock, &db, 3);
            });
            world.github.before_next_merge(move || {
                in_merge.send(()).unwrap();
                released.recv().unwrap();
            });
            main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
            drive_with(&world, &merge_checked_for(&world, LEASE), first)
        })
    };
    // The first pass is inside its merge call, holding the lock.
    merge_called.recv().unwrap();
    assert_eq!(
        second_world.store.merge_lock_holder(&repo).unwrap(),
        Some(first)
    );
    run_clock_on(&clock, &db, 5);

    // The second ticket reaches the merge step meanwhile, a second lease past
    // the first's last renewal and several past its take.
    let outcome = drive_with(
        &second_world,
        &merge_checked_for(&second_world, LEASE),
        second,
    );
    assert!(waits_on_merge_lock(&outcome, &repo, first), "{outcome:?}");
    assert!(merge_checks(&second_world).is_empty());
    let record = second_world.record(second);
    for name in ["merge.done", "merge.refused", "parked"] {
        assert!(!record.contains(&name.to_string()), "{record:?}");
    }

    // The first merges, and its lock goes with the merge call.
    release.send(()).unwrap();
    assert_eq!(first_pass.join().unwrap(), Outcome::Done);
    assert_eq!(second_world.store.merge_lock_holder(&repo).unwrap(), None);
    let merged = second_world
        .store
        .events(first)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "merge.done")
        .unwrap()
        .payload["commit"]
        .as_str()
        .unwrap()
        .to_string();

    // Main is now the first's merge commit. The second reads it and checks
    // the merge with it, and only then merges.
    second_world
        .git
        .set_merge_main(MergeMain::Merged(sha(&merged)));
    second_world.github.queue_base_heads(&[&merged, &merged]);
    assert_eq!(
        drive_with(
            &second_world,
            &merge_checked_for(&second_world, LEASE),
            second
        ),
        Outcome::Done
    );
    assert_eq!(merge_checks(&second_world).len(), 1);
    let ran_on: Vec<_> = second_world
        .store
        .jobs(second)
        .unwrap()
        .iter()
        .filter(|job| job.kind == JobKind::Check)
        .map(|job| job.commit.clone())
        .collect();
    assert_eq!(ran_on, [Some(sha("c1")), Some(sha(&merged))]);
    assert_eq!(second_world.store.merge_lock_holder(&repo).unwrap(), None);
    let _ = std::fs::remove_dir_all(second_world.passes.clone());
}

/// t-473 (D-473-3): the keeper finds the lock gone while the merge call is
/// in flight and tells the merge thread, which aborts the call: nothing
/// merges, the pass waits on the lock, and its next pass merges.
#[test]
fn a_merge_call_is_aborted_when_the_keeper_loses_the_lock() {
    const LEASE: Duration = Duration::from_millis(150);
    let (world, _) = file_world("keeper-lost");
    let db = world.passes.join("yard.db");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    {
        let (db, repo) = (db.clone(), repo.clone());
        world.github.lose_lock_in_next_merge(move || {
            // The lock row goes, as a lost write or a rival's take would
            // leave it; the keeper's next tick finds it so, and the call
            // waits for that.
            rusqlite::Connection::open(&db)
                .unwrap()
                .execute("DELETE FROM merge_locks WHERE repo = ?1", [&repo])
                .unwrap();
        });
    }

    let outcome = drive_with(&world, &merge_checked_for(&world, LEASE), ticket);

    assert!(waits_on_merge_lock(&outcome, &repo, ticket), "{outcome:?}");
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert!(!world.record(ticket).contains(&"merge.refused".to_string()));
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);

    assert_eq!(
        drive_with(&world, &merge_checked_for(&world, LEASE), ticket),
        Outcome::Done
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// t-473 (D-473-5): a keeper whose renewals fail makes the merge step refuse
/// to call GitHub's merge, though the lease is still live: nothing merges,
/// the pass waits on the lock, and its next pass merges. The writes fail
/// from inside the merge call, which waits until the keeper has found it.
#[test]
fn a_merge_step_whose_keeper_failed_does_not_call_merge() {
    const LEASE: Duration = Duration::from_millis(150);
    let (world, _) = file_world("keeper-failed");
    let db = world.passes.join("yard.db");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.github.lose_lock_in_next_merge(move || {
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER keeper_fails BEFORE UPDATE ON merge_locks
                 BEGIN SELECT RAISE(ABORT, 'no write'); END",
            )
            .unwrap();
    });

    let outcome = drive_with(&world, &merge_checked_for(&world, LEASE), ticket);

    assert!(waits_on_merge_lock(&outcome, &repo, ticket), "{outcome:?}");
    let record = world.record(ticket);
    assert!(!record.contains(&"merge.done".to_string()), "{record:?}");
    assert!(!record.contains(&"merge.refused".to_string()));
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);

    rusqlite::Connection::open(world.passes.join("yard.db"))
        .unwrap()
        .execute_batch("DROP TRIGGER keeper_fails")
        .unwrap();
    assert_eq!(
        drive_with(&world, &merge_checked_for(&world, LEASE), ticket),
        Outcome::Done
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// t-473: a holder that dies leaves its lock to its lease, which frees it.
#[test]
fn a_merge_lock_whose_holder_died_is_free_when_its_lease_ends() {
    let world = World::new();
    let dead = world.ticket(TicketKind::Task, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world
        .store
        .take_merge_lock(&repo, dead, "lane-b", MERGE_LOCK)
        .unwrap();
    let outcome = drive_with(&world, &merge_checked(&world), ticket);
    assert!(waits_on_merge_lock(&outcome, &repo, dead), "{outcome:?}");

    world.clock.advance(MERGE_LOCK + Duration::from_secs(1));

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
    assert_eq!(merge_checks(&world).len(), 1);
}

/// t-473: a lock on another repo holds no merge here.
#[test]
fn tickets_in_two_repos_do_not_wait_on_each_others_merge_lock() {
    let world = World::new();
    let other = world.ticket(TicketKind::Task, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .take_merge_lock("example/elsewhere", other, "lane-b", MERGE_LOCK)
        .unwrap();

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
    assert_eq!(merge_checks(&world).len(), 1);
}

/// t-473: a pass whose lease ran out during its check does not merge: it
/// takes its turn again, and merges on that turn.
#[test]
fn a_merge_check_that_outlives_its_merge_lock_does_not_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    // The local check, then the merge check: the second outlives the lease.
    for _ in 0..2 {
        let clock = world.clock.clone();
        world.jobs.on_start(JobKind::Check, move |_| {
            clock.advance(MERGE_LOCK + Duration::from_secs(1))
        });
    }

    let outcome = drive_with(&world, &merge_checked(&world), ticket);
    assert!(waits_on_merge_lock(&outcome, &repo, ticket), "{outcome:?}");
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert_eq!(merge_checks(&world).len(), 1);

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
    // Main did not move, so the merge checked is the same commit and the
    // check that passed on it answers again; a moved main is a new commit
    // and a fresh check.
    assert_eq!(merge_checks(&world).len(), 1);
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// t-473: with no `merge_check` the merge step takes no lock.
#[test]
fn with_no_merge_check_the_merge_step_takes_no_lock() {
    let world = World::new();
    let other = world.ticket(TicketKind::Task, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world
        .store
        .take_merge_lock(&repo, other, "lane-b", MERGE_LOCK)
        .unwrap();

    assert_eq!(drive(&world, ticket), Outcome::Done);
}

#[test]
fn with_no_merge_check_the_merge_step_runs_none() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert!(merge_checks(&world).is_empty());
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn a_base_that_moves_while_the_merge_check_runs_waits_instead_of_merging() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    // Main read as b1 before the check and b2 after it.
    world.github.queue_base_heads(&["b1", "b2"]);

    let outcome = drive_with(&world, &merge_checked(&world), ticket);

    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    let record = world.record(ticket);
    assert!(record.contains(&"merge.refused".to_string()), "{record:?}");
    assert!(!record.contains(&"merge.done".to_string()));
    // The base is re-read right before the merge call, after the status post.
    assert!(!world.github.statuses().is_empty());
}

/// The merge step writes the PR's title and body before it first reads the
/// base, so a base that moves during those writes is still seen by the
/// merge-time reads.
#[test]
fn the_merge_step_writes_the_pr_before_it_reads_the_base() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive_with(&world, &merge_checked(&world), ticket);

    assert_eq!(outcome, Outcome::Done);
    let order = world.github.write_and_base_order();
    let first_base = order.iter().position(|call| *call == "base").unwrap();
    assert!(
        !order[first_base..].contains(&"write"),
        "a PR write came after a base read: {order:?}"
    );
    assert!(order[..first_base].contains(&"write"), "{order:?}");
}

/// Hold `ticket`'s merge, by flywheel, as the CLI does.
fn hold_merge(world: &World, ticket: TicketId) {
    world
        .store
        .set_merge_hold(ticket, true, "flywheel", Some("measure first"))
        .unwrap();
}

/// The wait a merge hold set by `hold_merge` shows.
fn merge_held() -> Outcome {
    Outcome::Wait {
        step: Step::Merge,
        on: Wait::MergeHeld("held by flywheel: measure first".to_string()),
    }
}

/// D-252-1: a hold set while the merge check runs is read again before the
/// merge call, so the ticket waits instead of merging.
#[test]
fn a_hold_set_while_the_merge_check_runs_stops_the_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.github.queue_base_heads(&["b1", "b1"]);
    // The first check job is the ticket's own; the second is the merge check.
    let checks = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                hold_merge(&world, ticket);
            }
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        config: Config {
            merge_check: Some("scripts/merge-check.sh".to_string()),
            migrations: None,
            ..world.conductor("lane-a").config
        },
        ..world.conductor_over("lane-a", &jobs)
    };

    assert_eq!(drive_with(&world, &conductor, ticket), merge_held());

    assert_eq!(checks.get(), 2);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
}

/// A hold set while the merge call runs is refused, not passed by the merge:
/// the hold command never succeeds on a ticket the pass then merges. Once the
/// call has ended without a merge, a hold is set and the next pass waits.
#[test]
fn a_hold_set_during_the_merge_call_is_refused() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let refused = Cell::new(false);
    let try_hold = || {
        let result = world
            .store
            .set_merge_hold(ticket, true, "flywheel", Some("measure first"));
        refused.set(result.is_err());
    };
    let github = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &try_hold,
        refusals: Cell::new(1),
        runs_down: Cell::new(false),
    };
    let conductor = Conductor {
        github: &github,
        ..world.conductor("lane-a")
    };

    let outcome = drive_with(&world, &conductor, ticket);
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MergeRefused(_),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(refused.get(), "the hold was set during the merge call");
    assert_eq!(world.store.merge_hold(ticket).unwrap(), None);

    // The call ended: the hold is set now and holds the next pass.
    hold_merge(&world, ticket);
    assert_eq!(drive(&world, ticket), merge_held());
}

/// D-252-2: a merge call that outlasts its lease is still under way when
/// another holder claims the ticket (`yard claim` is not the dispatcher), so
/// a hold set then is refused too, not passed by the merge.
#[test]
fn a_hold_is_refused_after_a_reclaim_inside_the_merge_call() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (refused, fired) = (Cell::new(false), Cell::new(false));
    let reclaim_then_hold = || {
        fired.set(true);
        world.clock.advance(Duration::from_secs(24 * 60 * 60));
        world
            .store
            .claim(ticket, "lane-b", Duration::from_secs(60))
            .unwrap();
        let result = world
            .store
            .set_merge_hold(ticket, true, "flywheel", Some("measure first"));
        refused.set(result.is_err());
    };
    let github = Limited {
        inner: &world.github,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &reclaim_then_hold,
        refusals: Cell::new(1),
        runs_down: Cell::new(false),
    };
    let conductor = Conductor {
        github: &github,
        ..world.conductor("lane-a")
    };

    // The pass that lost its claim ends in an error once the call returns.
    for _ in 0..10 {
        let _ = conductor.run(ticket);
        if fired.get() {
            break;
        }
        let green = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
        world.github.set_pr(PrNumber(1), green).unwrap();
    }
    assert!(fired.get(), "the merge call ran");
    assert!(refused.get(), "the hold was set during the merge call");
    assert_eq!(world.store.merge_hold(ticket).unwrap(), None);
}

/// D-252-1: the hold is the reason a ticket shows when a check is pending at
/// merge too, and once GitHub has refused the merge as often as it may.
#[test]
fn a_merge_hold_shows_over_a_pending_check_and_over_exhausted_refusals() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    hold_merge(&world, ticket);
    assert_eq!(drive(&world, ticket), merge_held());

    // A check turns pending after review: without the hold, a CI wait.
    let pending = FakeGitHub::snapshot(&sha("c1"), CheckState::Pending);
    world.github.set_pr(PrNumber(1), pending).unwrap();
    assert_eq!(world.run(ticket).outcome, merge_held());

    // The PR read shows a head the record did not push, or no checks yet:
    // each is a wait at merge, and the hold shows over it.
    let stale = FakeGitHub::snapshot(&sha("c0"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), stale).unwrap();
    assert_eq!(world.run(ticket).outcome, merge_held());
    let mut none = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
    none.checks.clear();
    world.github.set_pr(PrNumber(1), none).unwrap();
    assert_eq!(world.run(ticket).outcome, merge_held());

    // GitHub refused the merge as often as it will be asked: without the
    // hold, a park.
    let green = FakeGitHub::snapshot(&sha("c1"), CheckState::Passed);
    world.github.set_pr(PrNumber(1), green).unwrap();
    for count in 1..=5 {
        let event = Event::MergeRefused {
            commit: sha("c1"),
            message: "Base branch was modified".to_string(),
            count,
        };
        append(&world, ticket, &event);
    }
    assert_eq!(world.run(ticket).outcome, merge_held());
    assert!(world.store.parks().unwrap().is_empty());
}

#[test]
fn with_the_base_still_the_merge_check_runs_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.github.queue_base_heads(&["b1", "b1"]);

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    assert_eq!(merge_checks(&world).len(), 1);
}

/// DECISION-mergerecheck-1: a merge check that passed leaves a receipt keyed
/// by the merge's tree, so the retry after main moved during the merge call
/// checks the same tree by the receipt and runs no second merge check.
#[test]
fn a_merge_check_on_a_tree_it_passed_before_is_answered_by_its_receipt() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.git.set_parents("m1", &["head", "main1"]);
    world.github.queue_base_heads(&["b1", "b2"]);
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let started = |kind| {
        if matches!(kind, JobKind::Build | JobKind::Fix) {
            world.git.touch();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..merge_checked(&world)
    };

    let outcome = drive_with(&world, &conductor, ticket);
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert_eq!(merge_checks(&world).len(), 1);

    // The base held still this time; git's merge gives the same tree.
    world.github.queue_base_heads(&["b2", "b2"]);
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    world.git.set_parents("m2", &["head", "main1"]);
    world.git.set_tree("m2", "tree-m1");
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(merge_checks(&world).len(), 1, "the receipt answered it");
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// The script's result depends on the head and main it merged: the same tree
/// from another main is checked again, as a pass the first main excused or
/// one the head's own copy of main made needless would not hold for it.
#[test]
fn a_merge_check_on_the_same_tree_from_another_main_runs_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.git.set_parents("m1", &["head", "main1"]);
    world.github.queue_base_heads(&["b1", "b2"]);
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let started = |kind| {
        if matches!(kind, JobKind::Build | JobKind::Fix) {
            world.git.touch();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        jobs: &jobs,
        ..merge_checked(&world)
    };

    let outcome = drive_with(&world, &conductor, ticket);
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert_eq!(merge_checks(&world).len(), 1);

    // The base held still this time; git's merge gives the same tree.
    world.github.queue_base_heads(&["b2", "b2"]);
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    world.git.set_parents("m2", &["head", "main2"]);
    world.git.set_tree("m2", "tree-m1");
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(
        merge_checks(&world).len(),
        2,
        "another main is another check"
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn a_merge_check_that_passes_on_the_merge_with_main_lets_the_pushed_head_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let checks = merge_checks(&world);
    assert_eq!(checks.len(), 1);
    assert_eq!(
        checks[0]
            .command
            .as_ref()
            .map(|command| command.run.as_str()),
        Some("scripts/merge-check.sh")
    );
    let jobs = world.store.jobs(ticket).unwrap();
    let ran_on: Vec<_> = jobs
        .iter()
        .filter(|job| job.kind == JobKind::Check)
        .map(|job| job.commit.clone())
        .collect();
    assert_eq!(ran_on, [Some(sha("c1")), Some(sha("m1"))]);
    // The merge is of the pushed head; the merge with main was only checked.
    let record = world.record(ticket);
    assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    assert!(!record.contains(&"merge_check.failed".to_string()));
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert_eq!(
        world.github.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
}

/// The output of a merge check that finds two migrations with one version.
const SHARED_VERSION: &str = "migration version 202612071600 is in two files:\n  \
    src/store/migrations/202612071600_ticket_waits.sql\n  \
    src/store/migrations/202612071600_role_alerts.sql\n";

#[test]
fn a_merge_check_that_fails_on_the_merge_with_main_sends_the_build_back_with_its_output() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The build's check passes, the merge check on the merge with main
    // fails, and after the repair both pass.
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&[], &[]),
        SHARED_VERSION,
    );
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let record = world.record(ticket);
    assert_eq!(
        from_ci_merge(&record, 6),
        [
            "wait_ci.merged_main_before_rerun",
            "merge_check.failed",
            "check.failed",
            "check.repaired",
            "check.done",
            "push.done"
        ]
    );
    let events = world.store.events(ticket).unwrap();
    let failed = events
        .iter()
        .find(|event| event.name == "merge_check.failed")
        .unwrap();
    assert_eq!(failed.payload["commit"], "m1");
    assert_eq!(failed.payload["base"], "m1");
    let output = failed.payload["output"].as_str().unwrap();
    assert!(output.contains("202612071600_ticket_waits.sql"), "{output}");
    assert!(output.contains("202612071600_role_alerts.sql"), "{output}");
    // The build is sent back once with the merge check's log as what failed.
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    let repair = builds[1].repair.as_ref().expect("a repair");
    assert!(repair.tests.is_empty());
    // The repaired head is checked, pushed, waits on CI and is reviewed
    // again before it merges, and the merge check runs on it too.
    assert_eq!(merge_checks(&world).len(), 2);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    let after = record
        .iter()
        .position(|name| name == "check.repaired")
        .unwrap();
    let rest = &record[after..];
    assert!(rest.contains(&"wait_ci.done".to_string()), "{rest:?}");
    assert!(rest.contains(&"review.done".to_string()), "{rest:?}");
    assert!(rest.contains(&"merge.done".to_string()), "{rest:?}");
}

#[test]
fn a_merge_check_that_fails_again_after_its_repair_parks_job_failed() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let fail = || {
        world.jobs.script_text(
            JobKind::Check,
            JobState::Failed,
            local_failure(&[], &[]),
            SHARED_VERSION,
        )
    };
    let pass = || {
        world
            .jobs
            .script(JobKind::Check, JobState::Succeeded, JobOutput::None)
    };
    // Local check, merge check, local check after the repair, merge check.
    pass();
    fail();
    pass();
    fail();
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    let Outcome::Park(report) = drive_with(&world, &merge_checked(&world), ticket) else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(report.step, Step::Merge);
    assert!(
        report.seen.contains("the merge check failed"),
        "{}",
        report.seen
    );
    assert!(
        report.seen.contains("202612071600_role_alerts.sql"),
        "{}",
        report.seen
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    let record = world.record(ticket);
    let failures = record
        .iter()
        .filter(|name| *name == "merge_check.failed")
        .count();
    assert_eq!(failures, 2);
    assert!(!record.contains(&"merge.done".to_string()));
}

/// t-542: at the merge step, main's merge into the branch renumbers the
/// branch's migration after main's newest. The renumbered merge is the new
/// head: recorded with `migration.renumbered` and no `merge.resolved`, so
/// the reviews before it still count, then checked, pushed and merged, and
/// no merge check fails on the clash.
#[test]
fn a_merge_of_main_that_renumbers_a_migration_is_the_head_that_merges() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.git.set_renumber(vec![Renumber {
        from: "202612111000_widgets.sql".to_string(),
        to: "202612111101_widgets.sql".to_string(),
        files: vec!["src/store/migration_checks.rs".to_string()],
    }]);
    let conductor = merge_checked(&world);
    let conductor = Conductor {
        config: Config {
            migrations: Some(Migrations {
                dir: "src/store/migrations".to_string(),
                version: VersionFormat::Minute,
            }),
            ..conductor.config.clone()
        },
        ..conductor
    };
    let reviews_before = |record: &[String]| {
        let at = record.iter().position(|name| name == "wait_ci.merged_main");
        record[..at.expect("a merge of main")]
            .iter()
            .filter(|name| *name == "review.done")
            .count()
    };

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    let record = world.record(ticket);
    let at = record
        .iter()
        .position(|name| name == "wait_ci.merged_main")
        .expect("the renumbered merge recorded");
    assert_eq!(record[at + 1], "migration.renumbered", "{record:?}");
    assert!(
        !record.contains(&"merge.resolved".to_string()),
        "{record:?}"
    );
    assert!(
        !record.contains(&"merge_check.failed".to_string()),
        "{record:?}"
    );
    let events = world.store.events(ticket).unwrap();
    let renumbered = events
        .iter()
        .find(|event| event.name == "migration.renumbered")
        .unwrap();
    let head = renumbered.payload["commit"].as_str().unwrap().to_string();
    assert_ne!(head, "m1");
    assert_eq!(renumbered.payload["from"], "202612111000_widgets.sql");
    assert_eq!(renumbered.payload["to"], "202612111101_widgets.sql");
    assert_eq!(
        renumbered.payload["files"],
        serde_json::json!(["src/store/migration_checks.rs"])
    );
    // The renumbered merge is what is pushed and merged, after its own
    // check and merge check; the merge with main is never checked unrenumbered.
    assert_eq!(world.git.pushed(), [sha("c1"), sha(&head)]);
    let checked: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Check)
        .map(|job| job.commit)
        .collect();
    assert!(!checked.contains(&Some(sha("m1"))), "{checked:?}");
    assert!(checked.contains(&Some(sha(&head))), "{checked:?}");
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
    // No review ran again for the renumber.
    let reviews = record.iter().filter(|name| *name == "review.done").count();
    assert_eq!(reviews, reviews_before(&record), "{record:?}");
}

/// With no `migrations` set, a merge of main renumbers nothing.
#[test]
fn with_no_migrations_set_a_merge_of_main_renumbers_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.git.set_renumber(vec![Renumber {
        from: "202612111000_widgets.sql".to_string(),
        to: "202612111101_widgets.sql".to_string(),
        files: Vec::new(),
    }]);

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    assert_eq!(world.git.renumber_calls(), 0);
    assert!(
        !world
            .record(ticket)
            .contains(&"migration.renumbered".to_string())
    );
}

#[test]
fn a_merge_check_on_a_merge_with_main_that_conflicts_starts_the_merge_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    main_moves_before_the_merge(&world, conflict);

    let report = merge_checked(&world).run(ticket).unwrap();

    let record = world.record(ticket);
    assert!(
        record.contains(&"merge.repair_started".to_string()),
        "{record:?} {report:?}"
    );
    assert!(merge_checks(&world).is_empty());
}

#[test]
fn a_merge_check_killed_at_its_timeout_takes_the_failed_check_on_the_merge_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        timed_out(&[], &["store::slow"], &[], false),
        SHARED_VERSION,
    );
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let record = world.record(ticket);
    assert!(
        record.contains(&"merge_check.failed".to_string()),
        "{record:?}"
    );
    assert!(record.contains(&"check.repaired".to_string()), "{record:?}");
    let events = world.store.events(ticket).unwrap();
    let failed = events
        .iter()
        .find(|event| event.name == "check.failed")
        .unwrap();
    assert_eq!(failed.payload["running"][0], "store::slow");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

/// Today's default pipeline written as config, with a formatter's check,
/// `format`, as a `command` node between the build and the check: its
/// `fail` goes to the repair. `RECEIPT` is the node's `receipt` line.
const FORMAT_PIPELINE: &str = r#"
[pipeline.fmt]
rounds_node = "fix"

[pipeline.fmt.questions]
type = "job"
brief = "questions"
done = "diagnose"

[pipeline.fmt.diagnose]
type = "job"
brief = "diagnose"
when = "diagnose_first"
done = "build"

[pipeline.fmt.build]
type = "job"
brief = "build"
done = "format"

[pipeline.fmt.format]
type = "command"
run = "cargo fmt --check"
RECEIPT
pass = "check"
fail = "repair"

[pipeline.fmt.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.fmt.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "format"

[pipeline.fmt.publish]
type = "publish"
done = "wait_ci"

[pipeline.fmt.wait_ci]
type = "wait_ci"
pass = "code_review"

[pipeline.fmt.code_review]
type = "review"
kind = "code"
approved = "behaviour_review"
findings = "behaviour_review"

[pipeline.fmt.behaviour_review]
type = "review"
kind = "behaviour"
approved = "merge"
findings = "fix"

[pipeline.fmt.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "format"

[pipeline.fmt.merge]
type = "merge"
"#;

/// The repo's pipelines: `fmt`, its `format` node with `receipt` set as
/// given.
fn format_pipelines(receipt: bool) -> yard::conductor::pipeline_load::RepoPipelines {
    let text = FORMAT_PIPELINE.replace("RECEIPT", &format!("receipt = {receipt}"));
    yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    }
}

/// [`FORMAT_PIPELINE`] with its build node named `name`, brief kept.
fn build_named(name: &str) -> yard::conductor::pipeline_load::RepoPipelines {
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace("[pipeline.fmt.build]", &format!("[pipeline.fmt.{name}]"))
        .replace("done = \"build\"", &format!("done = \"{name}\""));
    yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    }
}

/// The node the ticket's record, up to its `build.done`, names as gone on
/// `pipelines`.
fn gone_at_build(
    world: &World,
    ticket: TicketId,
    pipelines: &yard::conductor::pipeline_load::RepoPipelines,
) -> Option<String> {
    let mut events = Vec::new();
    for row in world.store.events(ticket).unwrap() {
        let done = row.name == "build.done";
        events.push(Event::from_row(&row).unwrap());
        if done {
            break;
        }
    }
    let facts = yard::conductor::Facts::fold(&events);
    pipelines.loaded.get("fmt").unwrap().gone(&facts)
}

/// t-530: a build the conductor ran in a node named `make` records that
/// name, so the pipeline unchanged has no node gone, and the node renamed
/// (its brief kept), or named back `build`, is gone for the ticket.
#[test]
fn a_build_result_names_the_node_that_ran_and_a_rename_makes_it_gone() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_on(&world, ticket, build_named("make"), &|_| {}),
        Outcome::Done
    );

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["node"], "make");
    // The node is written when the job is sent, for a restart to read.
    assert_eq!(
        world
            .store
            .job_producer(JobId(built.payload["job"].as_i64().unwrap()))
            .unwrap()
            .as_deref(),
        Some("make")
    );
    assert_eq!(gone_at_build(&world, ticket, &build_named("make")), None);
    for renamed in ["build", "forge"] {
        assert_eq!(
            gone_at_build(&world, ticket, &build_named(renamed)).as_deref(),
            Some("make"),
            "{renamed}"
        );
    }
}

/// t-530: a build job that ended with no `build.done`, taken after a restart
/// on a config that renamed its node, is of the node it was sent for.
#[test]
fn a_recovered_build_keeps_the_node_it_was_sent_for_when_the_config_renamed_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let asked = world
        .store
        .new_job(run, ticket, JobKind::Questions)
        .unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    for job in [asked.id, left.id] {
        world
            .store
            .finish_job(job, JobState::Succeeded, &empty_report(&world), None)
            .unwrap();
    }
    // The job was sent for `make`; the config the daemon restarts on names
    // that node `forge`.
    world.store.set_job_producer(left.id, "make").unwrap();
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();
    let mut conductor = world.conductor("lane-a");
    conductor.config.pipelines = build_named("forge");

    conductor.run(ticket).unwrap();

    assert!(jobs_of(&world, JobKind::Build).is_empty());
    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["job"], left.id.0);
    assert_eq!(built.payload["node"], "make");
    assert_eq!(
        gone_at_build(&world, ticket, &build_named("forge")).as_deref(),
        Some("make")
    );
}

/// t-530: a build job still running when the daemon stopped, found again on
/// a config that renamed its node, is reattached to, and its result is of the
/// node it was sent for, not the one the config now names.
#[test]
fn a_build_reattached_to_after_a_rename_keeps_the_node_it_was_sent_for() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let asked = world
        .store
        .new_job(run, ticket, JobKind::Questions)
        .unwrap();
    world
        .store
        .finish_job(asked.id, JobState::Succeeded, &empty_report(&world), None)
        .unwrap();
    // The build job was sent for `make` and had not ended.
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.store.set_job_producer(left.id, "make").unwrap();
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();
    // The daemon restarts on a config that names the node `forge`.
    let mut conductor = world.conductor("lane-a");
    conductor.config.pipelines = build_named("forge");

    conductor.run(ticket).unwrap();

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["job"], left.id.0);
    assert_eq!(built.payload["node"], "make");
    assert_eq!(
        world.store.job_producer(left.id).unwrap().as_deref(),
        Some("make")
    );
    assert_eq!(
        gone_at_build(&world, ticket, &build_named("forge")).as_deref(),
        Some("make")
    );
}

/// Drive `ticket` on `pipelines`, with receipts on as [`drive_receipts`]
/// has them, and `at_start` called as each job starts.
fn drive_on(
    world: &World,
    ticket: TicketId,
    pipelines: yard::conductor::pipeline_load::RepoPipelines,
    at_start: &dyn Fn(JobKind),
) -> Outcome {
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let started = |kind| {
        if matches!(kind, JobKind::Build | JobKind::Fix) {
            world.git.touch();
        }
        at_start(kind);
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.config.pipelines = pipelines;
    drive_with(world, &conductor, ticket)
}

/// The record's node events and repairs, oldest first.
fn nodes_done(world: &World, ticket: TicketId) -> Vec<String> {
    world
        .record(ticket)
        .into_iter()
        .filter(|name| {
            name.starts_with("command.")
                || name.starts_with("check.")
                || name == "build.done"
                || name == "fix.done"
        })
        .collect()
}

/// pipeline.md, P7: a formatter's check as a `command` node before the
/// check runs on the build's head; its failure sends the build back to
/// repair it, as a failed check does, and the repaired head runs it again
/// before the check.
#[test]
fn a_formatter_s_check_before_the_check_runs_and_loops_to_a_repair_on_fail() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("exit 1"));

    assert_eq!(
        drive_on(&world, ticket, format_pipelines(false), &|_| {}),
        Outcome::Done
    );

    assert_eq!(
        nodes_done(&world, ticket),
        [
            "build.done",
            "command.failed",
            "check.repaired",
            "command.done",
            "check.done"
        ]
    );
    let checks = jobs_of(&world, JobKind::Check);
    let runs: Vec<Option<String>> = checks
        .iter()
        .map(|spec| spec.command.as_ref().map(|command| command.run.clone()))
        .collect();
    assert_eq!(
        runs,
        [
            Some("cargo fmt --check".to_string()),
            Some("cargo fmt --check".to_string()),
            None
        ]
    );
    // The build is sent back to repair it: one repair, of the build.
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    let failed = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "command.failed")
        .unwrap();
    assert_eq!(failed.payload["node"], "format");
    assert_eq!(failed.payload["outcome"], "fail");
}

/// A formatter that rewrites a file, though it exits 0, is `fail`, naming
/// the file: a command must leave the worktree as it found it.
#[test]
fn a_formatter_that_rewrites_a_file_is_fail() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let checks = Cell::new(0);
    let at_start = |kind| {
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                world.git.touch();
                world.git.set_uncommitted(&["src/lib.rs"]);
            }
        }
    };

    assert_eq!(
        drive_on(&world, ticket, format_pipelines(false), &at_start),
        Outcome::Done
    );

    let failed = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "command.failed")
        .expect("a command.failed");
    assert_eq!(failed.payload["files"], serde_json::json!(["src/lib.rs"]));
    assert_eq!(
        nodes_done(&world, ticket),
        [
            "build.done",
            "command.failed",
            "check.repaired",
            "command.done",
            "check.done"
        ]
    );
}

/// Drive a fresh ticket on the format pipeline with `edit` applied to its
/// text; the names of the nodes its reviews were recorded against.
fn review_nodes_run(edit: &dyn Fn(String) -> String) -> (Outcome, Vec<String>, World) {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = edit(FORMAT_PIPELINE.replace("RECEIPT", "receipt = false"));
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };
    let outcome = drive_on(&world, ticket, pipelines, &|_| {});
    let nodes = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "review.done")
        .map(|event| event.payload["node"].as_str().unwrap_or("").to_string())
        .collect();
    (outcome, nodes, world)
}

/// A pipeline with only a behaviour review runs that review, and records it
/// against its node: no code review runs first.
#[test]
fn a_pipeline_with_only_a_behaviour_review_runs_only_that() {
    let (outcome, nodes, world) = review_nodes_run(&|text| {
        let cut = text.find("[pipeline.fmt.code_review]").unwrap();
        let end = text.find("[pipeline.fmt.behaviour_review]").unwrap();
        format!("{}{}", &text[..cut], &text[end..])
            .replace("pass = \"code_review\"", "pass = \"behaviour_review\"")
    });
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(nodes, ["behaviour_review"]);
    assert!(jobs_of(&world, JobKind::Review).is_empty());
}

/// Two `review` nodes of one kind are each read, each recorded against its
/// own node, and the ticket reaches the merge.
#[test]
fn two_reviews_of_one_kind_are_each_read_against_their_own_node() {
    let (outcome, nodes, _) = review_nodes_run(&|text| {
        text.replace(
            "[pipeline.fmt.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"",
            "[pipeline.fmt.behaviour_review]\ntype = \"review\"\nkind = \"code\"",
        )
    });
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(nodes, ["code_review", "behaviour_review"]);
}

/// The review nodes run in the order the graph reaches them, not the order
/// the pipeline declares them: a behaviour review that comes first by its
/// edges runs first, though the code review is declared first.
#[test]
fn reviews_run_in_the_order_of_the_graph_not_of_the_declaration() {
    let (outcome, nodes, _) = review_nodes_run(&|text| {
        text.replace(
            "approved = \"merge\"\nfindings = \"fix\"",
            "approved = \"code_review\"\nfindings = \"fix\"",
        )
        .replace(
            "approved = \"behaviour_review\"\nfindings = \"behaviour_review\"",
            "approved = \"merge\"\nfindings = \"fix\"",
        )
        .replace("pass = \"code_review\"", "pass = \"behaviour_review\"")
    });
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(nodes, ["behaviour_review", "code_review"]);
}

/// The check repair's node names a configured form: its job ends against
/// that form, not the shipped repair form.
#[test]
fn a_check_repair_ends_with_its_node_s_configured_form() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("exit 1"));
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace(
            "brief = \"repair\"\n",
            "brief = \"repair\"\nform = \"fixit\"\n",
        )
        + "\n[forms.fixit.note]\nrequired = true\nreaders = [\"pr\"]\n";
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };

    assert_eq!(drive_on(&world, ticket, pipelines, &|_| {}), Outcome::Done);

    let builds: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    assert_eq!(world.store.job_node(builds[0].id).unwrap(), None);
    assert_eq!(
        world.store.job_node(builds[1].id).unwrap().as_deref(),
        Some("form:fixit")
    );
}

/// A `limit` on a `command` node bounds the cycle it is in: once its command
/// has failed as often as the limit allows, the ticket parks with the
/// limit's reason instead of running it again.
#[test]
fn a_command_node_s_own_limit_parks_the_ticket() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..6 {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended("exit 1"));
    }
    let text = FORMAT_PIPELINE.replace(
        "RECEIPT",
        "receipt = false\nlimit = { park = 2, reason = \"job_failed\" }",
    );
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };

    let outcome = drive_on(&world, ticket, pipelines, &|_| {});

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let failed = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "command.failed")
        .count();
    assert_eq!(failed, 1);
}

/// A file already uncommitted before the command, rewritten by it, is a
/// change too: the paths dirty before and after are the same, the content
/// is not.
#[test]
fn a_formatter_that_rewrites_an_already_dirty_file_is_fail() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let checks = Cell::new(0);
    let at_start = |kind| {
        if kind == JobKind::Build && checks.get() == 0 {
            world.git.touch();
            world.git.set_uncommitted(&["src/lib.rs"]);
            world
                .git
                .set_worktree_diff("diff --git a/src/lib.rs b/src/lib.rs\n+one");
        }
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                world
                    .git
                    .set_worktree_diff("diff --git a/src/lib.rs b/src/lib.rs\n+two");
            }
        }
    };

    drive_on(&world, ticket, format_pipelines(false), &at_start);

    let names = nodes_done(&world, ticket);
    assert_eq!(names[..2], ["build.done", "command.failed"], "{names:?}");
    let failed = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "command.failed")
        .unwrap();
    assert_eq!(failed.payload["files"], serde_json::json!(["src/lib.rs"]));
}

/// A `command` node without `receipt = true` runs again on a tree it has
/// passed: a fix whose commit holds the build's files runs the formatter
/// again, while the check takes its receipt. With `receipt = true` the
/// formatter takes its receipt too.
#[test]
fn a_command_without_a_receipt_runs_again_on_a_tree_it_has_passed() {
    for (receipt, runs) in [(false, 2), (true, 1)] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        one_finding(&world);
        // The fix's commit holds the build's files.
        world.git.set_tree("c2", "tree-c1");
        assert_eq!(
            drive_on(&world, ticket, format_pipelines(receipt), &|_| {}),
            Outcome::Done
        );
        let formats = jobs_of(&world, JobKind::Check)
            .into_iter()
            .filter(|spec| spec.command.is_some())
            .count();
        assert_eq!(formats, runs, "receipt = {receipt}");
        let done: Vec<serde_json::Value> = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "command.done")
            .map(|event| event.payload)
            .collect();
        assert_eq!(done.len(), 2, "receipt = {receipt}");
        assert_eq!(done[1]["commit"], "c2");
        assert_eq!(done[1].get("receipt").is_some(), receipt, "{}", done[1]);
        // The check took its receipt either way.
        assert_eq!(
            checks_done(&world, ticket)[1]["receipt"],
            checks_done(&world, ticket)[0]["job"]
        );
    }
}

/// The t-166 case: a ticket parked `surveyor` on a held finding whose text
/// starts `UNDECIDED:`. A bare unpark parks it again at once, the finding
/// still open. An unpark with a ruling closes the finding as `yard settle`
/// does, so the next pass runs no fix round, does not park on it again,
/// and merges (t-263).
#[test]
fn an_unpark_with_a_ruling_closes_the_undecided_finding_it_rules_on() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "UNDECIDED: does the widget warn on a fourth item?".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let held = JobOutput::Verify {
        quotes: quoted(&[FindingId(1)]),
        titles: Default::default(),
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![FindingId(1)],
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, held);
    let parked = |world: &World| -> Vec<String> {
        world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|row| row.name == "parked")
            .map(|row| row.payload["reason"].as_str().unwrap().to_string())
            .collect()
    };

    let Outcome::Park(report) = drive(&world, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Surveyor);

    // A bare unpark changes nothing: the next pass parks on it again.
    world.store.unpark(ticket, "flywheel", || Ok(())).unwrap();
    assert!(matches!(drive(&world, ticket), Outcome::Park(_)));
    assert_eq!(parked(&world), ["surveyor", "surveyor"]);
    assert_eq!(world.store.open_findings(ticket).unwrap().len(), 1);

    let decision = world
        .store
        .unpark_with_ruling(
            ticket,
            yard::store::DecisionKind::Role,
            "flywheel",
            "The widget warns; the doc line stands.",
            None,
            None,
            false,
            None,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    let rows = world.store.events(ticket).unwrap();
    let tail = &rows[rows.len() - 2..];
    assert_eq!(tail[0].name, "findings.settled");
    assert_eq!(
        tail[0].payload,
        serde_json::json!({"findings": [1], "by": "flywheel", "cause": "disputed"})
    );
    assert_eq!(tail[1].name, "unparked");
    assert_eq!(tail[1].payload["ruling"], decision.name());
    assert_eq!(tail[1].payload.get("findings"), None);

    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(parked(&world), ["surveyor", "surveyor"]);
    let kinds = world.job_kinds();
    assert_eq!(kinds.iter().filter(|k| **k == JobKind::Fix).count(), 1);
}

/// A conductor whose repo names `crates/loop/src/reviewer` for a second
/// review by `surveyor`, and `scripts/check` as a file a required check
/// runs (move.md, "A second review for named paths").
fn second_review_conductor(world: &World) -> Conductor<'_> {
    let mut conductor = world.conductor("lane-a");
    conductor.config.second_review = Some(yard::config::SecondReviewGate {
        paths: vec!["crates/loop/src/reviewer".to_string()],
        check_paths: vec!["scripts/check".to_string()],
        role: "surveyor".to_string(),
    });
    conductor
}

/// A world whose build runs on family `a` and whose reviews take `reviews`.
fn second_review_world(reviews: &[(&str, &str)]) -> World {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-1", "a")]);
    let reviews = reviews
        .iter()
        .map(|(model, family)| entry(model, family))
        .collect();
    world.jobs.use_list(JobKind::Review, Tier::Normal, reviews);
    world
}

/// The models of the ticket's review jobs, oldest first.
fn review_models(world: &World, ticket: TicketId) -> Vec<String> {
    let jobs = world.store.jobs(ticket).unwrap();
    jobs.into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .filter_map(|job| job.model)
        .collect()
}

/// The ticket's pushed head, as its newest `push.done` names it.
fn pushed_head(world: &World, ticket: TicketId) -> String {
    let events = world.store.events(ticket).unwrap();
    let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
    pushed.payload["commit"].as_str().unwrap().to_string()
}

fn approve(world: &World, ticket: TicketId, role: &str, head: &str) {
    append(
        world,
        ticket,
        &Event::SecondReviewApproved {
            role: role.to_string(),
            head: CommitSha(head.to_string()),
        },
    );
}

/// A diff that touches a named path waits at merge for a review by a family
/// neither the build (`a`) nor the first review (`b`) used, and merges once
/// that review ends with no finding.
#[test]
fn a_named_path_merges_after_a_third_family_reviews_it() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs", "README.md"]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &second_review_conductor(&world), ticket),
        Outcome::Done
    );

    assert_eq!(review_models(&world, ticket), ["b-1", "c-1"]);
    let started = world.jobs.started();
    let second = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Review)
        .nth(1)
        .unwrap();
    assert_eq!(second.authors, ["a", "b"]);
    assert!(second.brief.contains("crates/loop/src/reviewer/mod.rs"));
    let events = world.store.events(ticket).unwrap();
    let due = events
        .iter()
        .find(|e| e.name == "second_review.due")
        .unwrap();
    assert_eq!(
        due.payload,
        serde_json::json!({
            "head": pushed_head(&world, ticket),
            "paths": ["crates/loop/src/reviewer/mod.rs"],
            "role": "surveyor",
        })
    );
    let nodes: Vec<_> = events
        .iter()
        .filter(|e| e.name == "review.done")
        .map(|e| e.payload["node"].clone())
        .collect();
    assert!(
        nodes.contains(&serde_json::json!("second_review")),
        "{nodes:?}"
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// The second review's findings go through the usual fix round, and its
/// own verify judges the fix.
#[test]
fn a_second_review_s_finding_is_fixed_and_verified_before_the_merge() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .jobs
        .use_list(JobKind::Verify, Tier::Normal, vec![entry("c-2", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    // The first review approves; the second finds one thing.
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            findings: vec![],
            blocks_main: vec![],
            notes: Vec::new(),
        },
    );
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            findings: vec![(
                "The reviewer drops a finding it cannot parse.".to_string(),
                Cause::Implementation,
            )],
            blocks_main: vec![],
            notes: Vec::new(),
        },
    );
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &second_review_conductor(&world), ticket),
        Outcome::Done
    );

    let kinds = world.job_kinds();
    assert_eq!(kinds.iter().filter(|k| **k == JobKind::Fix).count(), 1);
    assert_eq!(kinds.iter().filter(|k| **k == JobKind::Verify).count(), 1);
    let events = world.store.events(ticket).unwrap();
    let verify = events.iter().find(|e| e.name == "verify.done").unwrap();
    assert_eq!(verify.payload["node"], "second_review");
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// With no third family on the review list, the merge waits with cause
/// `second_review`, saying so, until `role` approves the head being merged.
/// A test file under a named prefix is a match too.
#[test]
fn a_named_path_with_no_third_family_merges_on_the_role_s_approval() {
    let world = second_review_world(&[("b-1", "b")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/tests/parse.rs"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = second_review_conductor(&world);

    let outcome = drive_with(&world, &conductor, ticket);
    let Outcome::Wait {
        on: Wait::SecondReview(why),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("no third model family"), "{why}");
    assert!(why.contains("surveyor's approval"), "{why}");
    assert!(!world.record(ticket).contains(&"parked".to_string()));

    // An approval of another head, or by another role, does not count.
    let head = pushed_head(&world, ticket);
    approve(&world, ticket, "surveyor", "0ld");
    approve(&world, ticket, "flywheel", &head);
    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));

    approve(&world, ticket, "surveyor", &head);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(review_models(&world, ticket), ["b-1"]);
}

/// A diff that touches no named path merges as it does today.
#[test]
fn a_diff_touching_no_named_path_merges_with_no_second_review() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewers.rs", "README.md"]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &second_review_conductor(&world), ticket),
        Outcome::Done
    );

    assert_eq!(review_models(&world, ticket), ["b-1"]);
    assert!(
        !world
            .record(ticket)
            .contains(&"second_review.due".to_string())
    );
}

/// A diff that changes what a required check does waits for `role`'s
/// approval, whatever the paths: no review stands in for it.
#[test]
fn a_change_to_a_required_check_waits_for_the_role_s_approval() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world.git.set_changed_paths(&["scripts/check"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = second_review_conductor(&world);

    let outcome = drive_with(&world, &conductor, ticket);
    let Outcome::Wait {
        on: Wait::SecondReview(why),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("required check"), "{why}");
    assert_eq!(review_models(&world, ticket), ["b-1"]);

    approve(&world, ticket, "surveyor", &pushed_head(&world, ticket));
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
}

/// An approval by a role the repo no longer names does not stop the review:
/// after `role` changes, a head approved by the old role is reviewed by a
/// third family when one is configured.
#[test]
fn an_approval_by_a_role_the_repo_dropped_does_not_stop_the_second_review() {
    let world = second_review_world(&[("b-1", "b")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let surveyor = second_review_conductor(&world);
    assert!(matches!(
        drive_with(&world, &surveyor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));
    approve(&world, ticket, "surveyor", &pushed_head(&world, ticket));

    // The repo now names flywheel, and a third family is configured.
    world.jobs.use_list(
        JobKind::Review,
        Tier::Normal,
        vec![entry("b-1", "b"), entry("c-1", "c")],
    );
    let mut flywheel = second_review_conductor(&world);
    flywheel.config.second_review.as_mut().unwrap().role = "flywheel".to_string();
    assert_eq!(drive_with(&world, &flywheel, ticket), Outcome::Done);

    assert_eq!(review_models(&world, ticket), ["b-1", "c-1"]);
}

/// A first review that failed on family `b` and was done by `c` still rules
/// `b` out of the second review.
#[test]
fn a_failed_first_review_attempt_s_family_is_left_out_of_the_second_review() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    world
        .jobs
        .script(JobKind::Review, JobState::Failed, JobOutput::None);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = second_review_conductor(&world);
    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Park(_)
    ));

    // The retry can only run on `c`; the second review then has no family
    // left, and waits.
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("c-1", "c")]);
    unpark(&world, ticket);
    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));
    // `b` is available again, but its failed first review attempt rules it
    // out.
    world.jobs.use_list(
        JobKind::Review,
        Tier::Normal,
        vec![entry("b-1", "b"), entry("c-1", "c")],
    );
    let outcome = drive_with(&world, &conductor, ticket);
    let models = review_models(&world, ticket);
    assert_eq!(models, ["b-1", "c-1"], "{models:?}");
    let Outcome::Wait {
        on: Wait::SecondReview(why),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("no third model family"), "{why}");
}

/// A fix run on the second reviewer's own family takes that review's
/// standing away: the merge waits for `role`.
#[test]
fn a_fix_on_the_second_reviewer_s_family_voids_that_review() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .jobs
        .use_list(JobKind::Fix, Tier::Normal, vec![entry("c-2", "c")]);
    world
        .jobs
        .use_list(JobKind::Verify, Tier::Normal, vec![entry("b-2", "b")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            findings: vec![],
            blocks_main: vec![],
            notes: Vec::new(),
        },
    );
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            findings: vec![(
                "The reviewer drops a finding it cannot parse.".to_string(),
                Cause::Implementation,
            )],
            blocks_main: vec![],
            notes: Vec::new(),
        },
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = second_review_conductor(&world);

    let outcome = drive_with(&world, &conductor, ticket);
    let Outcome::Wait {
        on: Wait::SecondReview(why),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("also wrote a fix"), "{why}");
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));

    approve(&world, ticket, "surveyor", &pushed_head(&world, ticket));
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
}

/// t-565: a merge call that errors after GitHub took it is read back before
/// the merge lock is released: the PR reads as merged, so the merge is
/// recorded and the lock is not let go with the outcome unknown.
#[test]
fn a_merge_call_that_errors_but_merged_is_recorded_before_the_lock_is_released() {
    let (world, _) = file_world("merge-timeout-readback");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.github.die_after_next_merge();

    let _ = drive_with(&world, &merge_checked(&world), ticket);

    let record = world.record(ticket);
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
}

/// t-565: before each PR read, whether `repo`'s merge lock is held live by
/// `ticket`, read through the database file: one entry per read.
fn lock_at_reads(world: &World, repo: &str, ticket: TicketId) -> Arc<Mutex<Vec<bool>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (db, clock, repo) = (
        world.passes.join("yard.db"),
        world.clock.clone(),
        repo.to_string(),
    );
    let (db, log) = (rusqlite::Connection::open(db).unwrap(), seen.clone());
    let db = Mutex::new(db);
    world.github.on_read(move || {
        let held: Option<(i64, i64)> = db
            .lock()
            .unwrap()
            .query_row(
                "SELECT ticket_id, expires_at FROM merge_locks WHERE repo = ?1",
                [&repo],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok();
        let live = held.is_some_and(|(id, ends)| id == ticket.0 && ends > clock.now().0);
        log.lock().unwrap().push(live);
    });
    seen
}

/// t-565 (D-565-1): a read-back that answers on its third try goes on, the
/// lock held and live through the 5s and 10s waits, and the merge recorded.
#[test]
fn a_merge_read_back_that_answers_on_the_third_try_records_the_merge() {
    let (world, _) = file_world("merge-readback-third");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.github.time_out_next_merge(PrState::Merged, 2);
    let seen = lock_at_reads(&world, &repo, ticket);
    let start = world.clock.now();

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let record = world.record(ticket);
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    assert_eq!(world.github.squashes().len(), 1);
    assert!(world.clock.now().0 - start.0 >= 15_000);
    let seen = seen.lock().unwrap().clone();
    assert!(seen.ends_with(&[true, true, true]), "{seen:?}");
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
}

/// t-565 (D-565-1): a read-back that never answers keeps the lock, renewed,
/// for 10 minutes, then parks `job_failed` at the merge step and only then
/// lets it go. The ticket's next pass reads the PR before anything else and
/// makes no merge call until GitHub answers; then it records the merge.
#[test]
fn a_merge_read_back_that_never_answers_parks_and_then_reads_first() {
    let (world, _) = file_world("merge-readback-never");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.github.time_out_next_merge(PrState::Merged, u32::MAX);
    let seen = lock_at_reads(&world, &repo, ticket);
    let start = world.clock.now();

    let outcome = drive_with(&world, &merge_checked(&world), ticket);

    let Outcome::Park(report) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::Merge, ParkReason::JobFailed)
    );
    assert!(
        report.seen.contains("merge state unknown"),
        "{}",
        report.seen
    );
    assert!(world.clock.now().0 - start.0 >= 600_000);
    // Reads at 0s, 5s, 15s, 35s and nine 60s on: 13, all locked; none at 600s.
    let at_reads = seen.lock().unwrap().clone();
    assert!(
        at_reads.len() >= 13 && at_reads.ends_with(&[true; 13]),
        "{at_reads:?}"
    );
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));

    unpark(&world, ticket);
    let reads = world.github.pr_reads();
    assert!(merge_checked(&world).run(ticket).is_err());
    assert_eq!(world.github.pr_reads(), reads + 1);
    assert_eq!(world.github.squashes().len(), 1);

    world.github.fail_next_reads(0);
    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
    assert_eq!(world.github.squashes().len(), 1);
}

/// t-565: log, in the database, what the ticket's record holds the moment
/// its merge lock row is deleted: `(merge.done count, parked count)`.
fn log_lock_release(world: &World, ticket: TicketId) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(world.passes.join("yard.db")).unwrap();
    db.execute_batch(&format!(
        "CREATE TABLE release_log (done INTEGER, parked INTEGER);
         CREATE TRIGGER release_seen AFTER DELETE ON merge_locks BEGIN
           INSERT INTO release_log VALUES (
             (SELECT COUNT(*) FROM events WHERE ticket_id = {id} AND name = 'merge.done'),
             (SELECT COUNT(*) FROM events WHERE ticket_id = {id} AND name = 'parked'));
         END;",
        id = ticket.0
    ))
    .unwrap();
    db
}

/// t-565: a second ticket asks for the repo's merge lock before every PR
/// read; each answer (who holds it) is logged.
fn second_asks_at_reads(
    world: &World,
    repo: &str,
    second: TicketId,
) -> Arc<Mutex<Vec<Option<TicketId>>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let store = Store::open(&world.passes.join("yard.db"), world.clock.clone()).unwrap();
    let (repo, log) = (repo.to_string(), seen.clone());
    world.github.on_read(move || {
        // Reads before the merge step find the lock free: not asked then.
        if store.merge_lock_holder(&repo).unwrap().is_none() {
            return;
        }
        let held = store
            .take_merge_lock(&repo, second, "lane-b", MERGE_LOCK)
            .unwrap();
        log.lock().unwrap().push(held);
    });
    seen
}

/// t-565: the lock is let go only after the merge is recorded, and a second
/// ticket asking at each read finds it held by the first, never free.
#[test]
fn a_second_ticket_cannot_merge_before_a_timed_out_merge_is_recorded() {
    let (world, _) = file_world("merge-readback-second");
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, first);
    let log = log_lock_release(&world, first);
    world.github.time_out_next_merge(PrState::Merged, 2);
    let asked = second_asks_at_reads(&world, &repo, second);

    assert_eq!(
        drive_with(&world, &merge_checked(&world), first),
        Outcome::Done
    );

    let asked = asked.lock().unwrap().clone();
    assert!(
        asked.len() >= 3 && asked.iter().all(|by| *by == Some(first)),
        "{asked:?}"
    );
    let (done, parked): (i64, i64) = log
        .query_row("SELECT done, parked FROM release_log", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((done, parked), (1, 0));
}

/// t-565: with no answer for the bound, the park is recorded before the lock
/// is released, and the second ticket was held off through the whole wait.
#[test]
fn an_unknown_merge_outcome_is_parked_before_the_lock_is_released() {
    let (world, _) = file_world("merge-readback-second-never");
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, first);
    let log = log_lock_release(&world, first);
    world.github.time_out_next_merge(PrState::Merged, u32::MAX);
    let asked = second_asks_at_reads(&world, &repo, second);

    let outcome = drive_with(&world, &merge_checked(&world), first);
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");

    let asked = asked.lock().unwrap().clone();
    assert!(
        asked.len() >= 13 && asked.iter().all(|by| *by == Some(first)),
        "{asked:?}"
    );
    let (done, parked): (i64, i64) = log
        .query_row("SELECT done, parked FROM release_log", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((done, parked), (0, 1));
}

/// t-565 (D-565-2): the ten minutes are wall time from the first read, reads
/// included. Each read takes 30s on the clock; each is given what is left,
/// the last is cut to it, and the park is made by the bound.
#[test]
fn slow_read_backs_are_cut_to_the_time_left_and_park_by_ten_minutes() {
    let (world, _) = file_world("merge-readback-slow");
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.time_out_next_merge(PrState::Merged, u32::MAX);
    world
        .github
        .reads_take(world.clock.clone(), Duration::from_secs(30));
    let starts = Arc::new(Mutex::new(Vec::new()));
    let (at, clock) = (starts.clone(), world.clock.clone());
    let reader = Store::open(&world.passes.join("yard.db"), world.clock.clone()).unwrap();
    let repo = repo_of(&world, ticket);
    world.github.on_read(move || {
        if reader.merge_lock_holder(&repo).unwrap().is_some() {
            at.lock().unwrap().push(clock.now().0);
        }
    });

    let outcome = drive_with(&world, &merge_checked(&world), ticket);

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let began = starts.lock().unwrap()[0];
    let took = world.clock.now().0 - began;
    assert!(took <= 600_000, "parked after {took}ms");
    let limits = world.github.read_limits();
    assert!(limits.iter().all(|left| *left <= Duration::from_secs(600)));
    assert!(
        limits.last().unwrap() < &Duration::from_secs(30),
        "{limits:?}"
    );
}

/// t-565 (D-565-2): a park that cannot be written is tried again, and when
/// it still fails the pass errors with the merge lock still held: it stays
/// held, renewed, past its lease, so a second ticket cannot take it.
#[test]
fn an_unrecorded_unknown_merge_outcome_does_not_release_the_lock() {
    let (world, _) = file_world("merge-readback-park-fails");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.github.time_out_next_merge(PrState::Merged, u32::MAX);
    let db = rusqlite::Connection::open(world.passes.join("yard.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_park BEFORE INSERT ON events WHEN NEW.name = 'parked'
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();

    assert!(merge_checked(&world).run(ticket).is_err());
    assert!(!world.record(ticket).contains(&"parked".to_string()));

    // Hours past the lease, the lock is still the first ticket's.
    world.clock.advance(Duration::from_secs(3 * 3600));
    assert_eq!(
        world
            .store
            .take_merge_lock(&repo, second, "lane-b", MERGE_LOCK)
            .unwrap(),
        Some(ticket)
    );
}

/// t-565: a merge call that errors with the PR still open releases the lock
/// and fails the pass as before; the next pass merges. One closed meanwhile
/// parks `pr_closed`, the lock released (D-565-1).
#[test]
fn a_merge_read_back_that_finds_the_pr_open_or_closed_lets_the_lock_go() {
    let (world, _) = file_world("merge-readback-open");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.github.time_out_next_merge(PrState::Open, 0);
    assert!(merge_checked(&world).run(ticket).is_err());
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let (world, _) = file_world("merge-readback-closed");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.github.time_out_next_merge(PrState::Closed, 0);
    let outcome = drive_with(&world, &merge_checked(&world), ticket);
    let Outcome::Park(report) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::Merge, ParkReason::PrClosed)
    );
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
}

/// pipeline.md section 4: a configured job node's `models` list reaches the
/// pick, and its `session = "fresh"` governs the session, though the
/// default pipeline's build node says otherwise.
#[test]
fn a_configured_job_node_s_models_and_session_govern_its_pick() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-medium", "a")]);
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace(
            "brief = \"build\"\ndone = \"format\"",
            "brief = \"build\"\nmodels = \"diagnose\"\nsession = \"fresh\"\ndone = \"format\"",
        );
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };
    assert_eq!(drive_on(&world, ticket, pipelines, &|_| {}), Outcome::Done);
    assert!(
        world
            .jobs
            .pick_models()
            .contains(&(JobKind::Build, Some(JobKind::Diagnose))),
        "{:?}",
        world.jobs.pick_models()
    );
    let picked = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "job.model_picked")
        .unwrap();
    assert_eq!(picked.payload["session"], "fresh");
}

/// A job node named other than its brief, with `session = "continue"`, runs
/// in the lane's session (the first is new, not fresh); and a `command`
/// node's job is given no head, so the runner keeps it in the lane's
/// worktree, the tree whose change the conductor reads.
#[test]
fn a_renamed_continue_node_keeps_its_session_and_a_command_runs_in_the_lane() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-medium", "a")]);
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace("[pipeline.fmt.build]", "[pipeline.fmt.implement]")
        .replace(
            "brief = \"build\"\ndone",
            "brief = \"build\"\nsession = \"continue\"\ndone",
        );
    let text = text.replace("done = \"build\"", "done = \"implement\"");
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };
    assert_eq!(drive_on(&world, ticket, pipelines, &|_| {}), Outcome::Done);
    let picked = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "job.model_picked")
        .unwrap();
    assert_eq!(picked.payload["session"], "new");
    let commands: Vec<_> = jobs_of(&world, JobKind::Check)
        .into_iter()
        .filter(|spec| spec.command.is_some())
        .collect();
    assert!(!commands.is_empty());
    assert!(commands.iter().all(|spec| spec.head.is_none()));
}

/// t-711: the check of a head made by a merge of main at the CI wait fails
/// and parks; an unpark with a ruling and no `--recheck` starts a fix job
/// carrying the ruling, and the check runs only after it.
#[test]
fn a_ruling_on_a_failed_check_after_the_ci_wait_merged_main_starts_a_fix_with_the_ruling() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    conflict_on(&world, "c1");
    world.clock.advance(Duration::from_secs(60 * 60));
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    // The merged tree's check fails on a test the base passes.
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(
        world
            .record(ticket)
            .contains(&"wait_ci.merged_main".to_string())
    );

    let before = world.jobs.started().len();
    unpark_ruling(&world, ticket, "raise that entry");
    world.run(ticket);

    // The first job after the unpark is the fix; a check follows it.
    let after: Vec<JobKind> = world.jobs.started()[before..]
        .iter()
        .map(|spec| spec.kind)
        .collect();
    assert_eq!(after.first(), Some(&JobKind::Fix), "{after:?}");
    assert!(after[1..].contains(&JobKind::Check), "{after:?}");
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1, "{:?}", world.record(ticket));
    assert!(
        fixes[0].brief.contains("raise that entry"),
        "{}",
        fixes[0].brief
    );
}
