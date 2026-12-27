//! The midnights of `GET /api/reports` (console-api.md, "Reports") in the
//! owner's time zone. The zone is the process's, so the test runs in a process
//! of its own.

use crate::hermetic;
use crate::own_process;

use std::sync::Arc;
use std::time::Duration;

use yard::ports::clock::fake::FakeClock;
use yard::store::cards::set_process_zone;
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::{TicketId, Tier, Timestamp};

const HOUR: i64 = 3_600_000;
const MINUTE: i64 = 60_000;

/// The time `hour`:`minute` UTC, `days` after 2026-10-28 (day 20754 since
/// 1970-01-01).
fn utc(days: i64, hour: i64, minute: i64) -> i64 {
    ((20_754 + days) * 24 + hour) * HOUR + minute * MINUTE
}

#[test]
fn days_run_from_midnight_to_midnight_in_the_owners_zone_across_a_clock_change() {
    if !own_process::is_child(
        module_path!(),
        "days_run_from_midnight_to_midnight_in_the_owners_zone_across_a_clock_change",
        &[],
    ) {
        return;
    }
    set_process_zone(Some("America/Los_Angeles")).unwrap();
    let dir = hermetic::TempDir::new("reports", "zone");
    let clock = Arc::new(FakeClock::new(Timestamp(utc(-1, 0, 0))));
    let store = Store::open(&dir.join("yard.db"), clock.clone()).unwrap();
    let to = |ms: i64| clock.advance(Duration::from_millis((ms - store.now().0) as u64));
    let ticket = |title: &str| -> TicketId {
        let new = NewTicket {
            github_issue: None,
            repo: "example/repo".to_string(),
            title: title.to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        store.new_ticket_by(Some("owner"), &new).unwrap().id
    };
    let ids: Vec<TicketId> = (0..4).map(|n| ticket(&format!("Ticket {n}"))).collect();
    let merge = |id: TicketId| {
        store
            .append_event(id, "merge.done", &serde_json::json!({}))
            .unwrap();
    };

    // The week ending 2026-11-03 begins at midnight on 10-28, 07:00 UTC.
    to(utc(0, 6, 59));
    merge(ids[0]);
    to(utc(0, 7, 1));
    merge(ids[1]);
    // The clocks go back on 11-01, a day of 25 hours: its last minute is
    // 07:59 UTC on 11-02, and 11-02 begins at 08:00 UTC.
    to(utc(5, 7, 59));
    merge(ids[2]);
    to(utc(5, 8, 1));
    merge(ids[3]);
    to(utc(6, 20, 0));

    let figures = store.report_figures(7, None).unwrap();
    let merged: Vec<(&str, u32)> = figures
        .days
        .iter()
        .map(|day| (day.day.as_str(), day.merged))
        .collect();
    assert_eq!(
        merged,
        [
            ("2026-10-28", 1),
            ("2026-10-29", 0),
            ("2026-10-30", 0),
            ("2026-10-31", 0),
            ("2026-11-01", 1),
            ("2026-11-02", 1),
            ("2026-11-03", 0),
        ]
    );
}
