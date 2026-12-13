//! The CPU pressure guard and the start spacing on a host's build slots
//! (`docs/design/repos.md`, Amendment 2026-12-12), on a fake reading and a
//! fake clock.

use std::sync::Arc;
use std::time::Duration;

use super::{BuildSlots, HeldBack, Need};
use crate::gauges::{Gauges, Limit};
use crate::ports::clock::fake::FakeClock;
use crate::types::{TicketId, Timestamp};

/// A host with room on its disk and memory whose CPU pressure reads
/// `pressure` under the ceiling `most`.
fn reading(pressure: Option<u32>, most: Option<u32>) -> Gauges {
    Gauges {
        disks: Vec::new(),
        memory: Some(crate::gauges::Memory {
            total_mb: 30_000,
            avail_mb: 20_000,
        }),
        min_avail_mem_pct: 10,
        cpu_pressure: pressure,
        max_cpu_pressure: most,
        ..Gauges::default()
    }
}

fn need(ticket: i64) -> Need {
    Need {
        ticket: Some(TicketId(ticket)),
        repo: "r".to_string(),
        ..Need::default()
    }
}

fn slots(cap: u32) -> (BuildSlots, Arc<FakeClock>) {
    let slots = BuildSlots::new(cap);
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    slots.set_clock(clock.clone());
    (slots, clock)
}

/// Past its CPU ceiling the host starts no build and notes the guard for
/// `host:<name>:cpu`; back within it, the build starts.
#[test]
fn a_host_past_its_cpu_ceiling_starts_no_build_until_it_is_back_within_it() {
    let (slots, _clock) = slots(4);
    slots.set_gauges(Some(reading(Some(75), Some(60))));
    let held = slots.take("b1", Duration::ZERO, &need(1)).unwrap_err();
    assert!(
        matches!(&held, HeldBack::Guard { limit: Limit::Cpu, why } if why.contains("75")),
        "{held:?}"
    );
    assert_eq!(held.cause(), "guard_cpu");
    assert_eq!(slots.guarded(Limit::Cpu).unwrap().len(), 1);
    assert!(
        slots
            .past_a_limit()
            .is_some_and(|(limit, _)| limit == Limit::Cpu)
    );
    assert_eq!(slots.gauges_json()["past"], serde_json::json!(["cpu"]));
    slots.set_gauges(Some(reading(Some(60), Some(60))));
    assert_eq!(slots.past_a_limit(), None);
    assert_eq!(slots.take("b1", Duration::ZERO, &need(1)), Ok(1));
}

/// A macOS host sends no CPU pressure: its ceiling never holds a build.
#[test]
fn a_host_with_no_cpu_reading_is_never_held_by_its_ceiling() {
    let (slots, _clock) = slots(1);
    slots.set_gauges(Some(reading(None, Some(1))));
    assert_eq!(slots.take("b1", Duration::ZERO, &need(1)), Ok(1));
}

/// With the CPU guard set, a second build waits until 30 seconds after the
/// first started, though slots are free.
#[test]
fn a_second_build_waits_thirty_seconds_after_the_first_started() {
    let (slots, clock) = slots(4);
    slots.set_gauges(Some(reading(Some(10), Some(60))));
    assert_eq!(slots.take("b1", Duration::ZERO, &need(1)), Ok(1));
    let held = slots.take("b2", Duration::ZERO, &need(2)).unwrap_err();
    assert_eq!(held, HeldBack::Spacing { left_secs: 30 });
    assert_eq!(held.cause(), "spacing");
    clock.advance(Duration::from_secs(29));
    assert_eq!(
        slots.take("b2", Duration::ZERO, &need(2)),
        Err(HeldBack::Spacing { left_secs: 1 })
    );
    clock.advance(Duration::from_secs(1));
    assert_eq!(slots.take("b2", Duration::ZERO, &need(2)), Ok(2));
    assert_eq!(
        slots.take("b3", Duration::ZERO, &need(3)),
        Err(HeldBack::Spacing { left_secs: 30 })
    );
}

/// With no CPU ceiling, as on macOS, builds start back to back as before.
#[test]
fn without_a_cpu_ceiling_builds_start_back_to_back() {
    let (slots, _clock) = slots(4);
    slots.set_gauges(Some(reading(Some(90), None)));
    assert_eq!(slots.take("b1", Duration::ZERO, &need(1)), Ok(1));
    assert_eq!(slots.take("b2", Duration::ZERO, &need(2)), Ok(2));
}
