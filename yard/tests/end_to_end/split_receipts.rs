//! The receipt of a split check (`docs/design/repos.md`, "A split check"):
//! written when `check_test` passes, keyed by both commands, and not left by
//! a check whose build passed and whose test failed.

use super::*;
use yard::ports::job_runner::CheckSplit;

fn split(build: &str, test: &str) -> CheckSplit {
    CheckSplit {
        build: build.to_string(),
        test: test.to_string(),
    }
}

/// The key the receipt of a check of `split` has: its line as the check
/// command, then the environment, the base `c0` and the head `c1`.
fn key_of(split: &CheckSplit) -> ReceiptKey {
    let command = vec![
        split.line(),
        "CI=1".to_string(),
        "base=c0".to_string(),
        "head=c1".to_string(),
    ];
    ReceiptKey {
        repo: REPO.to_string(),
        tree: "tree-c1".to_string(),
        command_hash: command_hash(&command),
        tools: String::new(),
        host: "test-host".to_string(),
    }
}

/// Drive `ticket` with `split` as the runner's check, receipts on.
fn drive_split(world: &World, ticket: TicketId, split: &CheckSplit) {
    world.git.track_changes();
    world
        .jobs
        .use_check_command(Some(&[split.line().as_str(), "CI=1"]));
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
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    drive_with(world, &conductor, ticket);
}

#[test]
fn a_split_check_that_passes_leaves_a_receipt_keyed_by_both_commands() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let split = split("cargo nextest archive", "cargo nextest run");
    drive_split(&world, ticket, &split);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(
        world
            .store
            .receipt(&key_of(&split), RECEIPT_DAYS)
            .unwrap()
            .is_some()
    );
    // A split with the same build and another test, or the reverse, has none.
    for other in [
        self::split("cargo nextest archive", "cargo test"),
        self::split("cargo build", "cargo nextest run"),
    ] {
        assert_eq!(
            world.store.receipt(&key_of(&other), RECEIPT_DAYS).unwrap(),
            None
        );
    }
}

#[test]
fn a_split_check_whose_test_fails_after_a_passing_build_leaves_no_receipt() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let split = split("cargo nextest archive", "cargo nextest run");
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    drive_split(&world, ticket, &split);
    assert_eq!(
        world.store.receipt(&key_of(&split), RECEIPT_DAYS).unwrap(),
        None
    );
}
