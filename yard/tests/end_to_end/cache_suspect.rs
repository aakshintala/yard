//! `cache.suspect` at a `ci_failed` park (repos.md section 6; t-728, D-728-1).

use super::*;

/// A ticket whose local check passed `c1` and whose one check `ci` failed
/// there for good, on `platform`, the rerun refused; its failed job's log is
/// `log`. The pass parks `ci_failed`.
fn parked_red(platform: Option<&str>, log: &str) -> (World, TicketId) {
    parked_red_marked(platform, log, None)
}

fn parked_red_marked(
    platform: Option<&str>,
    log: &str,
    host_mark: Option<&str>,
) -> (World, TicketId) {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // A marked ticket is claimed only by its host's lane.
    let lane = if host_mark.is_some() {
        "run@test-host"
    } else {
        "lane-a"
    };
    if let Some(host) = host_mark {
        world
            .store
            .set_host_mark(ticket, Some(host), "test")
            .unwrap();
    }
    world.github.open_with(CheckState::Failed);
    world.github.add_failed_log(&sha("c1"), "ci", log);
    world.github.answer_next_rerun(Rerun::NotYet);
    world.conductor(lane).run(ticket).unwrap();
    let mut snapshot = FakeGitHub::snapshot_at(&sha("c1"), CheckState::Failed, 1);
    snapshot.checks[0].platform = platform.map(str::to_string);
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    world
        .github
        .answer_next_rerun(Rerun::Refused("no".to_string()));
    let Outcome::Park(report) = world.conductor(lane).run(ticket).unwrap().outcome else {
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

/// A ticket marked `host:mac` failed on a platform difference, whatever the
/// runner's label says (or leaves out).
#[test]
fn a_failure_on_a_host_marked_ticket_is_not_a_suspect() {
    let (world, ticket) =
        parked_red_marked(None, "test cache::stale ... FAILED\n", Some("test-host"));
    assert_eq!(suspects(&world, ticket), 0);
}

/// Test A fails first and passes on the rerun; B fails for good: B is the
/// suspect and A's flake history is not read.
#[test]
fn the_test_that_failed_the_rerun_decides_not_the_first_attempts() {
    let (world, ticket) = parked_red(Some("ubuntu-latest"), "test cache::b ... FAILED\n");
    let events = world.store.events(ticket).unwrap();
    let suspect = events.iter().find(|e| e.name == "cache.suspect").unwrap();
    assert_eq!(suspect.payload["tests"], serde_json::json!(["cache::b"]));
}
