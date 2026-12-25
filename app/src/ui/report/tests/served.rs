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
