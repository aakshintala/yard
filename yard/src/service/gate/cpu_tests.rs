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

/// With no CPU ceiling set, a Linux host (one that reads its pressure)
/// still waits 30 seconds between build starts (repos.md, Amendment
/// 2026-12-12: the rule is the host's, the ceiling is the guard's).
#[test]
fn a_host_reading_its_pressure_spaces_starts_with_no_ceiling_set() {
    let (slots, clock) = slots(4);
    slots.set_gauges(Some(reading(Some(90), None)));
    assert_eq!(slots.take("b1", Duration::ZERO, &need(1)), Ok(1));
    assert_eq!(
        slots.take("b2", Duration::ZERO, &need(2)),
        Err(HeldBack::Spacing { left_secs: 30 })
    );
    clock.advance(Duration::from_secs(30));
    assert_eq!(slots.take("b2", Duration::ZERO, &need(2)), Ok(2));
}

/// A macOS host has no reading: with a ceiling set or not, its builds start
/// back to back and its `builds` cap sets the pace.
#[test]
fn a_host_with_no_reading_starts_builds_back_to_back_ceiling_or_not() {
    for most in [None, Some(60)] {
        let (slots, _clock) = slots(4);
        slots.set_gauges(Some(reading(None, most)));
        assert_eq!(slots.take("b1", Duration::ZERO, &need(1)), Ok(1));
        assert_eq!(
            slots.take("b2", Duration::ZERO, &need(2)),
            Ok(2),
            "{most:?}"
        );
    }
}

/// A `yard slot run` starts when its guard claims the slot, not when the
/// slot is granted: nothing starts beside a slot waiting for its claim, the
/// 30 seconds run from the claim, and a slot given back unclaimed starts
/// nothing and spaces nothing.
#[test]
fn a_slot_run_starts_when_its_guard_claims_the_slot() {
    let run = |ticket| Need {
        claim_within: Some(Duration::from_secs(60)),
        ..need(ticket)
    };
    let (slots, clock) = slots(4);
    slots.set_gauges(Some(reading(Some(10), None)));
    assert_eq!(slots.take("run1", Duration::ZERO, &run(1)), Ok(1));
    // Granted 40 seconds ago, not claimed: it has not started.
    clock.advance(Duration::from_secs(40));
    assert_eq!(
        slots.take("b2", Duration::ZERO, &need(2)),
        Err(HeldBack::Spacing { left_secs: 30 })
    );
    assert_eq!(slots.claim("run1", Some(7)), Ok(true));
    clock.advance(Duration::from_secs(10));
    assert_eq!(
        slots.take("b2", Duration::ZERO, &need(2)),
        Err(HeldBack::Spacing { left_secs: 20 })
    );
    clock.advance(Duration::from_secs(20));
    assert_eq!(slots.take("b2", Duration::ZERO, &need(2)), Ok(2));

    // Given back unclaimed, it never started.
    let (fresh, _clock) = self::slots(4);
    fresh.set_gauges(Some(reading(Some(10), None)));
    assert_eq!(fresh.take("run1", Duration::ZERO, &run(1)), Ok(1));
    fresh.free_key("run1");
    assert_eq!(fresh.take("b2", Duration::ZERO, &need(2)), Ok(1));
}

/// A start a restart remembers spaces the next one by what is left of its
/// 30 seconds.
#[test]
fn a_remembered_start_spaces_the_next_build() {
    let (slots, clock) = slots(4);
    slots.set_gauges(Some(reading(Some(10), None)));
    slots.restore_start(Duration::from_secs(12));
    assert_eq!(
        slots.take("b1", Duration::ZERO, &need(1)),
        Err(HeldBack::Spacing { left_secs: 18 })
    );
    clock.advance(Duration::from_secs(18));
    assert_eq!(slots.take("b1", Duration::ZERO, &need(1)), Ok(1));
}

/// The first claim of a `yard slot run` is its start: a host that went past
/// its CPU ceiling between the grant and the claim refuses it, keeps the
/// slot held for the guard, and takes the same claim once it is back within
/// the ceiling.
#[test]
fn a_claim_past_the_cpu_ceiling_is_refused_and_taken_once_the_host_is_within_it() {
    let run = Need {
        claim_within: Some(Duration::from_secs(60)),
        ..need(1)
    };
    let (slots, _clock) = slots(4);
    slots.set_gauges(Some(reading(Some(10), Some(40))));
    assert_eq!(slots.take("run1", Duration::ZERO, &run), Ok(1));
    slots.set_gauges(Some(reading(Some(80), Some(40))));
    let refused = slots.claim("run1", Some(7)).unwrap_err();
    assert!(
        refused.contains(super::CPU_HELD) && refused.contains("80"),
        "{refused}"
    );
    assert_eq!(slots.number("run1"), Some(1));
    assert!(slots.is_unclaimed("run1"));
    // Its ticket is recorded for `host:<name>:cpu`.
    assert_eq!(
        slots.guarded(Limit::Cpu),
        Some(std::collections::BTreeSet::from([TicketId(1)]))
    );
    // Still held by the guard, and refused again while the host is past.
    assert!(slots.claim("run1", Some(7)).is_err());
    assert_eq!(slots.number("run1"), Some(1));
    slots.set_gauges(Some(reading(Some(30), Some(40))));
    assert_eq!(slots.claim("run1", Some(7)), Ok(true));
    assert!(!slots.is_unclaimed("run1"));
}

/// A reconnect restores the oldest start among the slots still held: it
/// does not move back a newer start the gate saw.
#[test]
fn a_restored_start_does_not_move_a_newer_one_back() {
    let (slots, clock) = slots(4);
    slots.set_gauges(Some(reading(Some(10), None)));
    assert_eq!(slots.take("b1", Duration::ZERO, &need(1)), Ok(1));
    clock.advance(Duration::from_secs(10));
    slots.restore_start(Duration::from_secs(300));
    assert_eq!(
        slots.take("b2", Duration::ZERO, &need(2)),
        Err(HeldBack::Spacing { left_secs: 20 })
    );
}

/// A hold a restart found already claimed starts its command when its guard
/// names the command's group: the next build waits from then.
#[test]
fn a_claim_of_a_recovered_hold_restarts_the_spacing() {
    let (slots, clock) = slots(4);
    slots.set_gauges(Some(reading(Some(10), None)));
    slots.reserve_numbered("run1", None, need(1), None);
    clock.advance(Duration::from_secs(40));
    assert_eq!(slots.take("b2", Duration::ZERO, &need(2)), Ok(2));
    clock.advance(Duration::from_secs(40));
    assert_eq!(slots.claim("run1", Some(9)), Ok(true));
    assert_eq!(
        slots.take("b3", Duration::ZERO, &need(3)),
        Err(HeldBack::Spacing { left_secs: 30 })
    );
}
