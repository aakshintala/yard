//! `cache.suspect` when CI fails for good, at a `ci_failed` park or yardd's
//! own CI fix round (repos.md section 6; t-728, D-728-1; t-847).

use super::*;

/// A ticket whose local check passed `c1` and whose one check `ci` failed
/// there for good, on `platform`, the rerun refused; its failed job's log is
/// `log`. The pass sends yardd's own CI fix round (t-847).
fn parked_red(platform: Option<&str>, log: &str) -> (World, TicketId) {
    parked_red_marked(platform, log, None)
}

fn parked_red_marked(
    platform: Option<&str>,
    log: &str,
    host_mark: Option<&str>,
) -> (World, TicketId) {
    parked_red_after(platform, log, host_mark, &|_, _| {})
}

/// [`parked_red`] with `before` run once the first pass is done, before the
/// failed check is read again.
fn parked_red_after(
    platform: Option<&str>,
    log: &str,
    host_mark: Option<&str>,
    before: &dyn Fn(&World, TicketId),
) -> (World, TicketId) {
    let world = World::new().parking_ci();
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
    world.code_host.open_with(CheckState::Failed);
    world.code_host.add_failed_log(&sha("c1"), "ci", log);
    world.code_host.answer_next_rerun(Rerun::NotYet);
    world.conductor(lane).run(ticket).unwrap();
    before(&world, ticket);
    let mut snapshot = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 1);
    snapshot.checks[0].platform = platform.map(str::to_string);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    world
        .code_host
        .answer_next_rerun(Rerun::Refused("no".to_string()));
    world.conductor(lane).run(ticket).unwrap();
    assert!(world.record(ticket).contains(&"ci_fix.sent".to_string()));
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

/// Test A failed the first attempt and passed the rerun, and has a flake
/// record; B fails the rerun for good. B is the suspect: the count follows
/// the rerun's failures, not the first attempt's.
#[test]
fn the_test_that_failed_the_rerun_decides_not_the_first_attempts() {
    let (world, ticket) = parked_red_after(
        Some("ubuntu-latest"),
        "test cache::b ... FAILED\n",
        None,
        &|world, ticket| {
            world.append(
                ticket,
                &Event::RerunRequested {
                    checks: Vec::new(),
                    commit: sha("c1"),
                    tests: vec!["cache::a".to_string()],
                    runs: Vec::new(),
                },
            );
            world
                .store
                .append_event(
                    ticket,
                    "flake.seen",
                    &serde_json::json!({"test": "cache::a", "commit": "c0", "host": "ci", "source": "ci"}),
                )
                .unwrap();
        },
    );
    let events = world.store.events(ticket).unwrap();
    let suspect = events.iter().find(|e| e.name == "cache.suspect").unwrap();
    assert_eq!(suspect.payload["tests"], serde_json::json!(["cache::b"]));
}

/// A repo with reruns off asks for no rerun; the pass is still counted.
#[test]
fn a_repo_with_reruns_off_still_counts_a_failed_test_after_a_local_pass() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Failed);
    world
        .code_host
        .add_failed_log(&sha("c1"), "ci", "test cache::stale ... FAILED\n");
    world.code_host.answer_next_rerun(Rerun::NotYet);
    world.run(ticket);
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 1),
        )
        .unwrap();
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().rerun_failed_checks = false;
    conductor.run(ticket).unwrap();
    assert!(world.record(ticket).contains(&"ci_fix.sent".to_string()));
    assert_eq!(suspects(&world, ticket), 1);
}

/// The build output a runner reports at a job's end is stored by the
/// conductor and shows in the repo and host figures of the System tab
/// (repos.md section 6, `worktree_build_gb`; D-728-3).
#[test]
fn a_job_end_that_carries_a_build_size_shows_in_the_system_figures() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.use_usage(yard::ports::job_runner::Usage {
        worktree_build_mb: Some(3072),
        ..Default::default()
    });
    assert_eq!(world.run(ticket), done());
    let figures = world
        .store
        .repo_host_builds(&std::collections::BTreeMap::new())
        .unwrap();
    let pair = figures
        .iter()
        .find_map(|entry| entry.worktree_build_mb)
        .expect("a measured build size");
    assert_eq!((pair.mid, pair.high), (3072, 3072));
}
