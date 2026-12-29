//! A `count:` commitment's check through the dispatcher's tick and a real
//! `yard count-check` process.

use std::time::Instant;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::CommitmentState;

#[test]
fn a_tick_past_a_boundary_counts_in_a_yard_process_and_fires() {
    let (config, _dir) = config("count-checks");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let lanes = Arc::new(Failing);
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(config, clock.clone(), lanes, shared).unwrap();
    dispatcher.counts =
        crate::dispatcher::count_checks::Checks::running(crate::testing::yard_binary());
    // Both commitments are counted: the number goes from 0 to 2 as they are
    // added.
    let sql = "select count(*) from commitments";
    let added = dispatcher
        .store
        .add_count_commitment("scout", "count:2", sql, "look", 10, false, None)
        .unwrap();
    dispatcher
        .store
        .add_count_commitment("scout", "count:9", sql, "wait", 10, false, None)
        .unwrap();

    dispatcher.tick().unwrap();
    clock.step(Timestamp(60 * 60_000));
    let started = Instant::now();
    let now = loop {
        dispatcher.tick().unwrap();
        let now = dispatcher.store.commitment(added.id).unwrap();
        if now.state != CommitmentState::Open || started.elapsed() > Duration::from_secs(30) {
            break now;
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    assert_eq!(now.state, CommitmentState::Fired);
    assert_eq!(now.count, Some(2));
}
