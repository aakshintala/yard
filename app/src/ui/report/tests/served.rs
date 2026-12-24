//! Reports against what `yardd` answers today: the week of
//! `reports/served-week.json`, which `yardd`'s own test holds its reply to,
//! and no standing report.

use std::collections::BTreeMap;

use super::*;
use crate::client::reports::{LeadTime, Week};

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
    let findings = BTreeMap::from([("implementation".into(), 1), ("spec_gap".into(), 1)]);
    assert_eq!(week.findings, findings);
    assert_eq!(week.jobs_without_cost, 1);
}

#[test]
fn an_empty_list_of_standing_reports_says_there_are_none_yet() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/reports/standing", "[]");
    let mut rt = list(&fake, PHONE);
    assert!(shows(&rt, "No reports yet"), "{:?}", texts(&rt));
    assert!(has(&rt, "reports-week"), "the week still opens");
    compare(&mut rt, "reports-empty-phone");
}
