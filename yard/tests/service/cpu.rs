//! repos.md, Amendment 2026-12-12: a host past its CPU pressure ceiling is
//! offered no ticket, as the wait condition `host:<name>:cpu`, and placement
//! resumes once it is back within it; `yard status` shows the host held.

use super::*;

#[test]
fn a_host_past_its_cpu_ceiling_gets_no_placement_until_it_is_back_within_it() {
    use yard::gauges::{Gauges, Memory};

    let mut world = World::new("cpu-ceiling");
    let reading = |pressure| Gauges {
        memory: Some(Memory {
            total_mb: 30_000,
            avail_mb: 20_000,
        }),
        min_avail_mem_pct: 10,
        cpu_pressure: Some(pressure),
        max_cpu_pressure: Some(60),
        ..Default::default()
    };
    let slots = world.shared.slots("lane-host");
    slots.set_gauges(Some(reading(85)));
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, a), None);
    let status = world.ask(&["status"]);
    let conditions = status.value["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1, "{conditions:?}");
    assert_eq!(conditions[0]["name"], "host:lane-host:cpu");
    assert!(
        status
            .text
            .contains("past its cpu floor: CPU pressure is 85, over the 60 ceiling"),
        "{}",
        status.text
    );
    // The tick sampled the reading for `GET /api/system`.
    let since = yard::types::Timestamp(0);
    let sampled = world.store.cpu_pressure("lane-host", since).unwrap();
    assert_eq!(sampled.map(|read| read.median), Some(85));

    slots.set_gauges(Some(reading(40)));
    assert_eq!(world.tick(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(world.ask(&["status"]).value["conditions"], json!([]));
}
