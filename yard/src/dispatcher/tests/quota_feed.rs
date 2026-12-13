//! The quota feed as the tick reads it (models.md M3): in the background,
//! with no launch waiting on it.

use std::sync::mpsc;
use std::time::Instant;

use super::*;
use crate::ports::clock::fake::FakeClock;

/// A feed that takes 20 seconds to answer delays no job: the tick launches
/// the ticket while the read is still out, and the readings it brings back
/// are used by a later tick.
#[test]
fn a_feed_that_takes_20_seconds_to_answer_delays_no_job() {
    let (mut config, _dir) = config("quota-feed-slow");
    config.quota.feed = Some("http://quota.invalid/v1".to_string());
    let config = one_build_entry(config, 4);
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let first = ticket(&store, "first", &[]).id;
    at_build(&store, first);
    let (answer, answered) = mpsc::channel::<()>();
    let answered = Mutex::new(answered);
    let fetch: crate::dispatcher::quota_feed::Fetch = Arc::new(move |_| {
        // The feed answers 20 seconds on, or when the test lets it.
        let _ = answered
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(20));
        Ok(serde_json::json!({
            "generatedAt": "1970-01-01T00:00:01Z",
            "providers": [{"id": "p-build", "status": "depleted",
                           "capturedAt": "1970-01-01T00:00:01Z",
                           "quotas": [{"key": "weekly", "percentRemaining": 0,
                                       "resetsAt": "1970-01-01T05:00:00Z",
                                       "status": "depleted"}]}],
            "disabledProviderIds": []
        })
        .to_string())
    });
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared).unwrap();
    dispatcher.read_quota_feed_with(fetch);

    let started = Instant::now();
    let launched = dispatcher.tick().unwrap();
    let took = started.elapsed();
    dispatcher.settle();
    assert_eq!(launched, [first]);
    assert!(took < Duration::from_secs(5), "the tick took {took:?}");
    assert!(store.quota_readings().unwrap().is_empty());

    answer.send(()).unwrap();
    crate::testing::wait::wait_until("the feed's readings are stored", || {
        dispatcher.tick().unwrap();
        dispatcher.settle();
        !store.quota_readings().unwrap().is_empty()
    });
    let second = ticket(&store, "second", &[]).id;
    at_build(&store, second);
    let launched = dispatcher.tick().unwrap();
    dispatcher.settle();
    assert!(!launched.contains(&second), "{launched:?}");
    let view = store.quota_view(&config.quota).unwrap();
    assert!(view.out.contains_key("p-build"), "{view:?}");
}
