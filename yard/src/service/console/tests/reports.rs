//! `GET /api/reports` through a socket (console-api.md, "Reports"). The days
//! here are read in the time zone the test process inherits, so every record is
//! placed around that zone's own noon and the same dates come out in any zone;
//! the zone's midnights are `tests/reports_zone.rs`.

use serde_json::{Value, json};

use super::tickets::{at, json_of, rebuilt};
use super::*;
use crate::ports::job_runner::{JobKind, JobState, Usage};
use crate::store::cards::local_date;
use crate::store::{Cause, NewTicket, TicketKind};
use crate::types::{TicketId, Timestamp};

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

/// Noon on December `day`, 2026, in the process's time zone: 12 hours after
/// the first quarter hour of that date. Zones are whole quarter hours from UTC,
/// at most 14 hours ahead of it and 12 behind.
fn noon(day: i64) -> i64 {
    // 2026-12-24 is day 20811 since 1970-01-01.
    let utc_midnight = (20_811 - 24 + day) * DAY;
    let date = format!("2026-12-{day}");
    let begins = (-14 * 4..=12 * 4)
        .map(|quarter| utc_midnight + quarter * HOUR / 4)
        .find(|ms| local_date(Timestamp(*ms)) == date)
        .unwrap();
    begins + 12 * HOUR
}

fn filed(world: &World, repo: &str, title: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: repo.to_string(),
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
    // Two repos, each with some of every figure: the reply counts both.
    let (one, other) = ("example/repo", "example/other");
    let world = world("reports-week", Duration::from_secs(5));
    at(&world, noon(10));
    let old = filed(&world, other, "Filed before the week");
    at(&world, noon(18));
    let first = filed(&world, one, "First");
    at(&world, noon(19));
    record(&world, first, "parked", json!({"reason": "questions"}));
    record(&world, first, "unparked", json!({}));
    at(&world, noon(20));
    record(&world, first, "merge.done", json!({}));
    ended(&world, first, JobKind::Build, Some(1.5));
    ended(&world, first, JobKind::Build, None);
    super::rounds::reviewed(&world, first, &[Cause::Implementation, Cause::SpecGap]);
    at(&world, noon(22) - 6 * HOUR);
    let second = filed(&world, other, "Second");
    at(&world, noon(22) + 6 * HOUR);
    record(&world, second, "merge.done", json!({}));
    ended(&world, second, JobKind::Build, Some(2.25));
    ended(&world, second, JobKind::Build, None);
    // A check runs no model: it has no cost to record.
    ended(&world, second, JobKind::Check, None);
    super::rounds::reviewed(&world, second, &[Cause::Implementation]);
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
    // `one`'s ticket was filed on the 18th, parked on the 19th and merged on
    // the 20th; `other`'s was filed and merged on the 22nd, and its older one
    // parked on the 23rd.
    let of = |day: usize, figure: &str| week["days"][day][figure].clone();
    assert_eq!((of(0, "filed"), of(4, "filed")), (json!(1), json!(1)));
    assert_eq!((of(2, "merged"), of(4, "merged")), (json!(1), json!(1)));
    assert_eq!(
        (of(2, "spend_usd"), of(4, "spend_usd")),
        (json!(1.5), json!(2.25))
    );
    assert_eq!(
        (of(1, "parks"), of(5, "parks")),
        (json!({"questions": 1}), json!({"job_failed": 1}))
    );
    assert_eq!(
        week["findings"],
        json!({"implementation": 2, "spec_gap": 1}),
        "an implementation finding in each repo"
    );
    assert_eq!(week["jobs_without_cost"], 2, "one in each repo");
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
