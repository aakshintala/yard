//! Console read costs with ten times the closed-ticket history.

use super::*;
use crate::store::testing::{count_work, ticket};

#[test]
fn system_cost_ignores_closed_ticket_history() {
    fn work(closed: usize) -> ((usize, usize), Value) {
        let world = world(&format!("system-cost-{closed}"), Duration::from_secs(5));
        ticket(&world.store, "open", &[]);
        for n in 0..closed {
            let id = ticket(&world.store, &format!("old {n}"), &[]).id;
            world.store.close_ticket(id).unwrap();
        }
        let console = Console {
            config: world.live.clone(),
            clock: world.clock.clone(),
            shared: world.shared.clone(),
            lanes: world.lanes.clone(),
            timeout: Duration::from_secs(5),
        };
        let config = console.config.get();
        let mut store = Store::open_configured(&config, console.clock.clone()).unwrap();
        let counted = count_work(&mut store);
        let result = console.system_from_store(config, store).unwrap();
        (counted.taken(), result)
    }

    let ((selects, steps), small) = work(40);
    let ((big_selects, big_steps), big) = work(400);
    assert_eq!(selects, big_selects, "system statements");
    assert!(
        big_steps * 5 <= steps.max(1) * 6,
        "system SQL steps: {steps}k versus {big_steps}k"
    );
    for field in ["merging", "stuck", "waiting"] {
        assert_eq!(small[field], big[field], "system {field}");
    }
}
