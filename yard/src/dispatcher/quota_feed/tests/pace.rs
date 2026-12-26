//! The paces the feed's limits give, and the pick among equals they lead to
//! (models.md, section 2, "Pace", and section 3, "Equal entries").

use super::*;

const WEEK: i64 = 7 * 24 * 60;
const MONTH: i64 = 30 * 24 * 60;

/// A limit with `left` percent and `to_run` percent of `period` minutes to go.
fn running(key: &str, left: impl Into<f64>, to_run: i64, period: i64) -> Value {
    let reset = Timestamp(now().0 + period * 60_000 * to_run / 100);
    let mut limit = limit(key, 0, &crate::store::format_stamp(reset), "healthy");
    limit["percentRemaining"] = json!(left.into());
    limit
}

fn view(store: &Store) -> QuotaView {
    store.quota_view(&Quota::default()).unwrap()
}

/// 0.93 against the lower of 1.57 and 1.12.
#[test]
fn a_provider_counts_at_its_lowest_pace_and_the_equal_with_more_to_spare_is_taken() {
    let body = feed(json!([
        provider("p1", "healthy", json!([running("weekly", 69, 74, WEEK)])),
        provider(
            "p2",
            "healthy",
            json!([
                running("time:Weekly", 47, 30, WEEK),
                running("time:Monthly", 67, 60, MONTH)
            ])
        ),
    ]));
    let (store, clock, _dir) = store_with("pace-example", &body);
    let quota = view(&store);
    assert_eq!(quota.pace("p1", None), Some(93));
    assert_eq!(quota.pace("p2", Some("time:Weekly")), Some(157));
    assert_eq!(quota.pace("p2", None), Some(112));
    let mut list = [entry("m1", "p1", None), entry("m2", "p2", None)];
    assert_eq!(chosen(&list, quota.clone()).as_deref(), Some("m1"));
    list[1].equal = true;
    assert_eq!(chosen(&list, quota).as_deref(), Some("m2"));

    // `min_left` still takes the entry with the higher pace out.
    let floor = QuotaProvider {
        min_left: Some(50),
        ..QuotaProvider::default()
    };
    let config = Quota {
        providers: [("p2".to_string(), floor)].into(),
        ..Quota::default()
    };
    let held = store.quota_view(&config).unwrap();
    assert_eq!(chosen(&list, held).as_deref(), Some("m1"));

    // A stale reading gives no pace.
    clock.step(Timestamp(now().0 + 24 * 60 * 60_000));
    assert!(view(&store).paces.is_empty());
}

/// `periodMinutes` is the period where it is a whole number of minutes up to
/// a year; any other is as if absent, and never makes the entry unreadable.
#[test]
fn the_feeds_period_wins_and_a_bad_one_is_ignored() {
    let pace = |name: &str, key: &str, period: Value| {
        let mut entry = provider("p", "healthy", json!([running(key, 50, 50, WEEK)]));
        set(&mut entry, &["quotas", "0", "periodMinutes"], Some(period));
        let body = feed(json!([entry]));
        assert_eq!(parse(&body).unwrap().readings.len(), 2, "{name}");
        let (store, _clock, _dir) = store_with(name, &body);
        view(&store).pace("p", None)
    };
    assert_eq!(pace("period-field", "session", json!(WEEK)), Some(100));
    assert_eq!(pace("period-over", "weekly", json!(2 * WEEK)), Some(200));
    let bad = [
        json!(0),
        json!(-5),
        json!("7d"),
        json!(1.5),
        json!(null),
        json!(9_000_000),
    ];
    for (at, bad) in bad.into_iter().enumerate() {
        let weekly = pace(&format!("bad-weekly-{at}"), "weekly", bad.clone());
        assert_eq!(weekly, Some(100), "{bad}");
        assert_eq!(pace(&format!("bad-{at}"), "session", bad), None);
    }
}

/// A pace keeps the percent's fraction: 11.9% left is 1.19, not the 1.10
/// its whole part gives, so it passes the margin over 1.00.
#[test]
fn a_pace_reads_the_fraction_of_a_percent_left() {
    let body = feed(json!([
        provider("p1", "healthy", json!([running("weekly", 10.0, 10, WEEK)])),
        provider("p2", "healthy", json!([running("weekly", 11.9, 10, WEEK)])),
    ]));
    let (store, _clock, _dir) = store_with("pace-fraction", &body);
    let quota = view(&store);
    assert_eq!(quota.pace("p1", None), Some(100));
    assert_eq!(quota.pace("p2", None), Some(119));
    let mut list = [entry("m1", "p1", None), entry("m2", "p2", None)];
    list[1].equal = true;
    assert_eq!(chosen(&list, quota).as_deref(), Some("m2"));
}
