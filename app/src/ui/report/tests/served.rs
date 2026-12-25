//! Reports against what `yardd` answers today: the week of
//! `reports/served-week.json` and the standing reports of
//! `reports/served-standing*.json`, which `yardd`'s own tests hold its
//! replies to.

use std::collections::BTreeMap;

use super::*;
use crate::client::reports::{LeadTime, Listed, Standing, Week};

const SERVED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../yard/console/fixtures/reports/served-week.json"
));

#[test]
fn the_week_yardd_answers_is_the_apps_week() {
    let week: Week = serde_json::from_str(SERVED).unwrap();
    assert_eq!(week.range, "week");
    assert_eq!(week.days.len(), 7);
    let sum = |of: fn(&crate::client::reports::Day) -> u32| week.days.iter().map(of).sum::<u32>();
    assert_eq!((sum(|day| day.merged), sum(|day| day.filed)), (2, 2));
    assert_eq!(sum(|day| day.parks.values().sum()), 2);
    assert_eq!(week.days.iter().map(|day| day.spend_usd).sum::<f64>(), 3.75);
    assert_eq!(
        week.lead_time,
        LeadTime {
            median_hours: Some(12.0),
            p90_hours: Some(48.0)
        }
    );
    let findings = BTreeMap::from([("implementation".into(), 2), ("spec_gap".into(), 1)]);
    assert_eq!(week.findings, findings);
    assert_eq!(week.jobs_without_cost, 2);
}

#[test]
fn with_no_standing_report_the_tab_says_nothing_of_them() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/reports/standing", "[]");
    let rt = list(&fake, PHONE);
    for words in ["No reports yet", "Standing", "The week"] {
        assert!(!shows(&rt, words), "{words} in {:?}", texts(&rt));
    }
    assert!(has(&rt, "week-sentences"), "the week draws");
}

#[test]
fn repo_choice_filters_written_reports_and_keeps_range() {
    let fake = Arc::new(Fake::console());
    let source = crate::fixtures::reports::WEEK;
    let mut data: serde_json::Value = serde_json::from_str(source).unwrap();
    data["repos"] = serde_json::json!(["example/empty", "example/fiber", "example/yard"]);
    data["not_tied_usd"] = serde_json::json!(4.0);
    for day in data["days"].as_array_mut().unwrap() {
        day["spend_by_kind"] = serde_json::json!({"build": 1.0, "fix": 2.0, "review": 0.0, "prepare": 0.0, "roles": 0.0, "other": 0.0});
    }
    let answer = data.to_string();
    fake.serve("/api/reports?range=week", answer.clone());
    fake.serve("/api/reports?range=week&repo=example%2Ffiber", answer.clone());
    fake.serve("/api/reports?range=30d&repo=example%2Ffiber", answer.clone());
    fake.serve("/api/reports?range=30d&repo=example%2Fempty", answer);
    let mut rt = list(&fake, PHONE);
    assert!(has(&rt, "reports-repos"));
    assert!(shows(&rt, "Not tied to a repo"));
    crate::ui_tests::tap(&mut rt, "reports-repo-example/fiber");
    until(&mut rt, report_read);
    assert!(shows(&rt, "Fiber's health"));
    assert!(!shows(&rt, "Where yard stands"));
    range(&mut rt, "range-30d");
    assert!(fake.asked().iter().any(|p| p.contains("range=30d&repo=example%2Ffiber")));
    rt.update(|st, _| week::choose_repo(st, Some("example/empty".into())));
    until(&mut rt, report_read);
    assert!(!shows(&rt, "Standing"));
    assert!(!shows(&rt, "Fiber's health"));
    assert!(!shows(&rt, "Where yard stands"));
}

#[test]
fn breakdown_draws_for_both_choices_on_each_device_and_mode() {
    let fake = Arc::new(Fake::console());
    let mut data: serde_json::Value = serde_json::from_str(crate::fixtures::reports::WEEK).unwrap();
    data["repos"] = serde_json::json!(["example/fiber", "example/yard"]);
    data["not_tied_usd"] = serde_json::json!(12.0);
    for day in data["days"].as_array_mut().unwrap() {
        day["spend_by_kind"] = serde_json::json!({"build": 20.0, "fix": 15.0, "review": 10.0, "prepare": 5.0, "roles": 4.0, "other": 2.0});
        day["spend_usd"] = serde_json::json!(56.0);
    }
    let answer = data.to_string();
    fake.serve("/api/reports?range=week", answer.clone());
    fake.serve("/api/reports?range=week&repo=example%2Ffiber", answer);
    for (device, size) in [("phone", PHONE), ("mac", MAC)] {
        for (mode, dark) in [("light", false), ("dark", true)] {
            for (choice, one) in [("all", false), ("one", true)] {
                let mut rt = list(&fake, size);
                rt.set_system_dark(dark);
                for _ in 0..30 { rt.frame(1.0 / 60.0); }
                if one {
                    crate::ui_tests::tap(&mut rt, "reports-repo-example/fiber");
                    until(&mut rt, report_read);
                }
                show(&mut rt, "chart-spend");
                assert!(said(&rt, "chart-spend-box").contains("Build $140"));
                compare(&mut rt, &format!("reports-breakdown-{device}-{mode}-{choice}"));
            }
        }
    }
}

#[test]
fn old_answers_need_no_new_fields() {
    let week: Week = serde_json::from_str(r#"{"range":"week","days":[{"day":"2026-12-24","spend_usd":3.5}]}"#).unwrap();
    assert!(week.repos.is_empty());
    assert!(week.not_tied_usd.is_none());
    assert!(week.days[0].spend_by_kind.is_none());
    let fake = Arc::new(Fake::console());
    fake.serve("/api/reports?range=week", r#"{"range":"week","days":[{"day":"2026-12-24","spend_usd":3.5}]}"#);
    let rt = list(&fake, PHONE);
    assert!(has(&rt, "chart-spend"));
    assert!(!has(&rt, "reports-repos"));
}

#[test]
fn the_standing_reports_yardd_answers_are_the_apps() {
    // Each path is written from `fixtures/` on, as `fixture_audit` looks for it.
    macro_rules! served {
        ($path:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../yard/console/",
                $path
            ))
        };
    }
    let list: Vec<Listed> =
        serde_json::from_str(served!("fixtures/reports/served-standing.json")).unwrap();
    assert_eq!(list.len(), 2);
    let full: Standing =
        serde_json::from_str(served!("fixtures/reports/served-standing-full.json")).unwrap();
    assert!(full.path[1].here && full.findings[0].figure.is_some());
    // Written with only what is required.
    let least: Standing =
        serde_json::from_str(served!("fixtures/reports/served-standing-least.json")).unwrap();
    assert!(least.findings[0].doing.is_none() && least.path.is_empty());
}
