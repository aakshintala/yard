//! `GET /api/system`'s `quota[]` (console-api.md, "Fuel"): each
//! subscription's burn rate and runway to its reset, and nothing about fuel
//! put in front of the owner.

use super::tickets::json_of;
use super::*;
use crate::store::QuotaReading;

const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

fn reading(provider: &str, left: i64, at: i64, resets_at: Option<i64>) -> QuotaReading {
    QuotaReading {
        provider: provider.to_string(),
        status: "healthy".to_string(),
        left: Some(left),
        resets_at: resets_at.map(Timestamp),
        at: Timestamp(at),
        source: "feed".to_string(),
        service: None,
        label: None,
        period_minutes: None,
        left_hundredths: None,
    }
}

/// Feeds `readings` (provider#key, percents) 8 hours apart from
/// `start`, as the feed reader records them, leaving the clock on the last.
fn feed(world: &World, start: i64, readings: &[(&str, &[i64], Option<i64>)]) -> i64 {
    let steps = readings.iter().map(|r| r.1.len()).max().unwrap();
    let mut at = start;
    for step in 0..steps {
        at = start + step as i64 * 8 * HOUR;
        world.clock.step(Timestamp(at));
        let now: Vec<QuotaReading> = readings
            .iter()
            .filter_map(|(name, lefts, reset)| {
                lefts.get(step).map(|left| reading(name, *left, at, *reset))
            })
            .collect();
        world.store.set_feed_readings(&now).unwrap();
        world.store.record_quota_history(&now).unwrap();
    }
    at
}

fn row<'a>(quota: &'a [Value], name: &str) -> &'a Value {
    quota.iter().find(|q| q["name"] == name).unwrap()
}

/// A subscription that runs out before its reset carries when; one that
/// lasts carries what it has at reset; one with no reset carries a rate
/// alone; one with a single reading carries none of the three.
#[test]
fn api_system_gives_each_subscription_its_runway() {
    let world = world("system-fuel", Duration::from_secs(5));
    let start = 100 * DAY;
    // 16 hours span, so the rate is the drop times 24 / 16.
    let end = start + 16 * HOUR;
    let reset = end + 4 * DAY;
    let now = feed(
        &world,
        start,
        &[
            // 30 dropped: 45 a day; 30 left runs out in 2/3 of a day.
            ("codex#weekly", &[60, 45, 30], Some(reset)),
            // A reset inside the window: only the drops count, 8 → 12 a day.
            ("claude#weekly", &[10, 100, 92], Some(reset)),
            ("muse#daily", &[50, 46, 42], None),
        ],
    );
    assert_eq!(now, end);
    world
        .store
        .set_feed_readings(&[
            reading("codex#weekly", 30, end, Some(reset)),
            reading("claude#weekly", 92, end, Some(reset)),
            reading("muse#daily", 42, end, None),
            reading("fresh#weekly", 70, end, Some(reset)),
        ])
        .unwrap();
    let system = json_of(&world, "/api/system");
    let quota = system["quota"].as_array().unwrap();
    assert_eq!(quota.len(), 4, "{system}");
    assert_eq!(quota[0]["name"], "claude weekly", "by service");
    assert_eq!(quota[0]["service"], "Claude");
    assert_eq!(quota[0]["limit"], "Weekly");

    let codex = row(quota, "codex weekly");
    assert_eq!(codex["left"], 30);
    assert_eq!(codex["resets_at"], reset);
    assert_eq!(codex["rate_per_day"], 45.0);
    assert_eq!(codex["at_reset"], 30 - 45 * 4);
    let out = codex["runs_out_at"].as_i64().unwrap();
    assert!((out - (end + 2 * DAY / 3)).abs() <= 1, "{out}");
    assert!(codex["reset"].as_str().unwrap().starts_with("resets "));

    let claude = row(quota, "claude weekly");
    assert_eq!(claude["rate_per_day"], 12.0);
    assert_eq!(claude["at_reset"], 92 - 12 * 4);
    assert_eq!(claude["runs_out_at"], Value::Null);

    let muse = row(quota, "muse daily");
    assert_eq!(muse["rate_per_day"], 12.0);
    assert_eq!(muse["resets_at"], Value::Null);
    assert_eq!(muse["at_reset"], Value::Null);
    assert_eq!(muse["runs_out_at"], Value::Null);
    assert_eq!(muse["reset"], "reset not known");

    let fresh = row(quota, "fresh weekly");
    assert_eq!(fresh["resets_at"], reset);
    for field in ["rate_per_day", "at_reset", "runs_out_at"] {
        assert_eq!(fresh[field], Value::Null, "{field}");
    }
}

/// Session rows above ten percent are hidden only in the system read.
#[test]
fn system_hides_healthy_session_limits() {
    let world = world("system-session-limits", Duration::from_secs(5));
    let at = 100 * DAY;
    feed(
        &world,
        at,
        &[
            ("a#session", &[11], None),
            ("b#x:Session", &[10], None),
            ("c#weekly", &[90], None),
            ("d#monthly", &[90], None),
            ("e#other", &[90], None),
        ],
    );
    let system = json_of(&world, "/api/system");
    let quota = system["quota"].as_array().unwrap();
    let names: Vec<_> = quota.iter().map(|q| q["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["b x:Session", "c weekly", "d monthly", "e other"]);
    assert!(
        world
            .store
            .quota_readings()
            .unwrap()
            .iter()
            .any(|r| r.provider == "a#session")
    );
    assert_eq!(
        world
            .store
            .quota_history("a", "session", Timestamp(0))
            .unwrap()
            .len(),
        1
    );
}

/// A subscription running out before its reset puts nothing in Inbox: no
/// entry or alert in `GET /api/needs-you`, nothing added to `GET /api/nav`'s
/// `needs_you`.
#[test]
fn a_subscription_running_out_reaches_no_inbox() {
    let world = world("system-fuel-inbox", Duration::from_secs(5));
    let before = json_of(&world, "/api/nav")["needs_you"].clone();
    let start = 100 * DAY;
    let reset = start + 10 * DAY;
    feed(
        &world,
        start,
        &[("codex#weekly", &[40, 20, 5], Some(reset))],
    );
    let system = json_of(&world, "/api/system");
    assert!(!system["quota"][0]["runs_out_at"].is_null(), "{system}");
    let needs = json_of(&world, "/api/needs-you");
    assert_eq!(needs["topics"], json!([]), "{needs}");
    assert_eq!(needs["alerts"], json!([]), "{needs}");
    assert_eq!(json_of(&world, "/api/nav")["needs_you"], before);
}
