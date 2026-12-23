//! The order builds take a host's free slots in: the first wait among equals,
//! and the places kept for a build between its asks (t-1509, D-1509-1).

use super::*;
use crate::ports::clock::fake::FakeClock;

/// `count` slots whose places are timed by a clock the test moves.
fn timed(count: u32) -> (Arc<BuildSlots>, Arc<FakeClock>) {
    let slots = Arc::new(BuildSlots::new(count));
    let clock = Arc::new(FakeClock::new(crate::types::Timestamp(0)));
    slots.set_clock(clock.clone());
    (slots, clock)
}

/// A yardd check's need: a pass asks again 60 s after a wait ran out.
fn check() -> Need {
    Need {
        retry_secs: 60,
        ..need("small", 0, 0)
    }
}

/// A `yard slot run`'s need.
fn run() -> Need {
    Need {
        claim_within: Some(Duration::from_secs(60)),
        ..need("small", 0, 0)
    }
}

fn ask(slots: &BuildSlots, key: &str, need: &Need) -> Result<u32, HeldBack> {
    slots.take(key, Duration::ZERO, need)
}

/// A take of `key` that waits until it has a slot.
fn waiting(
    slots: &Arc<BuildSlots>,
    key: &'static str,
    need: Need,
    queued: usize,
) -> std::thread::JoinHandle<Result<u32, HeldBack>> {
    let taking = {
        let slots = slots.clone();
        std::thread::spawn(move || slots.take(key, FOREVER, &need))
    };
    slots.until_queued(queued);
    taking
}

const QUEUED: Result<u32, HeldBack> = Err(HeldBack::Queued {
    ticket: Some(TicketId(1)),
});

#[test]
fn of_two_equal_builds_waiting_the_earlier_gets_the_slot_the_later_polls_for_first() {
    let slots = Arc::new(BuildSlots::new(1));
    slots.reserve("x", None);
    let older = waiting(&slots, "older", check(), 1);
    slots.free_key("x");
    assert!(ask(&slots, "later", &check()).is_err());
    assert_eq!(older.join().unwrap(), Ok(1));
}

#[test]
fn an_absent_check_keeps_one_slot_and_no_more_until_its_limit_passes() {
    let (slots, clock) = timed(2);
    slots.reserve("x", None);
    slots.reserve("y", None);
    assert_eq!(ask(&slots, "older", &check()), Err(HeldBack::Full));
    clock.advance(Duration::from_secs(1));
    slots.free_key("x");
    slots.free_key("y");
    assert_eq!(ask(&slots, "later", &check()), Ok(1));
    assert_eq!(ask(&slots, "last", &check()), QUEUED);
    // `wait_secs` + 30 s after its last ask it holds nothing.
    clock.advance(Duration::from_secs(88));
    assert_eq!(ask(&slots, "last", &check()), QUEUED);
    clock.advance(Duration::from_secs(1));
    assert_eq!(ask(&slots, "last", &check()), Ok(2));
}

/// Past the limit the first wait is kept, for the rank alone.
#[test]
fn a_check_back_after_its_limit_still_ranks_by_its_first_wait() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "older", &check()).is_err());
    clock.advance(Duration::from_secs(10));
    assert!(ask(&slots, "later", &check()).is_err());
    clock.advance(Duration::from_secs(600));
    let older = waiting(&slots, "older", check(), 1);
    slots.free_key("x");
    assert!(ask(&slots, "later", &check()).is_err());
    assert_eq!(older.join().unwrap(), Ok(1));
}

#[test]
fn a_stopped_check_is_dropped_at_once() {
    let slots = BuildSlots::new(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "older", &check()).is_err());
    slots.free_key("older");
    slots.free_key("x");
    assert_eq!(ask(&slots, "later", &check()), Ok(1));
}

#[test]
fn an_absent_merge_check_keeps_the_slot_from_an_older_build() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "older", &check()).is_err());
    clock.advance(Duration::from_secs(1));
    let merge = Need {
        first: true,
        ..check()
    };
    assert!(ask(&slots, "merge", &merge).is_err());
    slots.free_key("x");
    assert_eq!(ask(&slots, "older", &check()), QUEUED);
    assert_eq!(ask(&slots, "merge", &merge), Ok(1));
}

#[test]
fn an_absent_check_the_host_does_not_fit_holds_nobody_back() {
    let slots = BuildSlots::new(2);
    let large = Need {
        builds: Some(1),
        ..need("large", 0, 0)
    };
    slots.reserve_with("l1", None, large.clone());
    assert!(matches!(
        ask(&slots, "older", &large),
        Err(HeldBack::RepoFull { .. })
    ));
    assert_eq!(ask(&slots, "later", &check()), Ok(2));
}

/// A run keeps its job's place across a rerun, and no slot is left free for
/// it between the two.
#[test]
fn a_rerun_keeps_the_place_of_its_jobs_last_ask() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "j.slot.1", &run()).is_err());
    slots.release("j.slot.1");
    clock.advance(Duration::from_secs(100));
    assert!(ask(&slots, "older-check", &check()).is_err());
    let again = waiting(&slots, "j.slot.2", run(), 1);
    slots.free_key("x");
    assert!(ask(&slots, "older-check", &check()).is_err());
    assert_eq!(again.join().unwrap(), Ok(1));

    // A run that was killed, and said nothing, is over once it asks no more.
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "j.slot.1", &run()).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "check", &check()).is_err());
    clock.advance(Duration::from_secs(10));
    slots.free_key("x");
    // The check ranks behind the job's place, which keeps no slot free.
    assert_eq!(ask(&slots, "j.slot.2", &run()), Ok(1));
}

#[test]
fn a_jobs_place_ends_five_minutes_after_its_last_ask() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "j.slot.1", &run()).is_err());
    slots.release("j.slot.1");
    clock.advance(Duration::from_secs(300));
    assert!(ask(&slots, "check", &check()).is_err());
    clock.advance(Duration::from_secs(1));
    slots.free_key("x");
    assert_eq!(ask(&slots, "j.slot.2", &run()), QUEUED);
}

/// The first of two runs of one job keeps the job's place; the second joins
/// at the back, behind a check that began to wait between them.
#[test]
fn of_two_runs_of_one_job_the_second_joins_at_the_back() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "j.slot.1", &run()).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "check", &check()).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "j.slot.2", &run()).is_err());
    slots.free_key("x");
    assert_eq!(ask(&slots, "j.slot.2", &run()), QUEUED);
    assert_eq!(ask(&slots, "j.slot.1", &run()), Ok(1));
}
