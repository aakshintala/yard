//! `GET /api/reports` through a socket (console-api.md, "Reports"). The days
//! here are read in the process's time zone, so every record is at noon UTC,
//! the same date in any zone within 12 hours of it; the zone's midnights are
//! `tests/reports_zone.rs`.

use serde_json::{Value, json};

use super::tickets::{at, json_of, rebuilt};
use super::*;
use crate::ports::job_runner::{JobKind, JobState, Usage};
use crate::store::{Cause, NewTicket, TicketKind};
use crate::types::TicketId;

const DAY: i64 = 24 * 60 * 60 * 1000;

/// Noon UTC on December `day`, 2026.
fn noon(day: i64) -> i64 {
    // 2026-12-24 is day 20811 since 1970-01-01.
    (20_811 - 24 + day) * DAY + DAY / 2
}

fn filed(world: &World, title: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: "example/repo".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: crate::types::Tier::Normal,
    };
    world.store.new_ticket_by(Some("owner"), &new).unwrap().id
}

fn record(world: &World, id: TicketId, name: &str, payload: Value) {
    world.store.append_event(id, name, &payload).unwrap();
}

/// A job of `kind` on `id` that ends now, having recorded `cost`.
fn ended(world: &World, id: TicketId, kind: JobKind, cost: Option<f64>) {
    let run = world.store.start_run(id, "box").unwrap();
    let job = world.store.new_job(run, id, kind).unwrap();
    let usage = Usage {
        cost_usd: cost,
        ..Usage::default()
    };
    world
        .store
        .finish_job_using(job.id, JobState::Succeeded, "", None, &usage)
        .unwrap();
}

#[test]
fn the_week_is_seven_days_of_merges_filings_parks_spend_and_findings() {
    let world = world("reports-week", Duration::from_secs(5));
    at(&world, noon(10));
    let old = filed(&world, "Filed before the week");
    at(&world, noon(18));
    let first = filed(&world, "First");
    at(&world, noon(19));
    record(&world, old, "parked", json!({"reason": "questions"}));
    record(&world, old, "unparked", json!({}));
    at(&world, noon(20));
    record(&world, first, "merge.done", json!({}));
    ended(&world, first, JobKind::Build, Some(1.5));
    super::rounds::reviewed(&world, first, &[Cause::Implementation, Cause::SpecGap]);
    at(&world, noon(22) - DAY / 2);
    let second = filed(&world, "Second");
    at(&world, noon(22));
    record(&world, second, "merge.done", json!({}));
    ended(&world, second, JobKind::Build, Some(2.25));
    ended(&world, second, JobKind::Build, None);
    // A check runs no model: it has no cost to record.
    ended(&world, second, JobKind::Check, None);
    at(&world, noon(23));
    record(&world, old, "parked", json!({"reason": "job_failed"}));
    at(&world, noon(24));

    let week = json_of(&world, "/api/reports?range=week");
    let days: Vec<&str> = week["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|day| day["day"].as_str().unwrap())
        .collect();
    let dates: Vec<String> = (18..=24).map(|day| format!("2026-12-{day}")).collect();
    assert_eq!(days, dates, "today is the seventh");
    assert_eq!(
        week["days"][3],
        json!({"day": "2026-12-21", "merged": 0, "filed": 0, "parks": {}, "spend_usd": 0.0}),
        "a day with nothing"
    );
    assert_eq!(week["jobs_without_cost"], 1);
    assert_eq!(
        week["lead_time"],
        json!({"median_hours": 12.0, "p90_hours": 48.0})
    );
    // The app's test parses this file as its `Week`.
    rebuilt("reports/served-week.json", &week);
}

#[test]
fn a_range_with_no_merge_has_every_day_and_no_lead_time() {
    let world = world("reports-empty", Duration::from_secs(5));
    at(&world, noon(24));
    for (range, days) in [("week", 7), ("30d", 30), ("90d", 90)] {
        let reply = json_of(&world, &format!("/api/reports?range={range}"));
        assert_eq!(reply["range"], range);
        assert_eq!(
            reply["days"].as_array().map(Vec::len),
            Some(days),
            "{range}"
        );
        assert_eq!(reply["days"][days - 1]["day"], "2026-12-24", "{range}");
        assert_eq!(
            reply["lead_time"],
            json!({"median_hours": null, "p90_hours": null})
        );
    }
}

#[test]
fn another_range_or_none_is_refused_and_no_repo_has_a_report() {
    let world = world("reports-bad", Duration::from_secs(5));
    for path in [
        "/api/reports",
        "/api/reports?range=",
        "/api/reports?range=year",
        "/api/reports?days=7",
    ] {
        assert_eq!(status(&owner_get(&world, path)), "400", "{path}");
    }
    assert_eq!(json_of(&world, "/api/reports/standing"), json!([]));
    let one = "/api/reports/standing?repo=example%2Fyard";
    assert_eq!(status(&owner_get(&world, one)), "404");
}
