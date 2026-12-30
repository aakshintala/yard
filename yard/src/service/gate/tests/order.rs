//! The order builds take a host's free slots in: the first wait among equals,
//! and the places kept for a build between its asks (t-1509, D-1509-1).

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::CheckCommand;
use crate::types::Priority;

#[test]
fn waiting_builds_share_queue_refresh_reads() {
    fn measure(waiters: usize) -> usize {
        let slots = Arc::new(BuildSlots::new(1));
        slots.reserve("holder", None);
        slots.set_refresh(Duration::from_millis(200));
        let reads = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for n in 0..waiters {
            let slots = slots.clone();
            let reads = reads.clone();
            threads.push(std::thread::spawn(move || {
                slots.take_refreshing_marked(
                    &format!("waiter-{n}"),
                    Duration::from_millis(1100),
                    &need("small", 0, 0),
                    &|_| {},
                    &mut || false,
                    &mut |_| {
                        reads.fetch_add(1, Ordering::SeqCst);
                        false
                    },
                    &mut |_| None,
                )
            }));
        }
        slots.until(|taken| taken.queued == waiters);
        for thread in threads {
            let _ = thread.join().unwrap();
        }
        reads.load(Ordering::SeqCst)
    }
    let one = measure(1);
    let count = measure(8);
    assert!(one > 0, "the single waiter did not refresh");
    assert!(count <= 64, "eight waiters made {count} refresh reads");
    assert!(
        count <= 8 * (one + 2),
        "one waiter made {one} reads, eight made {count}"
    );
}

/// A build the host fits but that waits behind another reads once, as it
/// begins to ask, and nothing more on its wakes: with many waiters, reading then was most of a slot question's CPU
/// (t-2988).
#[test]
fn waiters_held_behind_another_do_not_read_again_on_each_wake() {
    let slots = Arc::new(BuildSlots::new(1));
    slots.reserve("holder", None);
    // An absent check keeps the freed slot, so later builds stay held.
    assert_eq!(ask(&slots, "check", &of(2, check())), Err(HeldBack::Full));
    slots.free_key("holder");
    slots.set_refresh(Duration::from_secs(60));
    let reads = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for n in 0..8 {
            let (slots, reads) = (&slots, &reads);
            scope.spawn(move || {
                let held = slots.take_refreshing_marked(
                    &format!("waiter-{n}"),
                    Duration::from_millis(600),
                    &run(),
                    &|_| {},
                    &mut || false,
                    &mut |_| {
                        reads.fetch_add(1, Ordering::SeqCst);
                        false
                    },
                    &mut |_| None,
                );
                assert!(matches!(held, Err(HeldBack::Queued { .. })), "{held:?}");
            });
        }
    });
    // Once each, of at most the eight waiters and the absent check.
    let reads = reads.load(Ordering::SeqCst);
    assert!(reads <= 8 * 9, "{reads} reads");
}

/// A stalled reader must not stop everyone else's refreshes.
#[test]
fn another_waiter_refreshes_when_a_reader_stalls() {
    let slots = Arc::new(BuildSlots::new(1));
    slots.reserve("holder", None);
    slots.set_refresh(Duration::from_millis(40));
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let first_slots = slots.clone();
    let first = std::thread::spawn(move || {
        let mut blocked = false;
        first_slots.take_refreshing_marked(
            "first",
            Duration::from_millis(800),
            &need("small", 0, 0),
            &|_| {},
            &mut || false,
            &mut |_| {
                if !blocked {
                    blocked = true;
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                }
                false
            },
            &mut |_| None,
        )
    });
    started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let (refreshed_tx, refreshed_rx) = std::sync::mpsc::channel();
    let second_slots = slots.clone();
    let second = std::thread::spawn(move || {
        second_slots.take_refreshing_marked(
            "second",
            Duration::from_millis(800),
            &need("small", 0, 0),
            &|_| {},
            &mut || false,
            &mut |_| {
                let _ = refreshed_tx.send(());
                false
            },
            &mut |_| None,
        )
    });
    let refreshed = refreshed_rx.recv_timeout(Duration::from_secs(2));
    release_tx.send(()).unwrap();
    let _ = first.join().unwrap();
    let _ = second.join().unwrap();
    assert!(refreshed.is_ok(), "a stalled reader stopped refreshes");
}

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

/// A check discarded because main moved is stopped and another, under a new
/// key, asks: its ticket keeps its first wait.
#[test]
fn a_discarded_merge_check_leaves_its_ticket_its_first_wait() {
    let (slots, clock) = timed(1);
    slots.reserve("occupied", None);
    let merge = |ticket| Need {
        first: true,
        ticket: Some(TicketId(ticket)),
        ..check()
    };
    assert!(ask(&slots, "first-1", &merge(1)).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "later", &merge(2)).is_err());
    slots.withdraw("first-1");
    assert!(ask(&slots, "first-2", &merge(1)).is_err());
    slots.withdraw("first-2");
    assert!(ask(&slots, "first-3", &merge(1)).is_err());
    slots.free_key("occupied");
    assert_eq!(ask(&slots, "later", &merge(2)), QUEUED);
    assert_eq!(ask(&slots, "first-3", &merge(1)), Ok(1));
}

/// A merge check which got its slot and was then discarded leaves its ticket
/// its first wait too, until the ticket leaves the merge step: by a push, say,
/// or by asking for another build.
#[test]
fn a_started_merge_check_leaves_its_ticket_its_first_wait_until_it_leaves() {
    for (pushed, run_asked) in [(false, false), (true, false), (false, true)] {
        let (slots, clock) = timed(1);
        let ledger = Arc::new(Stops::default());
        slots.keep_in("lane-host", ledger.clone());
        let merge = |ticket| {
            of(
                ticket,
                Need {
                    first: true,
                    ..check()
                },
            )
        };
        assert_eq!(ask(&slots, "first-1", &merge(1)), Ok(1));
        clock.advance(Duration::from_secs(1));
        assert!(ask(&slots, "later", &merge(2)).is_err());
        slots.free_key("first-1");
        clock.advance(Duration::from_secs(1));
        if pushed {
            ledger.1.fetch_add(1, Ordering::SeqCst);
        }
        if run_asked {
            assert!(ask(&slots, "j.slot.1", &of(1, run())).is_err());
            slots.withdraw("j.slot.1");
        }
        let got = ask(&slots, "first-2", &merge(1));
        match pushed || run_asked {
            true => assert_eq!(
                got,
                Err(HeldBack::Queued {
                    ticket: Some(TicketId(2))
                })
            ),
            false => assert_eq!(got, Ok(1)),
        }
    }
}

/// Urgency outranks merge checks and host marks, but not a red main's fix.
#[test]
fn urgent_build_takes_the_next_fitting_slot() {
    let slots = Arc::new(BuildSlots::new(1));
    slots.reserve("occupied", None);
    let ordinary = waiting(&slots, "ordinary", check(), 1);
    let marked = waiting(
        &slots,
        "marked",
        Need {
            marked: true,
            ticket: Some(TicketId(2)),
            ..check()
        },
        2,
    );
    let merge = waiting(
        &slots,
        "merge",
        Need {
            first: true,
            ticket: Some(TicketId(3)),
            ..check()
        },
        3,
    );
    let urgent = waiting(
        &slots,
        "urgent",
        Need {
            level: Priority::Urgent,
            ticket: Some(TicketId(4)),
            ..run()
        },
        4,
    );
    let fix = waiting(
        &slots,
        "fix",
        Need {
            fix: true,
            ticket: Some(TicketId(5)),
            ..check()
        },
        5,
    );
    slots.free_key("occupied");
    assert_eq!(fix.join().unwrap(), Ok(1));
    slots.free_key("fix");
    assert_eq!(urgent.join().unwrap(), Ok(1));
    slots.free_key("urgent");
    assert_eq!(marked.join().unwrap(), Ok(1));
    slots.free_key("marked");
    assert_eq!(merge.join().unwrap(), Ok(1));
    slots.free_key("merge");
    assert_eq!(ordinary.join().unwrap(), Ok(1));
}

/// Urgent checks use first wait even when a later one is a merge check.
#[test]
fn urgent_builds_keep_first_wait_order() {
    let (slots, clock) = timed(1);
    slots.reserve("occupied", None);
    let urgent = Need {
        level: Priority::Urgent,
        ..check()
    };
    let merge = Need {
        first: true,
        ticket: Some(TicketId(2)),
        ..urgent.clone()
    };
    assert!(ask(&slots, "older", &urgent).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "merge", &merge).is_err());
    slots.free_key("occupied");
    assert!(ask(&slots, "merge", &merge).is_err());
    assert_eq!(ask(&slots, "older", &urgent), Ok(1));
}

/// Retained checks in one tier reserve memory in first-wait order, not by
/// whether they are merge checks.
#[test]
fn retained_priority_checks_reserve_memory_in_first_wait_order() {
    for fix in [false, true] {
        let (slots, clock) = timed(2);
        slots.set_gauges(Some(reading(13_000, 100)));
        slots.reserve("occupied-1", None);
        slots.reserve("occupied-2", None);
        let older = Need {
            mem_mb: 8_000,
            fix,
            level: Priority::Urgent,
            ..check()
        };
        let newer = Need {
            ticket: Some(TicketId(2)),
            mem_mb: 4_000,
            first: true,
            ..older.clone()
        };
        let ordinary = Need {
            ticket: Some(TicketId(3)),
            mem_mb: 3_000,
            ..check()
        };
        assert!(ask(&slots, "older", &older).is_err());
        clock.advance(Duration::from_secs(1));
        assert!(ask(&slots, "newer", &newer).is_err());
        slots.free_key("occupied-1");
        slots.free_key("occupied-2");
        let held = ask(&slots, "ordinary", &ordinary).unwrap_err();
        assert_eq!(
            held,
            HeldBack::Urgent {
                ticket: Some(TicketId(1))
            }
        );
        assert_eq!(ask(&slots, "older", &older), Ok(1));
    }
}

/// A retained urgent check explains why a lower-ranked build waits.
#[test]
fn urgent_wait_has_a_distinct_cause() {
    let (slots, clock) = timed(1);
    slots.reserve("occupied", None);
    assert!(ask(&slots, "ordinary", &check()).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(
        ask(
            &slots,
            "urgent",
            &Need {
                level: Priority::Urgent,
                ..check()
            }
        )
        .is_err()
    );
    slots.free_key("occupied");
    let held = ask(&slots, "ordinary", &check()).unwrap_err();
    assert_eq!(held.cause(), "urgent");
    assert!(held.to_string().contains("urgent ticket"));
}

/// An urgent build that exceeds its repo ceiling leaves a slot for others.
#[test]
fn urgent_build_that_does_not_fit_does_not_block() {
    let slots = Arc::new(BuildSlots::new(2));
    slots.reserve_with("occupied", None, need("large", 0, 0));
    let urgent = Need {
        level: Priority::Urgent,
        builds: Some(1),
        ..need("large", 0, 0)
    };
    let waiting_slots = slots.clone();
    let waiter = std::thread::spawn(move || {
        waiting_slots.take("urgent", Duration::from_millis(200), &urgent)
    });
    slots.until_queued(1);
    assert_eq!(ask(&slots, "other", &check()), Ok(2));
    assert!(waiter.join().unwrap().is_err());
}

const QUEUED: Result<u32, HeldBack> = Err(HeldBack::Queued {
    ticket: Some(TicketId(1)),
});

/// Both wait while the slot is held. The older's look at the freed slot is
/// stopped until the later has looked and been refused.
#[test]
fn of_two_equal_builds_waiting_the_earlier_gets_the_slot_the_later_polls_for_first() {
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    let slots = Arc::new(BuildSlots::new(1));
    slots.reserve("x", None);
    let freed = Arc::new(AtomicBool::new(false));
    let (go, stopped) = mpsc::channel::<()>();
    let older = {
        let (slots, freed) = (slots.clone(), freed.clone());
        std::thread::spawn(move || {
            // Read before each try for a free slot, outside the slots' lock.
            let mut passed = false;
            let mut fix_now = |_: &Need| {
                if freed.load(Ordering::SeqCst) && !passed {
                    stopped.recv().unwrap();
                    passed = true;
                }
                false
            };
            slots.take_refreshing(
                "older",
                FOREVER,
                &check(),
                &|_| {},
                &mut || false,
                &mut fix_now,
            )
        })
    };
    slots.until_queued(1);
    let (tell, told) = mpsc::channel();
    let later = {
        let slots = slots.clone();
        std::thread::spawn(move || {
            let noted = |why: &HeldBack| tell.send(Err(why.clone())).unwrap();
            let got = slots.take_noting("later", FOREVER, &check(), &noted);
            let _ = tell.send(got.clone());
            got
        })
    };
    slots.until_queued(2);
    assert_eq!(told.recv().unwrap(), Err(HeldBack::Full));
    freed.store(true, Ordering::SeqCst);
    slots.free_key("x");
    assert_eq!(told.recv().unwrap(), QUEUED);
    go.send(()).unwrap();
    assert_eq!(older.join().unwrap(), Ok(1));
    slots.free_key("older");
    assert_eq!(later.join().unwrap(), Ok(1));
}

#[test]
fn an_absent_check_holds_a_slot_for_at_most_fifteen_seconds_after_wake() {
    for retry in [0, 10, 15, 60] {
        let (slots, clock) = timed(1);
        slots.reserve("running", None);
        let absent = of(
            1,
            Need {
                retry_secs: retry,
                ..check()
            },
        );
        let asking = of(2, check());
        assert_eq!(ask(&slots, "absent", &absent), Err(HeldBack::Full));
        clock.advance(Duration::from_secs(1));
        assert_eq!(ask(&slots, "asking", &asking), Err(HeldBack::Full));
        slots.free_key("running");
        assert_eq!(
            ask(&slots, "asking", &asking),
            Err(HeldBack::Queued {
                ticket: Some(TicketId(1))
            })
        );
        clock.advance(Duration::from_secs(15));
        assert_eq!(ask(&slots, "asking", &asking), Ok(1), "retry={retry}");
    }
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
fn a_withdrawn_wait_leaves_the_queue_and_the_others_keep_their_order() {
    let slots = Arc::new(BuildSlots::new(1));
    slots.reserve("x", None);
    let first = waiting(&slots, "first", check(), 1);
    let stopped = waiting(&slots, "stopped", check(), 2);
    let last = waiting(&slots, "last", check(), 3);
    slots.withdraw("stopped");
    assert_eq!(stopped.join().unwrap(), Err(HeldBack::Stopped));
    assert_eq!(ask(&slots, "stopped", &check()), Err(HeldBack::Stopped));
    slots.free_key("x");
    assert_eq!(first.join().unwrap(), Ok(1));
    slots.free_key("first");
    assert_eq!(last.join().unwrap(), Ok(1));
    slots.free_key("last");
    assert_eq!(ask(&slots, "stopped", &check()), Err(HeldBack::Stopped));
}

/// Slots made after the stop, as by a restart, know nothing of it: the gate
/// reads it from the record before the key queues (t-1533).
#[test]
fn a_check_stopped_before_its_slots_were_made_neither_queues_nor_gets_a_slot() {
    let (store, _) = store();
    let id = ticket(&store, "t", &[]).id;
    store.claim(id, HOLDER, LEASE).unwrap();
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store.new_job(run, id, JobKind::Check).unwrap();
    let stop = serde_json::json!({"job": job.id.0, "by": "surveyor"});
    store.append_event(id, "job.stopped", &stop).unwrap();
    let check_job = JobSpec {
        ticket: id,
        ..spec(JobKind::Check)
    };
    let jobs = Held::default();
    let refused = |slots: &BuildSlots| {
        // It asks once and does not wait, so a queued ask answers too.
        let started = gate(&jobs, slots, &store, Duration::ZERO).start(&job.key, &check_job);
        match started {
            Err(PortError::Failed { message, .. }) => {
                assert!(message.contains("was stopped"), "{message}");
            }
            other => panic!("{other:?}"),
        }
    };

    let slots = BuildSlots::new(1);
    slots.reserve("x", None);
    refused(&slots);
    // It kept no place: the freed slot is the next build's.
    slots.free_key("x");
    assert_eq!(ask(&slots, "later", &check()), Ok(1));
    slots.free_key("later");
    refused(&slots);
    assert_eq!(slots.in_use(), 0);

    // A slot a restart kept for it goes back.
    let slots = BuildSlots::new(1);
    slots.reserve(&job.key, None);
    refused(&slots);
    assert_eq!(slots.in_use(), 0);
    assert!(jobs.slots.lock().unwrap().is_empty());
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
fn an_ineligible_queued_merge_check_does_not_hold_a_free_slot() {
    let slots = Arc::new(BuildSlots::new(2));
    let limited = Need {
        builds: Some(1),
        ..need("limited", 0, 0)
    };
    slots.reserve_with("holder", None, limited.clone());
    let merge = Need {
        first: true,
        ..limited
    };
    let waiter = waiting(&slots, "merge", merge, 1);
    let result = ask(&slots, "other", &need("other", 0, 0));
    slots.withdraw("merge");
    waiter.join().unwrap().unwrap_err();
    assert_eq!(result, Ok(2));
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
    clock.advance(Duration::from_secs(100));
    assert!(ask(&slots, "older-check", &of(2, check())).is_err());
    let again = waiting(&slots, "j.slot.2", run(), 1);
    slots.free_key("x");
    assert!(ask(&slots, "older-check", &of(2, check())).is_err());
    assert_eq!(again.join().unwrap(), Ok(1));

    // At once, too: yardd is not told that a run is over.
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "j.slot.1", &run()).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "check", &check()).is_err());
    slots.free_key("x");
    // The check ranks behind the job's place, which keeps no slot free.
    assert_eq!(ask(&slots, "j.slot.2", &run()), Ok(1));
}

#[test]
fn a_ticket_resuming_in_a_new_job_keeps_its_first_unserved_slot_wait() {
    let (slots, clock) = timed(1);
    slots.reserve("holder", None);
    let older = Need {
        ticket: Some(TicketId(1)),
        ..run()
    };
    let later = Need {
        ticket: Some(TicketId(2)),
        ..check()
    };
    assert_eq!(ask(&slots, "old-job.slot.1", &older), Err(HeldBack::Full));
    clock.advance(Duration::from_secs(1));
    assert_eq!(ask(&slots, "later-check", &later), Err(HeldBack::Full));
    clock.advance(Duration::from_secs(1));
    slots.free_key("holder");
    assert_eq!(ask(&slots, "new-job.slot.1", &older), Ok(1));
}

/// A run that names no ticket has its job's place alone.
#[test]
fn a_jobs_place_ends_five_minutes_after_its_last_ask() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    let run = Need {
        ticket: None,
        ..run()
    };
    assert!(ask(&slots, "j.slot.1", &run).is_err());
    clock.advance(Duration::from_secs(300));
    assert!(ask(&slots, "check", &of(2, check())).is_err());
    clock.advance(Duration::from_secs(1));
    slots.free_key("x");
    assert_eq!(
        ask(&slots, "j.slot.2", &run),
        Err(HeldBack::Queued {
            ticket: Some(TicketId(2))
        })
    );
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
    let first = waiting(&slots, "j.slot.1", run(), 1);
    assert!(ask(&slots, "j.slot.2", &run()).is_err());
    slots.free_key("x");
    assert!(ask(&slots, "j.slot.2", &run()).is_err());
    assert_eq!(first.join().unwrap(), Ok(1));
    // Served, the job's place is over: the second is behind the check.
    assert_eq!(slots.claim("j.slot.1", None), Ok(true));
    slots.free_key("j.slot.1");
    assert_eq!(ask(&slots, "j.slot.2", &run()), QUEUED);
}

/// yardd cannot tell a late run from one that is over: a second run has the
/// job's place only while the first does not ask, however long that is.
#[test]
fn a_run_late_to_ask_has_its_place_back_from_a_second_run() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "j.slot.1", &run()).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "check", &check()).is_err());
    clock.advance(Duration::from_secs(60));
    assert!(ask(&slots, "j.slot.2", &run()).is_err());
    let first = waiting(&slots, "j.slot.1", run(), 1);
    slots.free_key("x");
    assert!(ask(&slots, "j.slot.2", &run()).is_err());
    assert_eq!(first.join().unwrap(), Ok(1));
    // The job's place ended with that slot: the second is behind the check.
    assert_eq!(slots.claim("j.slot.1", None), Ok(true));
    slots.free_key("j.slot.1");
    assert_eq!(ask(&slots, "j.slot.2", &run()), QUEUED);
}

/// A slot the second run got meanwhile does not cost the late first its
/// place, and leaves none for a third.
#[test]
fn a_late_run_keeps_its_place_though_a_second_run_was_served() {
    let served = || {
        let (slots, clock) = timed(1);
        slots.reserve("x", None);
        assert!(ask(&slots, "j.slot.1", &run()).is_err());
        clock.advance(Duration::from_secs(1));
        assert!(ask(&slots, "check", &check()).is_err());
        clock.advance(Duration::from_secs(10));
        slots.free_key("x");
        assert_eq!(ask(&slots, "j.slot.2", &run()), Ok(1));
        assert_eq!(slots.claim("j.slot.2", None), Ok(true));
        slots.free_key("j.slot.2");
        slots
    };
    assert_eq!(ask(&served(), "j.slot.1", &run()), Ok(1));
    assert_eq!(ask(&served(), "j.slot.3", &run()), QUEUED);
}

/// A slot that came after the run's cap goes back unclaimed: the job was not
/// served, and its rerun has the place.
#[test]
fn a_slot_given_back_unclaimed_does_not_end_the_jobs_place() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "j.slot.1", &run()).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "check", &check()).is_err());
    slots.free_key("x");
    assert_eq!(ask(&slots, "j.slot.1", &run()), Ok(1));
    slots.free_key("j.slot.1");
    assert_eq!(ask(&slots, "j.slot.2", &run()), Ok(1));
}

/// The place lasts while the job asks, whichever of its runs did.
#[test]
fn a_jobs_place_outlasts_five_minutes_of_reruns() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "j.slot.1", &run()).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "check", &check()).is_err());
    clock.advance(Duration::from_secs(200));
    assert!(ask(&slots, "j.slot.2", &run()).is_err());
    clock.advance(Duration::from_secs(200));
    // The check is back, so it is in the order and not only absent.
    assert!(ask(&slots, "check", &check()).is_err());
    slots.free_key("x");
    assert_eq!(ask(&slots, "j.slot.3", &run()), Ok(1));
}

/// An absent check's rank is read again as a waiting build's is: main turned
/// green, or its mark was removed, while it was away.
#[test]
fn an_absent_check_loses_a_rank_its_ticket_no_longer_has() {
    let fix = Need {
        fix: true,
        ..check()
    };
    let marked = Need {
        marked: true,
        ..check()
    };
    for (absent, later) in [
        (
            fix,
            Need {
                first: true,
                ..check()
            },
        ),
        (marked, check()),
    ] {
        let ask_later = |still: bool| {
            let (slots, clock) = timed(1);
            slots.reserve("x", None);
            // The later build began first, so only the rank is in its way.
            assert!(ask(&slots, "later", &later).is_err());
            clock.advance(Duration::from_secs(1));
            assert!(ask(&slots, "absent", &absent).is_err());
            slots.free_key("x");
            slots.take_refreshing_marked(
                "later",
                Duration::ZERO,
                &later,
                &|_| {},
                &mut || false,
                &mut |asked| asked.fix && still,
                &mut |asked| Some((asked.marked && still, asked.level)),
            )
        };
        assert_eq!(ask_later(true), QUEUED);
        assert_eq!(ask_later(false), Ok(1));
    }
}

/// A ledger that answers only with ticket 1's count of parks, unparks and
/// closes, and of the times it left the merge step.
#[derive(Default)]
struct Stops(std::sync::atomic::AtomicI64, std::sync::atomic::AtomicI64);
impl HoldLedger for Stops {
    fn kept(&self, _: &crate::store::SlotHold) -> Result<(), String> {
        Ok(())
    }
    fn claimed(&self, _: &str, _: Option<u32>) -> Result<(), String> {
        Ok(())
    }
    fn dropped(&self, _: &str) {}
    fn stops(&self, ticket: TicketId) -> Option<i64> {
        (ticket == TicketId(1)).then(|| self.0.load(Ordering::SeqCst))
    }
    fn left_merge(&self, ticket: TicketId) -> Option<i64> {
        (ticket == TicketId(1)).then(|| self.1.load(Ordering::SeqCst))
    }
}

/// `need` as ticket `id`'s.
fn of(id: i64, need: Need) -> Need {
    Need {
        ticket: Some(TicketId(id)),
        ..need
    }
}

/// Ticket 1 waits, its job ends, and `between` happens; ticket 2 asks, and
/// ticket 1 asks again from a new job: what it is told as the slot is free.
fn back_after(
    between: impl FnOnce(&BuildSlots, &Stops),
) -> (Arc<BuildSlots>, Result<u32, HeldBack>) {
    let (slots, clock) = timed(1);
    let stops = Arc::new(Stops::default());
    slots.keep_in("lane-host", stops.clone());
    slots.reserve("x", None);
    assert!(ask(&slots, "old.slot.1", &of(1, run())).is_err());
    clock.advance(Duration::from_secs(1));
    between(&slots, &stops);
    assert!(ask(&slots, "other", &of(2, check())).is_err());
    clock.advance(Duration::from_secs(600));
    assert!(ask(&slots, "other", &of(2, check())).is_err());
    slots.free_key("x");
    let got = ask(&slots, "new.slot.1", &of(1, run()));
    (slots, got)
}

#[test]
fn a_tickets_place_outlasts_five_minutes_and_ends_when_it_parks_or_closes() {
    assert_eq!(back_after(|_, _| {}).1, Ok(1));
    let parked = back_after(|_, stops| {
        stops.0.fetch_add(1, Ordering::SeqCst);
    });
    assert!(matches!(parked.1, Err(HeldBack::Queued { .. })));
}

#[test]
fn a_tickets_place_ends_when_its_guard_claims_a_slot() {
    let (slots, got) = back_after(|_, _| {});
    assert_eq!(got, Ok(1));
    assert_eq!(slots.claim("new.slot.1", None), Ok(true));
    slots.free_key("new.slot.1");
    slots.reserve("y", None);
    assert!(ask(&slots, "other", &of(2, check())).is_err());
    slots.free_key("y");
    assert!(matches!(
        ask(&slots, "next.slot.1", &of(1, run())),
        Err(HeldBack::Queued { .. })
    ));
}

/// Every freed slot has new arrivals asking first; the ticket that began to
/// wait before them gets the next one it asks for.
#[test]
fn under_sustained_arrivals_a_returning_ticket_gets_the_next_freed_slot() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "old.slot.1", &of(1, run())).is_err());
    for n in 0..20 {
        clock.advance(Duration::from_secs(30));
        let key = format!("later-{n}");
        assert!(ask(&slots, &key, &of(2 + n, check())).is_err());
    }
    let again = waiting(&slots, "new.slot.1", of(1, run()), 1);
    slots.free_key("x");
    assert!(ask(&slots, "newest", &of(30, check())).is_err());
    assert_eq!(again.join().unwrap(), Ok(1));
}

/// A run that began to wait before the ticket's claim asks again after it: the
/// ticket's new place begins at that ask, not at the run's first.
#[test]
fn a_late_run_after_a_claim_begins_the_tickets_place_anew() {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(ask(&slots, "j.slot.1", &of(1, run())).is_err());
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "other", &of(2, check())).is_err());
    slots.free_key("x");
    assert_eq!(ask(&slots, "j.slot.2", &of(1, run())), Ok(1));
    assert_eq!(slots.claim("j.slot.2", None), Ok(true));
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "j.slot.1", &of(1, run())).is_err());
    assert!(ask(&slots, "other", &of(2, check())).is_err());
    slots.free_key("j.slot.2");
    assert!(matches!(
        ask(&slots, "k.slot.1", &of(1, run())),
        Err(HeldBack::Queued {
            ticket: Some(TicketId(2))
        })
    ));
}

/// The guard names its command's pid after a second run of the ticket began to
/// wait: that run's wait is still the ticket's place.
#[test]
fn naming_the_pid_of_a_claimed_slot_keeps_a_place_begun_since() {
    let (slots, clock) = timed(1);
    assert_eq!(ask(&slots, "a.slot.1", &of(1, run())), Ok(1));
    assert_eq!(slots.claim("a.slot.1", None), Ok(true));
    assert!(ask(&slots, "b.slot.1", &of(1, run())).is_err());
    assert_eq!(slots.claim("a.slot.1", Some(42)), Ok(true));
    clock.advance(Duration::from_secs(1));
    assert!(ask(&slots, "other", &of(2, check())).is_err());
    clock.advance(Duration::from_secs(600));
    assert!(ask(&slots, "other", &of(2, check())).is_err());
    slots.free_key("a.slot.1");
    assert_eq!(ask(&slots, "c.slot.1", &of(1, run())), Ok(1));
}

/// One slot, held, that ticket 1 waits for with no job, then freed.
fn freed_for_ticket_1() -> (Arc<BuildSlots>, Arc<FakeClock>) {
    let (slots, clock) = timed(1);
    slots.reserve("x", None);
    assert!(!slots.keep_for(TicketId(1), &of(1, check())));
    slots.end_pass(TicketId(1));
    clock.advance(Duration::from_secs(1));
    slots.free_key("x");
    (slots, clock)
}

/// The same, with the slot kept and the ticket's job started.
fn kept_for_job() -> (Arc<BuildSlots>, Arc<FakeClock>) {
    let (slots, clock) = freed_for_ticket_1();
    assert!(slots.keep_for(TicketId(1), &of(1, check())));
    slots.keep_until(TicketId(1), "job");
    (slots, clock)
}

/// A later build asks before the ticket's pass, and again before its job's
/// command: the ticket's job gets the slot (t-2493).
#[test]
fn a_kept_slot_goes_to_its_tickets_job_though_a_later_build_asks_first() {
    let (slots, _) = freed_for_ticket_1();
    assert_eq!(ask(&slots, "later", &of(2, check())), QUEUED);
    assert!(slots.keep_for(TicketId(1), &of(1, check())));
    slots.keep_until(TicketId(1), "job");
    assert_eq!(ask(&slots, "later", &of(2, check())), QUEUED);
    assert_eq!(ask(&slots, "job.slot.1", &of(1, run())), Ok(1));
}

#[test]
fn a_kept_slot_not_asked_for_in_five_minutes_goes_on_and_the_place_stays() {
    let (slots, clock) = kept_for_job();
    clock.advance(Duration::from_secs(299));
    assert_eq!(ask(&slots, "later", &of(2, check())), QUEUED);
    clock.advance(Duration::from_secs(1));
    assert_eq!(ask(&slots, "later", &of(2, check())), Ok(1));
    assert!(ask(&slots, "other", &of(3, check())).is_err());
    clock.advance(Duration::from_secs(1));
    let late = waiting(&slots, "job.slot.1", of(1, run()), 1);
    slots.free_key("later");
    assert!(ask(&slots, "newest", &of(4, check())).is_err());
    assert!(ask(&slots, "other", &of(3, check())).is_err());
    assert_eq!(late.join().unwrap(), Ok(1));
}

/// The job ends without a build, or the pass ends without a job.
#[test]
fn a_kept_slot_is_free_once_its_job_or_its_pass_ends() {
    let (slots, _) = kept_for_job();
    slots.free_key("job");
    assert_eq!(ask(&slots, "later", &of(2, check())), Ok(1));

    let (slots, _) = freed_for_ticket_1();
    assert!(slots.keep_for(TicketId(1), &of(1, check())));
    slots.end_pass(TicketId(1));
    slots.retain_seekers(|_| false);
    assert_eq!(ask(&slots, "later", &of(2, check())), Ok(1));
}

/// Urgent builds may take a lower-ranked kept slot; a merge check may not
/// take one kept for an urgent ticket, but a red-main fix may.
#[test]
fn urgent_and_kept_slots_follow_priority() {
    let (slots, _) = kept_for_job();
    let urgent = Need {
        level: Priority::Urgent,
        ..of(2, run())
    };
    assert_eq!(ask(&slots, "urgent", &urgent), Ok(1));
    assert_eq!(slots.kept(), None);

    let (slots, _) = timed(1);
    let urgent = Need {
        level: Priority::Urgent,
        ..of(1, check())
    };
    assert!(slots.keep_for(TicketId(1), &urgent));
    slots.keep_until(TicketId(1), "job");
    let merge = Need {
        first: true,
        ..of(2, check())
    };
    assert!(ask(&slots, "merge", &merge).is_err());
    assert!(!slots.keep_for(TicketId(2), &merge));
    let fix = Need {
        fix: true,
        ..of(3, check())
    };
    assert!(slots.keep_for(TicketId(3), &fix));
}

#[test]
fn a_merge_check_takes_a_kept_slot_no_command_has_claimed() {
    let (slots, _) = kept_for_job();
    let merge = Need {
        first: true,
        ..of(3, check())
    };
    assert_eq!(ask(&slots, "merge", &merge), Ok(1));
    assert_eq!(slots.kept(), None);
    assert!(ask(&slots, "job.slot.1", &of(1, run())).is_err());
}

/// A marked waiting ticket retains its turn over an unmarked merge check,
/// including when the two would compete for the host's memory.
#[test]
fn a_marked_seeker_goes_before_an_unmarked_merge_seeker() {
    for cap in [1, 2] {
        let (slots, clock) = timed(cap);
        slots.set_gauges(Some(reading(13_000, 100)));
        slots.reserve("occupied-1", None);
        if cap == 2 {
            slots.reserve("occupied-2", None);
        }
        let marked = Need {
            marked: true,
            mem_mb: 8_000,
            ..of(1, check())
        };
        let merge = Need {
            first: true,
            mem_mb: 4_000,
            ..of(2, check())
        };
        assert!(!slots.keep_for(TicketId(1), &marked));
        slots.end_pass(TicketId(1));
        clock.advance(Duration::from_secs(1));
        assert!(!slots.keep_for(TicketId(2), &merge));
        slots.end_pass(TicketId(2));
        clock.advance(Duration::from_secs(1));
        slots.free_key("occupied-1");
        if cap == 2 {
            slots.free_key("occupied-2");
        }
        let later = Need {
            first: true,
            mem_mb: 4_000,
            ..of(3, check())
        };
        assert_eq!(ask(&slots, "later", &later), QUEUED);
        assert!(slots.keep_for(TicketId(1), &marked));
    }
}

/// One slot is kept at a time, so the second ticket goes on once the first's
/// job has claimed its slot, whichever's pass comes first.
#[test]
fn two_waiting_tickets_take_two_free_slots_in_turn() {
    let (slots, clock) = timed(2);
    slots.reserve("x", None);
    slots.reserve("y", None);
    let keep = |id| slots.keep_for(TicketId(id), &of(id, check()));
    for id in [1, 2] {
        assert!(!keep(id));
        slots.end_pass(TicketId(id));
        clock.advance(Duration::from_secs(1));
    }
    slots.free_key("x");
    slots.free_key("y");
    assert!(keep(2));
    assert!(!keep(1));
    for (id, key) in [(2, "b"), (1, "a")] {
        assert!(keep(id));
        slots.keep_until(TicketId(id), key);
        let key = format!("{key}.slot.1");
        assert!(ask(&slots, &key, &of(id, run())).is_ok());
        assert_eq!(slots.claim(&key, None), Ok(true));
    }
}

/// t-2804: a merge check that has its slot keeps its ticket's place, but no
/// longer counts in the host's queue.
#[test]
fn a_granted_merge_check_is_not_in_the_waiting_queue() {
    let (slots, _) = timed(1);
    slots.reserve("busy", None);
    let merge = Need {
        first: true,
        ..of(1, check())
    };
    assert!(ask(&slots, "merge", &merge).is_err());
    assert_eq!(slots.waiting_tickets().0, [TicketId(1)].into());
    slots.free_key("busy");
    assert!(ask(&slots, "merge", &merge).is_ok());
    assert_eq!(slots.waiting_tickets().0, [].into());
}

/// The gate's own path, from the pass that asks to the started job: a full
/// job pool keeps no build slot, and a kept one has 5 minutes from the start.
#[test]
fn the_gate_keeps_a_slot_for_a_ticket_whose_job_can_start() {
    let jobs = Held::default();
    let slots = BuildSlots::new(1);
    slots.set_job_caps(Some(1), Some(1));
    let (store, _) = store();
    let id = ticket(&store, "t", &[]).id;
    store.claim(id, HOLDER, LEASE).unwrap();
    let gate = Gated {
        need: &|ticket| of(ticket.0, check()),
        ..gate(&jobs, &slots, &store, FOREVER)
    };
    let host = HOLDER.strip_prefix("run@").unwrap_or(HOLDER);
    let other = JobAsk {
        ticket: None,
        repo: "example/other".to_string(),
        fix: false,
    };
    slots.reserve_job("other", None, other);
    let build = JobSpec {
        ticket: id,
        ..spec(JobKind::Build)
    };
    assert_eq!(gate.keep_slot(host, &build), Some(false));
    assert_eq!(slots.kept(), None);
    slots.free_key("other");
    assert_eq!(gate.keep_slot(host, &build), Some(true));
    assert_eq!(slots.kept(), Some((id, None)));
    gate.start("job", &build).unwrap();
    assert!(matches!(slots.kept(), Some((on, Some(_))) if on == id));
    assert_eq!(gate.keep_slot("elsewhere", &build), None);
}

/// The job pool fills after a waiting ticket asked: the next build has the
/// freed slot at once, and the ticket keeps its place (t-2493).
#[test]
fn a_full_job_pool_holds_no_freed_slot_for_a_waiting_ticket() {
    let (slots, clock) = timed(1);
    slots.set_job_caps(Some(1), Some(1));
    slots.reserve("x", None);
    let need = Need {
        takes_job: true,
        ..of(1, check())
    };
    assert!(!slots.keep_for(TicketId(1), &need));
    slots.end_pass(TicketId(1));
    clock.advance(Duration::from_secs(1));
    slots.free_key("x");
    assert_eq!(ask(&slots, "later", &of(2, check())), QUEUED);
    let other = JobAsk {
        ticket: None,
        repo: "example/other".to_string(),
        fix: false,
    };
    slots.reserve_job("other", None, other);
    assert_eq!(ask(&slots, "later", &of(2, check())), Ok(1));
}

/// A waiting red main's fix, and a waiting merge check, take the slot kept
/// for an ordinary job when their own pass asks through the gate (t-2493).
#[test]
fn a_waiting_fix_or_merge_check_takes_a_kept_slot() {
    for (fix, command) in [(true, None), (false, Some(CheckCommand::new("true")))] {
        let jobs = Held::default();
        let slots = BuildSlots::new(1);
        let (store, _) = store();
        let ordinary = ticket(&store, "ordinary", &[]).id;
        let ahead = ticket(&store, "ahead", &[]).id;
        let need = |id: TicketId| Need {
            fix: fix && id == ahead,
            ..of(id.0, check())
        };
        let gate = Gated {
            need: &need,
            ..gate(&jobs, &slots, &store, FOREVER)
        };
        let host = HOLDER.strip_prefix("run@").unwrap_or(HOLDER);
        let waits = |ticket, kind, command| JobSpec {
            ticket,
            command,
            ..spec(kind)
        };
        let build = waits(ordinary, JobKind::Build, None);
        assert_eq!(gate.keep_slot(host, &build), Some(true));
        let kind = match command {
            Some(_) => JobKind::Check,
            None => JobKind::Fix,
        };
        assert_eq!(
            gate.keep_slot(host, &waits(ahead, kind, command)),
            Some(true)
        );
        assert_eq!(slots.kept(), Some((ahead, None)));
        assert_eq!(gate.keep_slot(host, &build), Some(false));
    }
}

/// Waits carried here from before the clock's zero rank by their ages, not
/// by who asks first.
#[test]
fn carried_waits_older_than_the_clock_rank_by_their_ages() {
    let (slots, _clock) = timed(1);
    slots.reserve("holder", None);
    let hours = |count: u64| Duration::from_secs(count * 3600);
    let younger = Need {
        ticket: Some(TicketId(1)),
        ..check()
    };
    let older = Need {
        ticket: Some(TicketId(2)),
        ..check()
    };
    slots.carry_ticket_place(TicketId(1), hours(200_000));
    slots.carry_ticket_place(TicketId(2), hours(400_000));
    assert_eq!(ask(&slots, "younger", &younger), Err(HeldBack::Full));
    assert_eq!(ask(&slots, "older", &older), Err(HeldBack::Full));
    assert_eq!(slots.ticket_wait_age(TicketId(2)), Some(hours(400_000)));
    slots.free_key("holder");
    assert!(ask(&slots, "younger", &younger).is_err());
    assert_eq!(ask(&slots, "older", &older), Ok(1));
}

/// A check that ended gives its build slot back with no pass reading it, so
/// an earlier ticket's check starts; the ended check's result is still read
/// (t-2753).
#[test]
fn an_ended_unread_check_frees_its_build_slot() {
    let jobs = Held::default();
    let slots = BuildSlots::new(1);
    let (store, _) = store();
    let earlier = ticket(&store, "earlier", &[]).id;
    let later = ticket(&store, "later", &[]).id;
    for id in [earlier, later] {
        store.claim(id, HOLDER, LEASE).unwrap();
    }
    let gate = gate(&jobs, &slots, &store, Duration::ZERO);
    let check = |ticket| JobSpec {
        ticket,
        command: Some(CheckCommand::new("true")),
        ..spec(JobKind::Check)
    };
    let unread = gate.start("later.check", &check(later)).unwrap();
    let free = || {
        slots
            .free_ended_check(&jobs, "later.check", &unread)
            .unwrap()
    };

    free();
    assert!(slots.holds_build("later.check"), "it still runs");
    assert!(gate.start("earlier.check", &check(earlier)).is_err());

    jobs.end("later.check");
    free();
    gate.start("earlier.check", &check(earlier)).unwrap();
    assert_eq!(gate.wait(&unread).unwrap(), JobState::Succeeded);
    assert!(slots.holds_build("earlier.check"));
}
