//! Free-slot wakes prevent idle build capacity without losing older tickets'
//! places or repeatedly interrupting a ticket's retry.

use super::*;
use crate::dispatcher::Wake;
use crate::ports::clock::fake::FakeClock;

fn setup(cap: u32) -> (BuildSlots, Arc<FakeClock>, Arc<Wake>) {
    let slots = BuildSlots::new(cap);
    let clock = Arc::new(FakeClock::new(crate::types::Timestamp(0)));
    let wake = Arc::new(Wake::default());
    slots.set_clock(clock.clone());
    slots.set_host("test-host");
    slots.waking(wake.clone());
    (slots, clock, wake)
}

fn check(id: i64) -> Need {
    Need {
        ticket: Some(TicketId(id)),
        retry_secs: 60,
        ..need("small", 0, 0)
    }
}

fn ask(slots: &BuildSlots, key: &str, id: i64) -> Result<u32, HeldBack> {
    slots.take(key, Duration::ZERO, &check(id))
}

fn queued(id: i64) -> Result<u32, HeldBack> {
    Err(HeldBack::Queued {
        ticket: Some(TicketId(id)),
    })
}

/// This also checks that the mailbox is usable with dispatcher state held:
/// the slot caller never acquires that lock, or waits for the dispatcher.
#[test]
fn an_absent_check_is_woken_and_takes_the_free_slot_before_its_retry() {
    let (slots, clock, wake) = setup(1);
    slots.reserve("running", None);
    assert_eq!(ask(&slots, "older", 1), Err(HeldBack::Full));
    clock.advance(Duration::from_secs(1));
    slots.free_key("running");
    let shared = crate::service::Shared::new(1);
    let mut state = shared.lock();
    state.build_slot_waits.insert(TicketId(1));
    state
        .not_before
        .insert(TicketId(1), Duration::from_secs(60));
    assert_eq!(ask(&slots, "later", 2), queued(1));
    assert!(wake.take());
    wake.retry_slots(&mut state);
    assert!(!state.not_before.contains_key(&TicketId(1)));
    assert_eq!(ask(&slots, "older", 1), Ok(1));
    assert_eq!(clock.monotonic(), Duration::from_secs(1));
}

#[test]
fn a_missed_wake_holds_nothing_more_in_the_retry_interval_but_keeps_its_place() {
    let (slots, clock, wake) = setup(1);
    slots.reserve("running", None);
    assert_eq!(ask(&slots, "older", 1), Err(HeldBack::Full));
    clock.advance(Duration::from_secs(1));
    slots.free_key("running");
    assert_eq!(ask(&slots, "later", 2), queued(1));
    assert!(wake.take());
    clock.advance(Duration::from_secs(15));
    assert_eq!(ask(&slots, "later", 2), Ok(1));
    // The absent check asks once more while the slot is busy, then goes
    // away again. Neither its repeated ask nor another refusal rearms it.
    assert_eq!(ask(&slots, "older", 1), Err(HeldBack::Full));
    clock.advance(Duration::from_secs(1));
    slots.free_key("later");
    assert_eq!(ask(&slots, "newer", 3), Ok(1));
    assert!(!wake.take());
    // Its rank is still ahead of a present newer waiter when it returns.
    let slots = Arc::new(slots);
    let waiting = slots.clone();
    let older = std::thread::spawn(move || waiting.take("older", FOREVER, &check(1)));
    slots.until_queued(1);
    assert_eq!(ask(&slots, "last", 4), Err(HeldBack::Full));
    slots.free_key("newer");
    assert!(ask(&slots, "last", 4).is_err());
    assert_eq!(older.join().unwrap(), Ok(1));
}

#[test]
fn a_ticket_has_one_wake_allowance_across_hosts_and_can_wake_again_next_interval() {
    let (first, clock, wake) = setup(1);
    let second = BuildSlots::new(1);
    second.set_clock(clock.clone());
    second.waking(wake.clone());
    for slots in [&first, &second] {
        slots.reserve("running", None);
        assert_eq!(ask(slots, "older", 1), Err(HeldBack::Full));
    }
    clock.advance(Duration::from_secs(1));
    first.free_key("running");
    second.free_key("running");
    assert_eq!(ask(&first, "later", 2), queued(1));
    assert!(wake.take());
    assert_eq!(ask(&second, "later", 2), Ok(1));
    assert!(!wake.take());
    clock.advance(Duration::from_secs(60));
    assert_eq!(ask(&first, "later", 2), queued(1));
    assert!(wake.take());
}

#[test]
fn a_seekers_wake_has_the_same_fifteen_second_limit() {
    let (slots, clock, wake) = setup(1);
    slots.reserve("running", None);
    assert!(!slots.keep_for(TicketId(1), &check(1)));
    slots.end_pass(TicketId(1));
    clock.advance(Duration::from_secs(1));
    slots.free_key("running");
    assert_eq!(ask(&slots, "later", 2), queued(1));
    assert!(wake.take());
    clock.advance(Duration::from_secs(14));
    assert_eq!(ask(&slots, "later", 2), queued(1));
    assert!(!wake.take());
    clock.advance(Duration::from_secs(1));
    assert_eq!(ask(&slots, "later", 2), Ok(1));
    assert!(!wake.take());
}

#[test]
fn waking_never_extends_the_existing_absent_limit() {
    let (slots, clock, wake) = setup(1);
    slots.reserve("running", None);
    assert_eq!(ask(&slots, "older", 1), Err(HeldBack::Full));
    clock.advance(Duration::from_secs(89));
    slots.free_key("running");
    assert_eq!(ask(&slots, "later", 2), queued(1));
    assert!(wake.take());
    clock.advance(Duration::from_secs(1));
    assert_eq!(ask(&slots, "later", 2), Ok(1));
}

#[test]
fn hold_logs_have_one_start_and_end_with_the_rule_and_elapsed_time() {
    let (slots, clock, _) = setup(1);
    slots.reserve("running", None);
    assert_eq!(ask(&slots, "older", 1), Err(HeldBack::Full));
    clock.advance(Duration::from_secs(1));
    slots.free_key("running");
    assert_eq!(ask(&slots, "later", 2), queued(1));
    assert_eq!(ask(&slots, "later", 2), queued(1));
    clock.advance(Duration::from_secs(15));
    assert_eq!(ask(&slots, "later", 2), Ok(1));
    assert_eq!(
        slots.hold_lines(),
        [
            "yardd: build slot hold_start host=test-host ticket=t-1 rule=absent_check",
            "yardd: build slot hold_end host=test-host ticket=t-1 rule=absent_check held_ms=15000",
        ]
    );
}

#[test]
fn seeker_and_started_job_holds_are_logged_separately_without_shortening_the_job_hold() {
    let (slots, clock, _) = setup(1);
    slots.reserve("running", None);
    assert!(!slots.keep_for(TicketId(1), &check(1)));
    slots.end_pass(TicketId(1));
    clock.advance(Duration::from_secs(1));
    slots.free_key("running");
    assert_eq!(ask(&slots, "later", 2), queued(1));
    clock.advance(Duration::from_secs(1));
    assert!(slots.keep_for(TicketId(1), &check(1)));
    slots.keep_until(TicketId(1), "job");
    assert_eq!(ask(&slots, "later", 2), queued(1));
    clock.advance(Duration::from_secs(299));
    assert_eq!(ask(&slots, "later", 2), queued(1));
    clock.advance(Duration::from_secs(1));
    assert_eq!(ask(&slots, "later", 2), Ok(1));
    assert_eq!(
        slots.hold_lines(),
        [
            "yardd: build slot hold_start host=test-host ticket=t-1 rule=seeker",
            "yardd: build slot hold_end host=test-host ticket=t-1 rule=seeker held_ms=1000",
            "yardd: build slot hold_start host=test-host ticket=t-1 rule=kept_job",
            "yardd: build slot hold_end host=test-host ticket=t-1 rule=kept_job held_ms=300000",
        ]
    );
}
