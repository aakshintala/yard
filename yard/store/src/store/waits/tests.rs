use std::time::Duration;

use super::*;
use crate::store::testing::{store, ticket};

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A store whose first run of `yardd` has ticked.
fn running() -> (Store, std::sync::Arc<crate::values::clock::fake::FakeClock>) {
    let (store, clock) = store();
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store.yardd_ticked().unwrap();
    (store, clock)
}

#[test]
fn every_reason_has_its_own_name() {
    let names: BTreeSet<&str> = Reason::ALL.iter().map(|reason| reason.name()).collect();
    assert_eq!(names.len(), Reason::ALL.len());
}

#[test]
fn the_same_reason_writes_nothing_and_a_new_one_splits_the_row() {
    let (store, clock) = running();
    let id = ticket(&store, "one", &[]).id;
    let lane = Waiting::new(Reason::LaneCap).on("box").cause("placed");
    assert!(store.wait_set(id, &lane).unwrap());
    clock.advance(secs(5));
    // The detail is a measurement: a change in it is the same stretch.
    assert!(!store.wait_set(id, &lane.clone().detail("3 of 3")).unwrap());
    assert_eq!(store.wait_rows(id).unwrap().len(), 1);

    let job = Waiting::new(Reason::JobCap).on("box").holding(true);
    assert!(store.wait_set(id, &job).unwrap());
    clock.advance(secs(5));
    assert!(store.wait_end(id).unwrap());
    let rows = store.wait_rows(id).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].ended_at, Some(rows[1].started_at));
    assert_eq!(rows[1].reason, "job_cap");
    assert_eq!(rows[1].ended_at, Some(Timestamp(11_000)));
    assert_eq!(store.open_wait(id).unwrap(), None);
}

#[test]
fn nothing_is_written_before_the_run_ticks() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    assert!(!store.wait_set(id, &Waiting::new(Reason::Tick)).unwrap());
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    assert!(!store.wait_set(id, &Waiting::new(Reason::Tick)).unwrap());
    store.yardd_ticked().unwrap();
    assert!(store.wait_set(id, &Waiting::new(Reason::Tick)).unwrap());
}

#[test]
fn a_restart_ends_open_rows_at_the_last_sight_and_the_time_down_is_in_no_row() {
    let (store, clock) = running();
    let one = ticket(&store, "one", &[]).id;
    let two = ticket(&store, "two", &[]).id;
    store
        .wait_set(one, &Waiting::new(Reason::Ci).holding(true))
        .unwrap();
    clock.advance(secs(10));
    store.yardd_ticked().unwrap();
    // A row opened after the last tick, then a crash.
    clock.advance(secs(3));
    store.wait_set(two, &Waiting::new(Reason::Github)).unwrap();
    clock.advance(secs(100));
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();

    let one_rows = store.wait_rows(one).unwrap();
    assert_eq!(one_rows[0].ended_at, Some(Timestamp(14_000)));
    let two_rows = store.wait_rows(two).unwrap();
    assert_eq!(two_rows[0].started_at, Timestamp(14_000));
    assert_eq!(two_rows[0].ended_at, Some(Timestamp(14_000)));
    assert!(store.open_waits().unwrap().is_empty());
    // Nothing opens before the new run's first tick.
    assert!(!store.wait_set(one, &Waiting::new(Reason::Ci)).unwrap());
    clock.advance(secs(4));
    store.yardd_ticked().unwrap();
    assert!(store.wait_set(one, &Waiting::new(Reason::Ci)).unwrap());
    assert_eq!(
        store.open_wait(one).unwrap().unwrap().since,
        Timestamp(118_000)
    );
}

/// The row of a ticket waiting on GitHub's checks without a lane is the only
/// record of that, so a restart opens it again, from the first tick on. One
/// on another reason, or holding its lane, only ends.
#[test]
fn a_restart_opens_again_the_row_of_a_ticket_on_checks_without_a_lane() {
    let (store, clock) = running();
    let rows = [
        Waiting::new(Reason::CiQueued).on("box").holding(false),
        Waiting::new(Reason::Ci).on("box").holding(true),
        Waiting::new(Reason::LaneCap).on("box").holding(false),
    ];
    let ids = rows.map(|row| {
        let id = ticket(&store, "one", &[]).id;
        store.wait_set(id, &row).unwrap();
        id
    });
    clock.advance(secs(10));
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    // A second restart before any tick keeps it too.
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    let open = store.open_wait(ids[0]).unwrap().unwrap();
    assert_eq!(
        (open.reason.as_str(), open.holds_lane),
        ("ci_queued", false)
    );
    assert_eq!(open.host.as_deref(), Some("box"));
    assert_eq!(store.open_wait(ids[1]).unwrap(), None);
    assert_eq!(store.open_wait(ids[2]).unwrap(), None);
    clock.advance(secs(5));
    // No run has recorded the time since the restart: it is not held time.
    let report = store.held_report(Timestamp(0)).unwrap();
    let queued = |held: &HeldStat| held.reason == "ci_queued";
    assert!(!report.held.iter().any(queued), "{:?}", report.held);
    // The 10s yardd was down and the 5s since.
    assert_eq!(report.unseen_secs, 15);
    store.yardd_ticked().unwrap();
    let open = store.open_wait(ids[0]).unwrap().unwrap();
    assert_eq!(open.since, store.now());
}

#[test]
fn a_row_ends_no_earlier_than_it_started() {
    let (store, clock) = running();
    let id = ticket(&store, "one", &[]).id;
    clock.advance(secs(10));
    // Written without a sight of the run, as a row from before this rule.
    store
        .conn
        .execute(
            "INSERT INTO ticket_waits (ticket, reason, holds_lane, started_at) VALUES (?1, 'ci', 0, ?2)",
            params![id.0, store.now().0],
        )
        .unwrap();
    clock.advance(secs(10));
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    let rows = store.wait_rows(id).unwrap();
    assert_eq!(rows[0].ended_at, Some(rows[0].started_at));
}

#[test]
fn a_crash_between_ending_rows_and_writing_the_run_leaves_neither_done() {
    let (store, clock) = running();
    let id = ticket(&store, "one", &[]).id;
    store.wait_set(id, &Waiting::new(Reason::Ci)).unwrap();
    clock.advance(secs(10));
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER crash BEFORE INSERT ON yardd_runs
             BEGIN SELECT RAISE(ABORT, 'crash'); END;",
        )
        .unwrap();
    assert!(store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").is_err());
    assert!(store.open_wait(id).unwrap().is_some());
    let runs: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM yardd_runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(runs, 1);
}

#[test]
fn unseen_counts_the_first_start_to_its_tick_and_dead_runs_once_but_not_the_live_runs_tail() {
    let (store, clock) = store();
    let start = store.now();
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    clock.advance(secs(5));
    store.yardd_ticked().unwrap();
    clock.advance(secs(20));
    store.yardd_ticked().unwrap();
    // Down 30s, then two runs that never ticked, 10s each, then one that
    // ticks 5s after its start.
    clock.advance(secs(30));
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    clock.advance(secs(10));
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    clock.advance(secs(10));
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    clock.advance(secs(5));
    store.yardd_ticked().unwrap();
    // The live run's tail since its last tick is recorded.
    clock.advance(secs(40));

    let report = store.held_report(start).unwrap();
    assert_eq!(report.held_from, start);
    assert_eq!(report.unseen_secs, 5 + 30 + 10 + 10 + 5);
    // A window inside the live run sees nothing unrecorded.
    let late = Timestamp(store.now().0 - 30_000);
    assert_eq!(store.held_report(late).unwrap().unseen_secs, 0);
}

#[test]
fn rows_opened_between_the_last_tick_and_a_crash_lie_in_recorded_time() {
    let (store, clock) = running();
    let start = store.now();
    let one = ticket(&store, "one", &[]).id;
    let two = ticket(&store, "two", &[]).id;
    clock.advance(secs(10));
    store.yardd_ticked().unwrap();
    clock.advance(secs(5));
    store.wait_set(one, &Waiting::new(Reason::Ci)).unwrap();
    store.wait_set(two, &Waiting::new(Reason::Ci)).unwrap();
    clock.advance(secs(5));
    store.wait_end(two).unwrap();
    clock.advance(secs(50));
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    clock.advance(secs(1));
    store.yardd_ticked().unwrap();

    let report = store.held_report(start).unwrap();
    let ci = &report.held[0];
    // one: 15s to 20s; two: 15s to 20s. Unseen: 20s to 71s.
    assert_eq!((ci.total_secs, ci.tickets), (10, 2));
    assert_eq!(report.unseen_secs, 51);
    assert_eq!(ci.total_secs + report.unseen_secs, 61);
}

#[test]
fn held_clips_rows_to_the_window_and_counts_an_open_row_to_now() {
    let (store, clock) = running();
    let one = ticket(&store, "one", &[]).id;
    let two = ticket(&store, "two", &[]).id;
    let three = ticket(&store, "three", &[]).id;
    let lane = Waiting::new(Reason::JobCap).on("box").holding(true);
    store.wait_set(one, &lane).unwrap();
    clock.advance(secs(100));
    let since = store.now();
    clock.advance(secs(20));
    store.wait_end(one).unwrap();
    store.wait_set(two, &lane).unwrap();
    store
        .wait_set(three, &Waiting::new(Reason::JobCap).on("box"))
        .unwrap();
    clock.advance(secs(60));
    store.wait_end(three).unwrap();
    clock.advance(secs(40));

    let report = store.held_report(since).unwrap();
    assert_eq!(report.held.len(), 1);
    let job = &report.held[0];
    assert_eq!(job.reason, "job_cap");
    assert_eq!(job.host.as_deref(), Some("box"));
    assert_eq!(job.tickets, 3);
    // one: 20s inside the window; two: 100s open to now; three: 60s.
    assert_eq!(job.total_secs, 180);
    assert_eq!(job.lane_secs, 120);
    assert_eq!((job.median_secs, job.p90_secs), (60, 100));
    // one ends as two and three start: two at once at most.
    assert_eq!(job.peak_tickets, 2);
}

#[test]
fn held_puts_the_largest_total_first() {
    let (store, clock) = running();
    let since = store.now();
    let one = ticket(&store, "one", &[]).id;
    let two = ticket(&store, "two", &[]).id;
    store.wait_set(one, &Waiting::new(Reason::Ci)).unwrap();
    clock.advance(secs(10));
    store.wait_set(two, &Waiting::new(Reason::Github)).unwrap();
    clock.advance(secs(30));
    let reasons: Vec<String> = store
        .held_report(since)
        .unwrap()
        .held
        .into_iter()
        .map(|stat| stat.reason)
        .collect();
    assert_eq!(reasons, ["ci", "github"]);
}

#[test]
fn held_from_is_the_cut_for_a_window_longer_than_what_is_kept_and_never_moves_back() {
    let day = 86_400;
    let (store, clock) = running();
    let first = store.now();
    let id = ticket(&store, "one", &[]).id;
    clock.advance(secs(100 * day));
    // An open row older than what is kept stays and does not move the cut.
    store.wait_set(id, &Waiting::new(Reason::Ci)).unwrap();
    let now = store.now().0;
    let window = Timestamp(now - 90_000 * day as i64);
    assert_eq!(store.held_report(window).unwrap().held_from, window);
    assert_eq!(store.held_report(Timestamp(0)).unwrap().held_from, first);

    // Kept for 30 days: the cut is 30 days ago, table empty of closed rows.
    let thirty = Timestamp(now - 30_000 * day as i64);
    assert_eq!(store.prune_waits(thirty).unwrap(), 0);
    assert_eq!(store.held_report(window).unwrap().held_from, thirty);
    // Raised again to 90: the cut stays.
    store.prune_waits(window).unwrap();
    assert_eq!(store.held_report(window).unwrap().held_from, thirty);
    assert!(store.open_wait(id).unwrap().is_some());
}

#[test]
fn the_daily_delete_takes_closed_rows_older_than_the_cut_only() {
    let (store, clock) = running();
    let one = ticket(&store, "one", &[]).id;
    let two = ticket(&store, "two", &[]).id;
    store.wait_set(one, &Waiting::new(Reason::Ci)).unwrap();
    store.wait_set(two, &Waiting::new(Reason::Ci)).unwrap();
    clock.advance(secs(10));
    store.wait_end(one).unwrap();
    clock.advance(secs(10));
    assert_eq!(store.prune_waits(store.now()).unwrap(), 1);
    assert!(store.wait_rows(one).unwrap().is_empty());
    assert_eq!(store.wait_rows(two).unwrap().len(), 1);
}

#[test]
fn parking_holding_blocking_and_closing_end_the_open_row() {
    let (store, clock) = running();
    let parked = ticket(&store, "parked", &[]).id;
    let held = ticket(&store, "held", &[]).id;
    let blocked = ticket(&store, "blocked", &[]).id;
    let closed = ticket(&store, "closed", &[]).id;
    let blocker = ticket(&store, "blocker", &[]).id;
    for id in [parked, held, blocked, closed] {
        store.wait_set(id, &Waiting::new(Reason::Ci)).unwrap();
    }
    clock.advance(secs(5));
    store
        .append_event(
            parked,
            "parked",
            &serde_json::json!({"reason": "round_limit"}),
        )
        .unwrap();
    store.hold(held, &crate::store::Hold::Sighting).unwrap();
    store.block(blocked, blocker).unwrap();
    store.close_ticket(closed).unwrap();
    for id in [parked, held, blocked, closed] {
        assert_eq!(store.open_wait(id).unwrap(), None, "{id:?}");
        assert_eq!(
            store.wait_rows(id).unwrap()[0].ended_at,
            Some(Timestamp(6_000))
        );
    }
}

#[test]
fn a_closed_blocker_leaves_the_row() {
    let (store, _) = running();
    let id = ticket(&store, "one", &[]).id;
    let blocker = ticket(&store, "blocker", &[]).id;
    store.close_ticket(blocker).unwrap();
    store.wait_set(id, &Waiting::new(Reason::Ci)).unwrap();
    assert!(store.block(id, blocker).is_err());
    assert!(store.open_wait(id).unwrap().is_some());
}

#[test]
fn a_row_of_no_length_gives_its_place_to_the_next_reason() {
    let (store, clock) = running();
    let id = ticket(&store, "one", &[]).id;
    store.wait_set(id, &Waiting::new(Reason::LaneCap)).unwrap();
    clock.advance(secs(5));
    store
        .wait_set(id, &Waiting::new(Reason::Tick).holding(true))
        .unwrap();
    store
        .wait_set(id, &Waiting::new(Reason::JobCap).holding(true))
        .unwrap();
    let reasons: Vec<String> = store
        .wait_rows(id)
        .unwrap()
        .into_iter()
        .map(|row| row.reason)
        .collect();
    assert_eq!(reasons, ["lane_cap", "job_cap"]);
}

/// Each run records its version; `deployed` is the start of the earliest
/// run with the running version, `up_since` this run's (D-489-1).
#[test]
fn a_run_records_its_version_and_the_deploy_is_the_first_run_of_it() {
    let (store, clock) = store();
    assert_eq!(store.yardd_run_now().unwrap(), None);
    store.start_yardd_run_of("0.9.0").unwrap();
    clock.advance(secs(60));
    store.start_yardd_run_of("1.0.0").unwrap();
    let deployed = store.now();
    clock.advance(secs(60));
    store.start_yardd_run_of("1.0.0").unwrap();
    let up = store.now();
    assert_eq!(
        store.yardd_run_now().unwrap(),
        Some(YarddRun {
            version: Some("1.0.0".to_string()),
            started_at: up,
            deployed_at: deployed,
        })
    );
}

/// A run recorded before versions were kept is its own deploy.
#[test]
fn a_run_with_no_version_is_its_own_deploy() {
    let (store, clock) = store();
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store
        .conn
        .execute("UPDATE yardd_runs SET version = NULL", [])
        .unwrap();
    clock.advance(secs(60));
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store
        .conn
        .execute("UPDATE yardd_runs SET version = NULL", [])
        .unwrap();
    let run = store.yardd_run_now().unwrap().unwrap();
    assert_eq!(run.version, None);
    assert_eq!(run.deployed_at, run.started_at);
    assert_eq!(run.started_at, store.now());
}

#[test]
fn the_database_size_is_its_pages() {
    let (store, _) = store();
    assert!(store.db_bytes().unwrap() > 0);
}

/// The outage a store holds now, with its `from` and `to` in ms. A store's
/// clock starts at 1000 ms, so its first sight is then.
fn outage_ms(store: &Store) -> Option<(i64, i64)> {
    store.outage().unwrap().map(|o| (o.from.0, o.to.0))
}

const MINUTE: Duration = Duration::from_secs(60);

#[test]
fn a_gap_of_59_minutes_is_no_outage_and_61_is_a_wake_outage() {
    let (store, clock) = running();
    clock.advance(59 * MINUTE);
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), None);

    let (store, clock) = running();
    clock.advance(61 * MINUTE);
    store.yardd_ticked().unwrap();
    // From the last sight before the sleep to the first sight after it.
    assert_eq!(outage_ms(&store), Some((1_000, 61 * 60_000 + 1_000)));
    assert_eq!(
        store.outage().unwrap().unwrap().text(),
        format!(
            "Nothing ran from {} to {}.",
            crate::store::shown_at(Timestamp(1_000)),
            crate::store::shown_at(Timestamp(61 * 60_000 + 1_000))
        ),
    );
}

#[test]
fn exactly_60_minutes_is_not_an_outage() {
    let (store, clock) = running();
    clock.advance(60 * MINUTE);
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), None);
}

#[test]
fn a_wake_write_before_the_tick_still_keeps_the_gap() {
    let (store, clock) = running();
    let id = ticket(&store, "one", &[]).id;
    clock.advance(61 * MINUTE);
    // A pass writes before the wake's tick: the gap must survive that write.
    assert!(store.wait_set(id, &Waiting::new(Reason::Ci)).unwrap());
    assert_eq!(outage_ms(&store), Some((1_000, 61 * 60_000 + 1_000)));
}

#[test]
fn an_outage_is_shown_until_24_hours_after_yardd_came_back() {
    let (store, clock) = running();
    clock.advance(61 * MINUTE);
    store.yardd_ticked().unwrap();
    let back = 61 * 60_000 + 1_000;
    clock.step(Timestamp(back + 24 * 3_600_000 - 1));
    assert!(store.outage().unwrap().is_some());
    clock.step(Timestamp(back + 24 * 3_600_000));
    assert_eq!(store.outage().unwrap(), None);
}

#[test]
fn a_clock_set_back_makes_no_gap() {
    let (store, clock) = running();
    clock.advance(10 * MINUTE);
    store.yardd_ticked().unwrap();
    clock.step(Timestamp(0));
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), None);
}

#[test]
fn a_restart_after_an_hour_down_keeps_the_gap() {
    let (store, clock) = running();
    clock.advance(2 * 60 * MINUTE);
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), Some((1_000, 120 * 60_000 + 1_000)));
}

#[test]
fn a_sleep_gap_survives_a_restart() {
    let (store, clock) = running();
    clock.advance(61 * MINUTE);
    store.yardd_ticked().unwrap();
    clock.advance(MINUTE);
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), Some((1_000, 61 * 60_000 + 1_000)));
}

#[test]
fn a_short_gap_does_not_replace_a_long_one_and_a_later_long_one_does() {
    let (store, clock) = running();
    clock.advance(61 * MINUTE);
    store.yardd_ticked().unwrap();
    clock.advance(10 * MINUTE);
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), Some((1_000, 61 * 60_000 + 1_000)));
    clock.advance(120 * MINUTE);
    store.yardd_ticked().unwrap();
    assert_eq!(
        outage_ms(&store),
        Some((71 * 60_000 + 1_000, 191 * 60_000 + 1_000))
    );
}

#[test]
fn a_restart_59_minutes_after_the_last_sight_is_no_outage() {
    let (store, clock) = running();
    clock.advance(59 * MINUTE);
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), None);
}

#[test]
fn a_restart_61_minutes_after_the_last_sight_is_the_outage() {
    let (store, clock) = running();
    clock.advance(61 * MINUTE);
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), Some((1_000, 61 * 60_000 + 1_000)));
}

#[test]
fn a_restart_outage_is_shown_until_24_hours_after_yardd_came_back() {
    let (store, clock) = running();
    clock.advance(61 * MINUTE);
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store.yardd_ticked().unwrap();
    let back = 61 * 60_000 + 1_000;
    clock.step(Timestamp(back + 24 * 3_600_000 - 1));
    assert!(store.outage().unwrap().is_some());
    clock.step(Timestamp(back + 24 * 3_600_000));
    assert_eq!(store.outage().unwrap(), None);
}

#[test]
fn a_restart_with_the_clock_set_back_makes_no_gap() {
    let (store, clock) = running();
    clock.advance(10 * MINUTE);
    store.yardd_ticked().unwrap();
    clock.step(Timestamp(0));
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), None);
}

#[test]
fn a_run_that_has_not_ticked_keeps_no_gap_until_its_first_tick() {
    let (store, clock) = running();
    clock.advance(61 * MINUTE);
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    // A write before the tick ends no gap: the first tick does.
    store.seen_now().unwrap();
    assert_eq!(outage_ms(&store), None);
    // A crash before that tick leaves the next run to find the gap.
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    assert_eq!(outage_ms(&store), None);
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), Some((1_000, 61 * 60_000 + 1_000)));
}

#[test]
fn runs_that_never_ticked_do_not_hide_a_gap() {
    let (store, clock) = running();
    clock.advance(120 * MINUTE);
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    clock.advance(60 * MINUTE);
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    store.yardd_ticked().unwrap();
    // Measured from the last tick of the run that ticked, not from the
    // runs that never did.
    assert_eq!(outage_ms(&store), Some((1_000, 180 * 60_000 + 1_000)));
}

#[test]
fn a_first_run_has_no_gap_to_measure() {
    let (store, clock) = store();
    store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
    clock.advance(120 * MINUTE);
    store.yardd_ticked().unwrap();
    assert_eq!(outage_ms(&store), None);
}
