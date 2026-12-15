//! `[order] main_fix_first` reaches the lane order through the dispatcher
//! (order.md section 3, D-658-1): the launch passes the config in force to
//! each `LaneKey`, and the one free lane goes to the red main's fix.

use super::*;
use crate::types::Priority;

/// Every pass ends in an error, and main's run is still pending: the
/// dispatcher keeps the red main the store was told of.
struct PendingMain;

impl Lanes for PendingMain {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        Failing.pass(id, shared)
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Pending)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

/// A red main's fix of `normal` priority and a started `urgent` ticket wait
/// for the one free lane, under each value of the key: the dispatcher
/// launches the fix, and the keys it ordered by carry the value in force.
#[test]
fn the_dispatcher_launches_the_fix_before_a_started_urgent_ticket_under_either_value() {
    for first in [false, true] {
        let (mut config, _dir) = config(&format!("main-fix-first-{first}"));
        config.order.main_fix_first = first;
        let host = config.service.host.clone();
        config.hosts.get_mut(&host).unwrap().lanes = 1;
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let pressing = ticket(&store, "urgent, started", &[]).id;
        let fix = ticket(&store, "fix", &[]).id;
        store
            .append_event(pressing, "build.done", &serde_json::json!({}))
            .unwrap();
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
        let mut dispatcher = Dispatcher::new(
            config.clone(),
            clock,
            Arc::new(PendingMain),
            Arc::new(Shared::new(1)),
        )
        .unwrap();

        let keyed = dispatcher
            .lane_order(vec![(pressing, None), (fix, None)], &[])
            .unwrap();
        let order: Vec<_> = keyed.iter().map(|(id, _, _)| *id).collect();
        assert_eq!(order, [fix, pressing], "main_fix_first = {first}");
        assert!(keyed.iter().all(|(_, _, key)| key.main_fix_first == first));

        let launched = dispatcher.tick().unwrap();
        dispatcher.settle();
        assert_eq!(launched, [fix], "main_fix_first = {first}");
    }
}
