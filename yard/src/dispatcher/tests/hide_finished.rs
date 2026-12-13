//! `yardd` hides a piece of work's channel when the work finishes
//! (console-api.md, Amendment 2026-12-06 (10), "A finished piece of work").

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::NewWork;

#[test]
fn the_tick_hides_the_channel_of_a_finished_piece_of_work() {
    let (config, _dir) = config("hide-finished");
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    store
        .open_work(&NewWork {
            slug: "design".to_string(),
            name: "Design".to_string(),
            scope: "The look".to_string(),
            keeper: None,
            by: "owner".to_string(),
        })
        .unwrap();
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.tick().unwrap();
    assert!(!store.work("design").unwrap().hidden, "current: shown");
    fake.advance(Duration::from_secs(8 * 24 * 60 * 60));
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert!(store.work("design").unwrap().hidden, "finished: hidden");
}
