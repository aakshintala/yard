//! A red main's fix that waits for a runner cancels other tickets' CI, and
//! each cancelled run is asked for again once the fix's jobs have started
//! (`docs/design/ci-throughput.md`, section 6).

use super::*;
use yard::ports::github::{ActiveRun, RunAttempt};

/// A run of `ticket`'s branch in progress since `started`, whose workflow
/// takes `median` seconds.
fn active(run: i64, ticket: TicketId, started: Timestamp, median: u64) -> ActiveRun {
    ActiveRun {
        run: RunAttempt { run, attempt: 1 },
        branch: format!("yard/{ticket}"),
        started_at: started,
        median_secs: Some(median),
    }
}

#[test]
fn a_fix_waiting_on_a_runner_cancels_a_run_and_it_is_requeued_once_the_fix_runs() {
    let world = World::new();
    let victim = world.ticket(TicketKind::Task, &[]);
    let nearly_done = world.ticket(TicketKind::Task, &[]);
    let fix = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    for ticket in [victim, nearly_done, fix] {
        world.run(ticket);
    }
    world.store.record_main(REPO, true).unwrap();
    world
        .store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    let now = world.clock.now();
    world.github.set_active_runs(vec![
        active(7, victim, now, 600),
        // Two thirds through its workflow: past half, never cancelled.
        active(8, nearly_done, Timestamp(now.0 - 400_000), 600),
    ]);
    // Within `fix_cancel_after_secs` of the fix's first queued sighting
    // nothing is cancelled.
    world.clock.advance(Duration::from_secs(30));
    world.run(fix);
    assert_eq!(world.github.run_acts(), Vec::new());
    world.clock.advance(Duration::from_secs(31));
    world.run(fix);
    let cancel = ("cancel", RunAttempt { run: 7, attempt: 1 });
    assert_eq!(world.github.run_acts(), vec![cancel]);
    let events = world.store.events(victim).unwrap();
    let cancelled = events
        .iter()
        .find(|event| event.name == "ci.cancelled_for_fix")
        .expect("the cancel is recorded on the victim");
    // 61 s into a 600 s workflow: the fix is spared at most the other 539 s
    // (measure 8).
    assert_eq!(cancelled.payload["for"], fix.to_string());
    assert_eq!(cancelled.payload["saved_secs"], 539);
    // One runner was needed and one run was cancelled for it.
    world.run(fix);
    assert_eq!(world.github.run_acts(), vec![cancel]);
    // The fix still waits for its runner: the victim's run is not asked for.
    world.run(victim);
    assert_eq!(world.github.run_acts(), vec![cancel]);
    // The fix's job starts; the victim's next pass asks for its run again.
    let mut running = FakeGitHub::snapshot_at(&sha("c3"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.github.set_pr(PrNumber(3), running).unwrap();
    world.run(fix);
    world.run(victim);
    let rerun = ("rerun", RunAttempt { run: 7, attempt: 1 });
    assert_eq!(world.github.run_acts(), vec![cancel, rerun]);
    assert!(world.record(victim).contains(&"ci.requeued".to_string()));
    world.run(victim);
    assert_eq!(world.github.run_acts(), vec![cancel, rerun]);
}
