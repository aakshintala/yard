//! The quota feed as the tick reads it (models.md M3): in the background,
//! with no launch waiting on it.

use std::sync::mpsc;

use super::*;
use crate::ports::clock::fake::FakeClock;

/// A feed that is slow to answer delays no job: the tick launches the
/// ticket while the read is still out, and the readings it brings back are
/// used by a later tick. The feed here answers when the test lets it, and
/// no clock is read: a tick that waited on it would never return.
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
    let (asked, was_asked) = mpsc::channel::<()>();
    let asked = Mutex::new(asked);
    let fetch: crate::dispatcher::quota_feed::Fetch = Arc::new(move |_| {
        asked.lock().unwrap().send(()).unwrap();
        // Held until the test answers, or drops `answer` on a failure.
        let _ = answered.lock().unwrap().recv();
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

    let launched = dispatcher.tick().unwrap();
    dispatcher.settle();
    // The read is out, unanswered, and the ticket has launched.
    was_asked.recv().unwrap();
    assert_eq!(launched, [first]);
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

/// models.md section 3: a `critical` provider is kept for tickets in
/// flight. A ticket with a job already started launches its next pass on it;
/// one not yet started does not.
#[test]
fn a_started_ticket_launches_on_a_critical_provider_and_a_new_one_does_not() {
    let (config, _dir) = config("quota-critical");
    let config = one_build_entry(config, 4);
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let started = ticket(&store, "started", &[]).id;
    let fresh = ticket(&store, "fresh", &[]).id;
    for id in [started, fresh] {
        at_build(&store, id);
    }
    // An earlier pass of `started` ended in a wait; it has a job on record.
    let run = store.start_run(started, &config.service.host).unwrap();
    let job = store
        .new_job(run, started, crate::ports::job_runner::JobKind::Questions)
        .unwrap();
    store
        .finish_job(
            job.id,
            crate::ports::job_runner::JobState::Succeeded,
            "",
            None,
        )
        .unwrap();
    store.end_run(run, "done").unwrap();
    let body = serde_json::json!({
        "generatedAt": "1970-01-01T00:00:01Z",
        "providers": [{"id": "p-build", "status": "critical",
                       "capturedAt": "1970-01-01T00:00:01Z", "quotas": []}],
        "disabledProviderIds": []
    })
    .to_string();
    store
        .set_feed_readings(&crate::dispatcher::quota_feed::parse(&body).unwrap())
        .unwrap();
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared).unwrap();

    let launched = dispatcher.tick().unwrap();
    dispatcher.settle();

    assert_eq!(launched, [started]);
}
