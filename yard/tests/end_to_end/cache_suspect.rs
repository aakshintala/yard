//! `cache.suspect` at a `ci_failed` park (repos.md section 6; t-728, D-728-1).

use super::*;

/// A ticket whose local check passed `c1` and whose one check `ci` failed
/// there for good, on `platform`, the rerun refused; its failed job's log is
/// `log`. The pass parks `ci_failed`.
fn parked_red(platform: Option<&str>, log: &str) -> (World, TicketId) {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Failed);
    world.github.add_failed_log(&sha("c1"), "ci", log);
    world.github.answer_next_rerun(Rerun::NotYet);
    world.run(ticket);
    let mut snapshot = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Failed, 1);
    snapshot.checks[0].platform = platform.map(str::to_string);
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    world
        .github
        .answer_next_rerun(Rerun::Refused("no".to_string()));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    (world, ticket)
}

fn suspects(world: &World, ticket: TicketId) -> usize {
    let record = world.record(ticket);
    record
        .iter()
        .filter(|name| *name == "cache.suspect")
        .count()
}

#[test]
fn a_failed_test_after_a_local_pass_is_recorded_as_a_suspect() {
    let (world, ticket) = parked_red(Some("ubuntu-latest"), "test cache::stale ... FAILED\n");
    assert_eq!(suspects(&world, ticket), 1);
}

/// A failure on a macOS runner is a platform difference, not a cache.
#[test]
fn a_mac_only_failure_is_not_a_suspect() {
    let (world, ticket) = parked_red(Some("self-hosted/macOS"), "test cache::stale ... FAILED\n");
    assert_eq!(suspects(&world, ticket), 0);
}

/// A red check whose log names no failed test (a lint, a build) is not a
/// failed test.
#[test]
fn a_failed_check_naming_no_test_is_not_a_suspect() {
    let (world, ticket) = parked_red(Some("ubuntu-latest"), "error: could not compile\n");
    assert_eq!(suspects(&world, ticket), 0);
}
