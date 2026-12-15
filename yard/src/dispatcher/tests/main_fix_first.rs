//! `[order] main_fix_first` reaches the lane order through the dispatcher
//! (order.md section 3, D-658-1): the launch passes the config in force to
//! each `LaneKey`, and a reload changes it from the next tick.

use super::*;
use crate::config::Live;
use crate::types::Priority;

fn order_of(dispatcher: &Dispatcher, ids: &[TicketId]) -> (Vec<TicketId>, Vec<bool>) {
    let waiting = ids.iter().map(|&id| (id, None)).collect();
    let keyed = dispatcher.lane_order(waiting, &[]).unwrap();
    (
        keyed.iter().map(|(id, _, _)| *id).collect(),
        keyed.iter().map(|(_, _, key)| key.main_fix_first).collect(),
    )
}

/// A red main's fix of `normal` priority and a started `urgent` ticket wait
/// for a lane: the fix leads under either value, and the key each carries is
/// the one in force, before and after a reload.
#[test]
fn the_lane_order_carries_the_value_in_force_and_a_reload_changes_it() {
    let (config, _dir) = config("main-fix-first");
    assert!(!config.order.main_fix_first);
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let fix = ticket(&store, "fix", &[]).id;
    let pressing = ticket(&store, "urgent, started", &[]).id;
    store
        .set_priority(pressing, Priority::Urgent, "flywheel", Some("pressing"))
        .unwrap();
    store
        .record_main(&store.ticket(fix).unwrap().repo, true)
        .unwrap();
    fake.advance(Duration::from_secs(1));
    store
        .set_fixes_main(fix, true, "surveyor", Some("main fails"))
        .unwrap();

    let live = Live::from(config.clone());
    let mut dispatcher = Dispatcher::new(
        live.clone(),
        clock,
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let both = [pressing, fix];
    assert_eq!(
        order_of(&dispatcher, &both),
        (vec![fix, pressing], vec![false; 2])
    );

    let mut reloaded = config;
    reloaded.order.main_fix_first = true;
    live.replace(reloaded.clone(), toml::Table::new());
    dispatcher.take_config().unwrap();
    assert_eq!(
        order_of(&dispatcher, &both),
        (vec![fix, pressing], vec![true; 2])
    );

    reloaded.order.main_fix_first = false;
    live.replace(reloaded, toml::Table::new());
    dispatcher.take_config().unwrap();
    assert_eq!(
        order_of(&dispatcher, &both),
        (vec![fix, pressing], vec![false; 2])
    );
}
