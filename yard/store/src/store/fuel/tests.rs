use super::*;
use crate::store::testing::store;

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

/// A reading is recorded per subscription at most every 15 minutes, a
/// provider's own (tightest) reading is not, and one over 30 days old is
/// dropped on the clock's time.
#[test]
fn readings_are_recorded_at_most_every_15_minutes_and_kept_30_days() {
    let (store, clock) = store();
    let start = 40 * DAY_MS;
    clock.step(Timestamp(start));
    let read = |at: i64, left: i64| {
        store
            .record_quota_history(&[
                reading("claude#weekly", left, at, None),
                reading("claude", left, at, None),
            ])
            .unwrap();
    };
    read(start, 90);
    // 14 minutes on: not recorded; 15 on: recorded.
    read(start + 14 * MINUTE_MS, 89);
    read(start + 15 * MINUTE_MS, 88);
    let history = |since: i64| {
        store
            .quota_history("claude", "weekly", Timestamp(since))
            .unwrap()
    };
    assert_eq!(
        history(0),
        vec![
            (Timestamp(start), 90),
            (Timestamp(start + 15 * MINUTE_MS), 88)
        ]
    );
    let providers: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM quota_history WHERE quota_key = ''",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(providers, 0);
    // 30 days and 10 minutes on, the first is dropped, the second kept.
    let later = start + KEPT_MS + 10 * MINUTE_MS;
    clock.step(Timestamp(later));
    read(later, 50);
    assert_eq!(
        history(0),
        vec![
            (Timestamp(start + 15 * MINUTE_MS), 88),
            (Timestamp(later), 50)
        ]
    );
}

/// The burn rate sums each drop, a rise (a reset inside the window) counting
/// zero, over the hours the readings span, times 24.
#[test]
fn the_burn_rate_counts_drops_and_not_a_reset() {
    let at = |hours: i64| Timestamp(hours * HOUR_MS);
    // 10 + 10 + 0 (the reset) + 10 over 24 hours.
    let readings = [
        (at(0), 50),
        (at(6), 40),
        (at(12), 30),
        (at(13), 100),
        (at(24), 90),
    ];
    assert_eq!(burn_rate(&readings), Some(30.0));
    // 12 hours, 6 points: 12 a day.
    assert_eq!(burn_rate(&[(at(0), 50), (at(12), 44)]), Some(12.0));
    // Too few readings, or no time between them: no rate.
    assert_eq!(burn_rate(&[(at(0), 50)]), None);
    assert_eq!(burn_rate(&[]), None);
}

/// Projected at reset: left minus the rate times the days to it; below
/// zero it runs out in left over the rate, in days.
#[test]
fn the_projection_says_when_it_runs_out_before_its_reset() {
    let now = Timestamp(10 * DAY_MS);
    let reset = |days: i64| Some(Timestamp(now.0 + days * DAY_MS));
    // 60 left at 10 a day, 4 days to go: 20 to spare.
    assert_eq!(project(60, 10.0, now, reset(4)), (Some(20), None));
    // 30 left at 10 a day, 5 days to go: -20 at reset, out in 3 days.
    assert_eq!(
        project(30, 10.0, now, reset(5)),
        (Some(-20), Some(Timestamp(now.0 + 3 * DAY_MS)))
    );
    // 1 left at 1.2 a day, 1 day to go: -0.2 rounds to below zero, not 0.
    let (at_reset, runs_out) = project(1, 1.2, now, reset(1));
    assert_eq!(at_reset, Some(-1));
    assert!(runs_out.is_some());
    // No reset: nothing projected.
    assert_eq!(project(30, 10.0, now, None), (None, None));
    // No burn: it lasts.
    assert_eq!(project(30, 0.0, now, reset(5)), (Some(30), None));
}

/// The read's fuel: a subscription with too few readings has no rate and
/// no projection; one with readings has both; one with no reset has a rate
/// alone.
#[test]
fn fuel_gives_each_subscription_its_rate_and_projection() {
    let (store, clock) = store();
    let now = 10 * DAY_MS;
    let reset = now + 5 * DAY_MS;
    // `codex#daily`: 40 then 30 over 12 hours, 20 a day; 30 left, 5 days to
    // go: -70 at reset, out in 1.5 days.
    for (at, left) in [(now - 12 * HOUR_MS, 40), (now, 30)] {
        clock.step(Timestamp(at));
        store
            .record_quota_history(&[
                reading("codex#daily", left, at, Some(reset)),
                reading("claude#weekly", left + 50, at, Some(reset)),
                reading("muse#month", left, at, None),
            ])
            .unwrap();
    }
    // A reading older than the window does not count toward the rate.
    store
        .conn
        .execute(
            "INSERT INTO quota_history VALUES ('codex', 'daily', ?1, 100, NULL)",
            [now - 2 * DAY_MS],
        )
        .unwrap();
    store
        .set_feed_readings(&[
            reading("codex", 30, now, Some(reset)),
            reading("codex#daily", 30, now, Some(reset)),
            reading("claude#weekly", 80, now, Some(reset)),
            reading("muse#month", 30, now, None),
            reading("fresh#weekly", 70, now, Some(reset)),
        ])
        .unwrap();
    let fuel = store.fuel().unwrap();
    let names: Vec<_> = fuel.iter().map(|f| f.provider.as_str()).collect();
    assert_eq!(names, ["claude", "codex", "fresh", "muse"]);
    assert_eq!(
        fuel[1],
        Fuel {
            provider: "codex".to_string(),
            quota_key: "daily".to_string(),
            service: "Codex".to_string(),
            limit: "Daily".to_string(),
            left: 30,
            resets_at: Some(Timestamp(reset)),
            rate_per_day: Some(20.0),
            at_reset: Some(-70),
            runs_out_at: Some(Timestamp(now + 3 * DAY_MS / 2)),
        }
    );
    assert_eq!(
        (fuel[0].at_reset, fuel[0].runs_out_at),
        (Some(-20), Some(Timestamp(now + 4 * DAY_MS)))
    );
    // No reset: a rate, nothing projected.
    assert_eq!(
        (fuel[3].rate_per_day, fuel[3].at_reset, fuel[3].runs_out_at),
        (Some(20.0), None, None)
    );
    // One reading: nothing.
    assert_eq!(
        (fuel[2].rate_per_day, fuel[2].at_reset, fuel[2].runs_out_at),
        (None, None, None)
    );
}

/// Services are ordered by name, ignoring case, and each one's limits by
/// length (session, daily, weekly, monthly, read after the key's last ":" in
/// any case), then the others by name. A reading with no name of the feed's
/// takes one made from its id or key.
#[test]
fn fuel_is_ordered_by_service_and_then_by_the_limits_length() {
    let (store, _clock) = store();
    let named = |key: &str, service: Option<&str>, label: Option<&str>| QuotaReading {
        service: service.map(str::to_string),
        label: label.map(str::to_string),
        ..reading(key, 50, 0, None)
    };
    let go = Some("opencode Go");
    store
        .set_feed_readings(&[
            named("z#model:fable", Some("Zed"), Some("Fable")),
            named("z#time:Monthly", Some("Zed"), None),
            named("z#extra_usage", Some("Zed"), None),
            named("z#WEEKLY", Some("Zed"), Some("Week")),
            named("z#plan:daily", Some("Zed"), Some("Day")),
            named("z#session", Some("Zed"), None),
            named("a#weekly", go, Some("Weekly")),
            named("my-own_ai tool#weekly", None, None),
            named("team:beta-box#weekly", None, None),
        ])
        .unwrap();
    let names: Vec<String> = store
        .fuel()
        .unwrap()
        .into_iter()
        .map(|fuel| format!("{} / {}", fuel.service, fuel.limit))
        .collect();
    assert_eq!(
        names,
        [
            "Beta Box / Weekly",
            "My Own Ai Tool / Weekly",
            "opencode Go / Weekly",
            "Zed / Session",
            "Zed / Day",
            "Zed / Week",
            "Zed / Monthly",
            "Zed / Extra Usage",
            "Zed / Fable",
        ]
    );
}

/// The reset in words, near to far, at the store's local offset.
#[test]
fn the_reset_reads_in_words() {
    // 2026-12-13 12:00 UTC is a Sunday.
    let now = crate::store::parse_stamp("2026-12-13T12:00:00Z").unwrap();
    let at = |ms: i64| Some(Timestamp(now.0 + ms));
    assert_eq!(reset_words(now, None, 0), "reset not known");
    assert_eq!(reset_words(now, at(40 * MINUTE_MS), 0), "resets in 40 min");
    assert_eq!(reset_words(now, at(3 * HOUR_MS + 5), 0), "resets in 3 h");
    // Tuesday 09:00 UTC, and 10:00 an hour east.
    assert_eq!(reset_words(now, at(45 * HOUR_MS), 0), "resets Tue 09:00");
    assert_eq!(
        reset_words(now, at(45 * HOUR_MS), HOUR_MS),
        "resets Tue 10:00"
    );
    assert_eq!(reset_words(now, at(10 * DAY_MS), 0), "resets Dec 23");
}

/// Services whose names differ only in case keep their limits together.
#[test]
fn services_whose_names_differ_only_in_case_are_not_interleaved() {
    let (store, _clock) = store();
    let named = |key: &str, service: &str| QuotaReading {
        service: Some(service.to_string()),
        ..reading(key, 50, 0, None)
    };
    store
        .set_feed_readings(&[
            named("a#session", "claude"),
            named("a#weekly", "claude"),
            named("b#session", "Claude"),
            named("b#weekly", "Claude"),
        ])
        .unwrap();
    let names: Vec<String> = store
        .fuel()
        .unwrap()
        .into_iter()
        .map(|fuel| format!("{} / {}", fuel.service, fuel.limit))
        .collect();
    assert_eq!(
        names,
        [
            "Claude / Session",
            "Claude / Weekly",
            "claude / Session",
            "claude / Weekly",
        ]
    );
}
