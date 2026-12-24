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
        json!({
            "day": "2026-12-21", "merged": 0, "filed": 0, "parks": {}, "spend_usd": 0.0,
            "spend_by_kind": {"build": 0.0, "fix": 0.0, "review": 0.0, "prepare": 0.0,
                              "roles": 0.0, "other": 0.0},
        }),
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

#[test]
fn one_repo_narrows_every_figure_and_an_unknown_one_is_refused() {
    let world = world_config("reports-repo", STANDING_REPOS);
    at(&world, noon(24));
    for (repo, cost) in [("example/widgets", 1.5), ("example/gadgets", 2.25)] {
        let id = filed(&world, repo, "One");
        record(&world, id, "parked", json!({"reason": "questions"}));
        record(&world, id, "unparked", json!({}));
        record(&world, id, "merge.done", json!({}));
        ended(&world, id, JobKind::Build, Some(cost));
        ended(&world, id, JobKind::Fix, None);
        super::rounds::reviewed(&world, id, &[Cause::SpecGap]);
    }

    let one = json_of(&world, "/api/reports?range=week&repo=example%2Fgadgets");
    let today = &one["days"][6];
    assert_eq!(
        (&today["filed"], &today["merged"], &today["parks"]),
        (&json!(1), &json!(1), &json!({"questions": 1}))
    );
    assert_eq!(today["spend_usd"], 2.25);
    assert_eq!(today["spend_by_kind"]["build"], 2.25);
    assert_eq!(one["findings"], json!({"spec_gap": 1}));
    assert_eq!(one["jobs_without_cost"], 1);
    assert_eq!(one["not_tied_usd"], 0.0);
    let all = json_of(&world, "/api/reports?range=week");
    assert_eq!(all["days"][6]["filed"], 2);
    assert_eq!(all["days"][6]["spend_usd"], 3.75);
    for repo in ["example%2Fnone", "", "%zz"] {
        let path = format!("/api/reports?range=week&repo={repo}");
        assert_eq!(status(&owner_get(&world, &path)), "400", "{path}");
    }
}

/// Widgets and gadgets have a report owner and reports; cogs has an owner and
/// no report.
const STANDING_REPOS: &str = r#"
[repos."example/widgets".report]
owner = "flywheel"
title = "Widgets"

[repos."example/gadgets"]
base_branch = "main"
role = "flywheel"
check = "true"
[repos."example/gadgets".report]
owner = "surveyor"
title = "Gadgets"

[repos."example/cogs"]
base_branch = "main"
role = "flywheel"
check = "true"
[repos."example/cogs".report]
owner = "flywheel"
title = "Cogs"
"#;

fn written(world: &World, repo: &str, by: &str, file: Value) {
    let body = crate::service::console::reports::standing::checked(&file.to_string()).unwrap();
    world.store.write_report(repo, by, &body).unwrap();
}

#[test]
fn a_standing_report_is_listed_newest_and_read_whole() {
    let world = world_config("reports-standing", STANDING_REPOS);
    let noon = 20_811 * DAY + 12 * HOUR;
    let full = json!({
        "verdict": {"state": "watch", "line": "Checks are slow."},
        "path": [
            {"name": "Measure", "note": "done"},
            {"name": "Speed up", "here": true},
        ],
        "findings": [{
            "state": "bad",
            "claim": "The check takes too long.",
            "doing": "Splitting it, t-1.",
            "figure": {"value": 26.5, "unit": "minutes", "series": [30, 28, 26.5]},
            "body": "It would change at **10** minutes.",
        }],
        "detail": [{"name": "Checks", "summary": "Every run", "body": "| run | minutes |"}],
    });
    // Only what is required.
    let least = json!({
        "verdict": {"state": "good", "line": "On track."},
        "findings": [{"state": "good", "claim": "Nothing parks."}],
    });
    let older = json!({"verdict": {"state": "bad", "line": "Older."}, "findings": []});
    at(&world, noon - HOUR);
    written(&world, "example/widgets", "flywheel", older);
    // Written by a role the setting no longer names: it stays listed under it.
    written(&world, "example/gadgets", "flywheel", least);
    at(&world, noon);
    written(&world, "example/widgets", "flywheel", full.clone());

    let list = json_of(&world, "/api/reports/standing");
    assert_eq!(
        list,
        json!([
            {"repo": "example/gadgets", "title": "Gadgets", "by": "flywheel",
             "at": noon - HOUR, "state": "good", "line": "On track."},
            {"repo": "example/widgets", "title": "Widgets", "by": "flywheel",
             "at": noon, "state": "watch", "line": "Checks are slow."},
        ])
    );
    let widgets = json_of(&world, "/api/reports/standing?repo=example%2Fwidgets");
    assert_eq!(widgets["verdict"], full["verdict"]);
    assert_eq!(widgets["findings"], full["findings"]);
    assert_eq!(widgets["detail"], full["detail"]);
    assert_eq!(
        widgets["path"],
        json!([
            {"name": "Measure", "note": "done", "here": false},
            {"name": "Speed up", "note": null, "here": true},
        ])
    );
    let gadgets = json_of(&world, "/api/reports/standing?repo=example%2Fgadgets");
    assert_eq!(
        gadgets,
        json!({
            "repo": "example/gadgets", "title": "Gadgets", "by": "flywheel",
            "at": noon - HOUR,
            "verdict": {"state": "good", "line": "On track."},
            "path": [],
            "findings": [{"state": "good", "claim": "Nothing parks.", "doing": null,
                          "figure": null, "body": ""}],
            "detail": [],
        })
    );
    // The app's test parses these files as its `Listed` and `Standing`.
    rebuilt("reports/served-standing.json", &list);
    rebuilt("reports/served-standing-full.json", &widgets);
    rebuilt("reports/served-standing-least.json", &gadgets);

    // A report owner and no report, no such repo, no repo named.
    for query in ["repo=example%2Fcogs", "repo=example%2Fnone", "repo=", "x=1"] {
        let path = format!("/api/reports/standing?{query}");
        assert_eq!(status(&owner_get(&world, &path)), "404", "{path}");
    }
}
