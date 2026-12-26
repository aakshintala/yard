use super::*;

use super::ci_verdict::{main_at, put_run, statuses, verdict_conductor};
use yard::conductor::{HandVerdict, hand_verdicts};
use yard::ports::github::OpenPull;

// `yard/ci` on an open PR no ticket owns (`docs/design/ci-throughput.md`,
// section 1, "Which PRs get `yard/ci`"): decided as a ticket's PR is, and
// posted once its runs end. A fork's PR is never read.

/// Open PR `number` against main at `head` on `branch`, from a fork when
/// `fork`.
fn open_pull(world: &World, number: i64, head: &str, branch: &str, fork: bool) {
    world.code_host.put_open_pull(
        "main",
        OpenPull {
            number: PrNumber(number),
            head: sha(head),
            branch: branch.to_string(),
            fork,
        },
    );
}

/// One pass over the repo's hand PRs, as the dispatcher runs it.
fn pass(world: &World) -> Vec<HandVerdict> {
    let conductor = verdict_conductor(world);
    hand_verdicts(&world.store, &world.code_host, &conductor.settings(), REPO).unwrap()
}

#[test]
fn a_hand_pr_whose_ci_passes_gets_success_once() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    open_pull(&world, 40, "h1", "docs/order", false);
    put_run(&world, "h1", 1, "pull_request", &[]);

    let posted = pass(&world);
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert_eq!(posted[0].description, "passed");
    assert_eq!(
        statuses(&world),
        [("h1".to_string(), "success".to_string())]
    );
    // The same runs on the same head: nothing read or posted again.
    let reads = world.code_host.artifact_reads();
    assert!(pass(&world).is_empty());
    assert_eq!(world.code_host.artifact_reads(), reads);
    assert_eq!(statuses(&world).len(), 1);
}

#[test]
fn a_hand_pr_failing_a_test_main_does_not_gets_a_failure_naming_it() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    open_pull(&world, 41, "h2", "workflow-by-hand", false);
    put_run(
        &world,
        "h2",
        2,
        "pull_request",
        &["widget::flaky_clock", "widget::holds_four"],
    );

    let posted = pass(&world);
    assert_eq!(
        statuses(&world),
        [("h2".to_string(), "failure".to_string())]
    );
    assert!(
        posted[0].description.contains("widget::holds_four")
            && !posted[0].description.contains("flaky_clock"),
        "{posted:?}"
    );
}

#[test]
fn a_fork_pr_gets_no_status_and_none_of_its_artifacts_is_read() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    open_pull(&world, 42, "f1", "main", true);
    put_run(&world, "f1", 3, "pull_request", &["widget::holds_four"]);

    assert!(pass(&world).is_empty());
    assert!(statuses(&world).is_empty());
    assert_eq!(world.code_host.artifact_reads(), 0);
}

#[test]
fn a_hand_pr_whose_ci_never_ran_gets_no_status_and_no_error() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    open_pull(&world, 43, "n1", "docs/no-ci", false);

    for _ in 0..3 {
        assert!(pass(&world).is_empty());
    }
    assert!(statuses(&world).is_empty());
    assert_eq!(world.code_host.artifact_reads(), 0);
}

#[test]
fn a_ticket_s_pr_is_left_to_its_ticket_s_pass() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    open_pull(&world, 44, "t1", &format!("yard/{ticket}"), false);
    put_run(&world, "t1", 4, "pull_request", &[]);

    assert!(pass(&world).is_empty());
    assert!(statuses(&world).is_empty());
}
