//! A pending `--until` and the two clocks of a park (parks.md section 4).

use std::time::Duration;

use crate::conductor::ParkReason;
use crate::dispatcher::park_here;
use crate::store::Store;
use crate::store::testing::{store, ticket};

const HOUR: Duration = Duration::from_secs(3_600);
const MINUTE: Duration = Duration::from_secs(60);

fn alerts(store: &Store) -> Vec<String> {
    store
        .alert_stale_parks(4, 30)
        .unwrap()
        .into_iter()
        .map(|post| post.body)
        .collect()
}

/// A stop of a new ticket that waits for the host `a`, parked.
fn waiting(store: &Store) -> crate::types::TicketId {
    let id = ticket(store, "one", &[]).id;
    let until = store
        .check_until(id, "flywheel", "host:a:free", &["a".to_string()])
        .unwrap();
    store.set_until(id, "flywheel", &until).unwrap();
    park_here(store, id, ParkReason::Stopped, "stopped".to_string()).unwrap();
    id
}

#[test]
fn the_stale_clock_starts_when_the_until_ends() {
    let (store, clock) = store();
    // A taker that is there: its limit is the stale hours.
    store.waiter_opened("flywheel", None).unwrap();
    waiting(&store);
    clock.advance(HOUR * 5);
    store.settle_untils(&["a".to_string()]).unwrap();
    assert!(alerts(&store).is_empty(), "no stale alert while it waits");
    // The host leaves the config: it can no longer fire.
    store.settle_untils(&[]).unwrap();
    assert!(alerts(&store).is_empty());
    clock.advance(HOUR * 3 + MINUTE * 59);
    assert!(alerts(&store).is_empty());
    clock.advance(MINUTE);
    assert_eq!(alerts(&store).len(), 1);
}

#[test]
fn the_day_alert_counts_from_the_park_while_the_until_is_pending() {
    let (store, clock) = store();
    let id = waiting(&store);
    clock.advance(HOUR * 23 + MINUTE * 59);
    assert!(alerts(&store).is_empty());
    clock.advance(MINUTE);
    assert_eq!(alerts(&store).len(), 1);
    assert!(store.pending_until(id).unwrap().is_some());
}
