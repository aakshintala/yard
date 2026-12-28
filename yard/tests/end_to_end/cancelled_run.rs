//! A PR run that ends `cancelled` with no newer run coming is rerun once, and
//! parks the ticket when the rerun is cancelled too
//! (`docs/design/pipeline.md`, "A cancelled run").

use super::*;
use yard::ports::github::{CommitRun, Rerun, RunAttempt};

fn cancelled_run(id: i64, attempt: u32) -> CommitRun {
    CommitRun {
        workflow: "CI".into(),
        run: RunAttempt { run: id, attempt },
        event: "pull_request".into(),
        status: "completed".into(),
        conclusion: Some("cancelled".into()),
    }
}

/// A ticket waiting on CI, its PR's check showing run 7 ended `cancelled` at
/// `attempt`.
fn show_cancelled(world: &World, head: &str, attempt: u32) {
    let run = cancelled_run(7, attempt);
    let mut snapshot = FakeCodeHost::snapshot_at(&sha(head), CheckState::Failed, attempt);
    snapshot.checks[0].run = Some(run.run);
    snapshot.checks[0].conclusion = run.conclusion.clone();
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    world.code_host.put_commit_run("c1", run);
}

fn waiting() -> (World, TicketId) {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    (world, ticket)
}

/// The rerun requests recorded for `ticket`.
fn asked(world: &World, ticket: TicketId) -> usize {
    let record = world.record(ticket);
    record.iter().filter(|n| *n == "ci.cancelled_rerun").count()
}

#[test]
fn a_cancelled_run_is_rerun_once_and_a_second_cancel_parks_naming_it() {
    let (world, ticket) = waiting();
    show_cancelled(&world, "c1", 1);
    // A refused request is asked again, and is not the one rerun.
    world
        .code_host
        .answer_next_rerun(Rerun::Refused("busy".into()));
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert_eq!(world.code_host.reruns(), Vec::new());
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert_eq!(world.code_host.reruns(), vec![sha("c1")]);
    assert_eq!(asked(&world, ticket), 1);

    show_cancelled(&world, "c1", 2);
    world.code_host.set_run_jobs(
        RunAttempt { run: 7, attempt: 2 },
        &[("build", "success"), ("slow tests", "cancelled")],
    );
    let outcome = world.run(ticket).outcome;
    let Outcome::Park(report) = outcome else {
        panic!("a second cancel parks: {outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(
        report.seen,
        "CI run 7 (CI) was cancelled again after its one rerun; jobs: slow tests"
    );
    assert_eq!(world.code_host.reruns().len(), 1);
}

#[test]
fn a_moved_head_or_a_newer_run_gets_no_rerun() {
    let (world, ticket) = waiting();
    show_cancelled(&world, "c1", 1);
    let mut newer = cancelled_run(8, 1);
    newer.status = "queued".into();
    newer.conclusion = None;
    world.code_host.put_commit_run("c1", newer);
    world.run(ticket);
    assert_eq!(world.code_host.reruns(), Vec::new());

    let (world, ticket) = waiting();
    show_cancelled(&world, "moved", 1);
    world.run(ticket);
    assert_eq!(world.code_host.reruns(), Vec::new());
    assert_eq!(asked(&world, ticket), 0);
}

#[test]
fn a_cancelled_run_is_rerun_under_the_ci_verdict() {
    let (world, ticket) = waiting();
    show_cancelled(&world, "c1", 1);
    let conductor = super::ci_verdict::verdict_conductor(&world);
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert_eq!(world.code_host.reruns(), vec![sha("c1")]);

    show_cancelled(&world, "c1", 2);
    world
        .code_host
        .set_run_jobs(RunAttempt { run: 7, attempt: 2 }, &[("slow", "cancelled")]);
    let outcome = conductor.run(ticket).unwrap().outcome;
    let Outcome::Park(report) = outcome else {
        panic!("a second cancel parks: {outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
}

#[test]
fn a_merge_hold_does_not_hold_back_the_rerun() {
    let (world, ticket) = waiting();
    world
        .store
        .set_merge_hold(ticket, true, "flywheel", Some("measure first"))
        .unwrap();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 1),
        )
        .unwrap();
    world.run(ticket);
    show_cancelled(&world, "c1", 1);
    let outcome = world.run(ticket).outcome;
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Merge,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.code_host.reruns(), vec![sha("c1")]);
}
