//! One ticket through the conductor, in process: the in-memory store and the
//! fakes for GitHub, git and the job runner. No network, no child process.

use std::sync::Arc;
use std::time::Duration;

use yard::conductor::{
    Conductor, ConductorError, Config, Event, Outcome, ParkReason, Report, Step, Wait,
};
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::git::{Git, MergeMain, Worktree};
use yard::ports::github::fake::FakeGitHub;
use yard::ports::github::{CheckState, GitHub, OpenPr, PrState, PrWait, ReviewStatus};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobKind, JobOutput, JobState};
use yard::store::{NewTicket, Store, StoreError, TicketKind, TicketState};
use yard::types::{CommitSha, FindingId, JobId, PrNumber, TicketId, Timestamp};

const REPO: &str = "example/widgets";

struct World {
    store: Store,
    github: FakeGitHub,
    jobs: FakeJobRunner,
    git: FakeGit,
}

impl World {
    fn new() -> World {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        World {
            store: Store::in_memory(clock).unwrap(),
            github: FakeGitHub::new(),
            jobs: FakeJobRunner::new(),
            git: FakeGit::new(),
        }
    }

    fn conductor(&self, holder: &str) -> Conductor<'_> {
        Conductor {
            store: &self.store,
            github: &self.github,
            jobs: &self.jobs,
            git: &self.git,
            config: Config {
                holder: holder.to_string(),
                host: "test-host".to_string(),
                lease: Duration::from_secs(600),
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
        };
        self.store.new_ticket(&new).unwrap().id
    }

    /// The names in the ticket's record, oldest first.
    fn record(&self, ticket: TicketId) -> Vec<String> {
        let events = self.store.events(ticket).unwrap();
        events.into_iter().map(|event| event.name).collect()
    }

    fn job_kinds(&self) -> Vec<JobKind> {
        self.jobs.started().iter().map(|spec| spec.kind).collect()
    }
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
fn a_ticket_runs_from_claim_to_after_merge_with_each_step_in_the_record_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let dependant = world.ticket(TicketKind::Task, &[ticket]);

    assert_eq!(world.run(ticket), done());

    let record = [
        "claim.done",
        "build.done",
        "check.done",
        "push.done",
        "open_pr.done",
        "wait_ci.done",
        "review.done",
        "merge.done",
        "after_merge.done",
    ];
    assert_eq!(world.record(ticket), record);
    assert_eq!(
        world.job_kinds(),
        [JobKind::Build, JobKind::Check, JobKind::Review]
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
    assert_eq!(world.jobs.started().len(), 3);
}

#[test]
fn a_review_finding_is_fixed_and_verified_before_the_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "The widget drops its fourth item without an error.";
    let review = JobOutput::Review {
        findings: vec![finding.to_string()],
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
            "build.done",
            "check.done",
            "push.done",
            "open_pr.done",
            "wait_ci.done",
            "review.done",
            "fix.done",
            "check.done",
            "push.done",
            "wait_ci.done",
            "verify.done",
            "merge.done",
            "after_merge.done",
        ]
    );

    // The fix and the verify were each given the finding, and the verify
    // closed it.
    let started = world.jobs.started();
    for kind in [JobKind::Fix, JobKind::Verify] {
        let spec = started.iter().find(|spec| spec.kind == kind).unwrap();
        assert_eq!(spec.findings.len(), 1, "{kind}");
        assert_eq!(spec.findings[0].body, finding, "{kind}");
    }
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());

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

#[test]
fn a_pr_read_with_a_stale_head_or_no_checks_is_a_wait() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    // The record says c1 was pushed and a PR is open. GitHub still shows c0.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let pr = world.github.open_pr(&open_pr(&worktree, "c0")).unwrap();
    let job = JobId(1);
    let commit = sha("c1");
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree,
        },
        Event::Built {
            job,
            commit: commit.clone(),
        },
        Event::Checked {
            job,
            commit: commit.clone(),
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
    assert_eq!(world.run(ticket).outcome, waits(Wait::Pr(PrWait::NoChecks)));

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
            "merge.done",
            "after_merge.done"
        ]
    );
}

fn open_pr(worktree: &Worktree, head: &str) -> OpenPr {
    OpenPr {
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
    assert_eq!(report.seen, "the check job failed");
    assert_eq!(report.logs, ["logs/job-2.log"]);

    // The report is the last thing in the record.
    let last = world.store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.name, "parked");
    assert_eq!(last.payload["step"], "check");
    assert_eq!(last.payload["reason"], "job_failed");
    assert_eq!(last.payload["logs"][0], "logs/job-2.log");

    // A park is a record, not a state: the next pass reruns the check.
    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(
        record[..4],
        ["claim.done", "build.done", "parked", "check.done"]
    );
    assert_eq!(record.last().unwrap(), "after_merge.done");
}

#[test]
fn a_bug_is_diagnosed_first_and_the_build_is_told_where_the_report_is() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.record(ticket)[..3],
        ["claim.done", "diagnose.done", "build.done"]
    );
    let started = world.jobs.started();
    assert_eq!(started[0].kind, JobKind::Diagnose);
    assert_eq!(started[1].kind, JobKind::Build);
    assert!(
        started[1]
            .brief
            .starts_with("Add the widget\n\nIt should hold three items.")
    );
    assert!(
        started[1]
            .brief
            .ends_with("Diagnosis report: logs/job-1.log")
    );
}

#[test]
fn a_conflict_with_main_parks_the_ticket_before_any_job_starts() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_merge_main(MergeMain::Conflict {
        paths: vec!["src/widget.rs".to_string()],
    });

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Claim);
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert_eq!(report.seen, "merging main conflicts in src/widget.rs");
    assert_eq!(world.record(ticket), ["parked"]);
    assert_eq!(world.jobs.started(), Vec::new());
}

#[test]
fn rounds_alert_from_round_4_and_round_6_waits_for_an_acknowledgement() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        findings: vec!["The widget drops its fourth item.".to_string()],
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // Five verifies in a row leave the finding open.
    for _ in 0..5 {
        let open = vec![FindingId(1)];
        let still_open = JobOutput::Verify { open };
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
