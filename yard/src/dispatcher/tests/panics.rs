//! Passes that panic or park, admission and the state lock, and the brake's
//! median.

use super::*;

/// Every pass panics; main is green.
struct Panicking;

impl Lanes for Panicking {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        panic!("a pass that panics");
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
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

#[test]
fn a_pass_that_panics_stops_counting_its_ticket_as_running() {
    let (config, _dir) = config("pass-panics");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let id = ticket(
        &Store::open(&config.database, clock.clone()).unwrap(),
        "a",
        &[],
    )
    .id;
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock, Arc::new(Panicking), shared.clone()).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();

    let state = shared.lock();
    assert!(!state.running.contains(&id));
    let wait = Duration::from_secs(config.service.wait_secs);
    assert_eq!(state.not_before.get(&id), Some(&wait));
}

#[test]
fn a_pass_that_panics_every_time_parks_after_three() {
    let (config, _dir) = config("panics-park");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let shared = Shared::new(1);
    for _ in 0..MAX_ERRORS {
        shared.lock().running.insert(id);
        assert!(matches!(
            pass(&Panicking, &shared, &clock, &config, id),
            Err(ConductorError::Panicked(_))
        ));
    }
    let parks = store.events(id).unwrap();
    let park = parks.last().unwrap();
    assert_eq!(park.name, "parked");
    assert_eq!(park.payload["reason"], "pass_failed");
    let seen = park.payload["seen"].as_str().unwrap();
    assert!(seen.contains("a pass that panics"), "seen: {seen}");
    assert!(!shared.lock().running.contains(&id));
}

/// Every pass ends in a park; main is green.
struct Parking;

impl Lanes for Parking {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        Ok(Report {
            outcome: Outcome::Park(ParkReport {
                step: Step::Build,
                reason: ParkReason::JobFailed,
                seen: String::new(),
                logs: Vec::new(),
            }),
            alerts: Vec::new(),
        })
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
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

/// A ticket whose job was refused a job slot waits for one until its next
/// pass ends without asking again: a pass that parks it ends the wait, so
/// it keeps no slot from a ticket that will ask (D-340-2).
#[test]
fn a_pass_that_parks_ends_its_tickets_wait_for_a_job_slot() {
    use crate::service::gate::{JobAsk, Rank};
    let (config, _dir) = config("park-ends-job-wait");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let shared = Shared::new(1);
    shared.lock().on_host.insert(id, "lane-host".to_string());
    let slots = shared.slots("lane-host");
    slots.set_job_caps(Some(1), Some(1));
    slots.reserve_job(
        "x",
        None,
        JobAsk {
            ticket: None,
            repo: "example/other".to_string(),
            fix: false,
        },
    );
    let ask = JobAsk {
        ticket: Some(id),
        repo: "example/widgets".to_string(),
        fix: false,
    };
    let rank = Rank {
        level: crate::types::Priority::Normal,
        not_fix: true,
        fixes_main_at: None,
        urgent_at: None,
        unmarked: true,
        unclaimed: false,
        claimed_at: None,
        ticket: id,
    };
    // The job was refused in a pass that ends as a wait: the place is kept.
    assert!(
        slots
            .take_job("k", &ask, rank, &Default::default())
            .is_err()
    );
    slots.end_pass(id);
    assert_eq!(slots.job_waiting(), vec![id]);
    // The next pass parks the ticket without asking.
    shared.lock().running.insert(id);
    pass(&Parking, &shared, &clock, &config, id).unwrap();
    assert!(slots.job_waiting().is_empty());
}

/// A GitHub-limited pass cannot reserve the free slot for an earlier waiter,
/// even if that ticket asked for one before the pass finished.
#[test]
fn a_github_wait_releases_a_job_waiter() {
    use crate::service::gate::{JobAsk, Rank};
    let (config, _dir) = config("github-ends-job-wait");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    let shared = Shared::new(1);
    shared.lock().on_host.insert(first, "lane-host".to_string());
    let slots = shared.slots("lane-host");
    slots.set_job_caps(Some(1), Some(1));
    let ask = |id| JobAsk {
        ticket: Some(id),
        repo: "example/widgets".to_string(),
        fix: false,
    };
    let rank = |id| Rank {
        level: crate::types::Priority::Normal,
        not_fix: true,
        fixes_main_at: None,
        urgent_at: None,
        unmarked: true,
        unclaimed: false,
        claimed_at: None,
        ticket: id,
    };
    slots.reserve_job("full", None, ask(first));
    assert!(
        slots
            .take_job("first", &ask(first), rank(first), &Default::default())
            .is_err()
    );
    shared.lock().running.insert(first);
    pass(
        &Limited(Duration::from_secs(60)),
        &shared,
        &clock,
        &config,
        first,
    )
    .unwrap();
    slots.free_key("full");
    assert!(
        slots
            .take_job("second", &ask(second), rank(second), &Default::default())
            .is_ok()
    );
    slots.free_key("second");
    assert!(
        slots
            .take_job("first", &ask(first), rank(first), &Default::default())
            .is_ok()
    );
}

/// A pass whose model job is held at the build slot before its job slot.
struct BuildHeld;

impl Lanes for BuildHeld {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        shared.slots("lane-host").keep_job_waiter(id);
        Ok(Report {
            outcome: Outcome::Wait {
                step: Step::Build,
                on: Wait::Held(
                    Duration::from_secs(1),
                    crate::ports::HeldBy::BuildSlot {
                        cause: "full",
                        detail: "full".to_string(),
                    },
                ),
            },
            alerts: Vec::new(),
        })
    }
    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }
    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!()
    }
}

#[test]
fn a_build_slot_wait_preserves_the_job_waiter() {
    use crate::service::gate::{JobAsk, Rank};
    let (config, _dir) = config("build-slot-keeps-job-wait");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    let shared = Shared::new(1);
    shared.lock().on_host.insert(first, "lane-host".to_string());
    let slots = shared.slots("lane-host");
    slots.set_job_caps(Some(1), Some(1));
    let ask = |id| JobAsk {
        ticket: Some(id),
        repo: "example/widgets".to_string(),
        fix: false,
    };
    let rank = |id| Rank {
        level: crate::types::Priority::Normal,
        not_fix: true,
        fixes_main_at: None,
        urgent_at: None,
        unmarked: true,
        unclaimed: false,
        claimed_at: None,
        ticket: id,
    };
    slots.reserve_job("full", None, ask(first));
    assert!(
        slots
            .take_job("first", &ask(first), rank(first), &Default::default())
            .is_err()
    );
    slots.end_pass(first);
    shared.lock().running.insert(first);
    pass(&BuildHeld, &shared, &clock, &config, first).unwrap();
    slots.free_key("full");
    assert!(
        slots
            .take_job("second", &ask(second), rank(second), &Default::default())
            .is_err()
    );
    assert!(
        slots
            .take_job("first", &ask(first), rank(first), &Default::default())
            .is_ok()
    );
}

#[test]
fn recovering_build_slot_wait_preserves_job_waiter() {
    use crate::service::gate::{JobAsk, Rank};

    struct Recovering;
    impl Lanes for Recovering {
        fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
            shared.slots("lane-host").keep_job_waiter(id);
            Ok(Report {
                outcome: Outcome::Wait {
                    step: Step::Build,
                    on: Wait::BuildSlot("lane-host".to_string()),
                },
                alerts: Vec::new(),
            })
        }
        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }
        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!()
        }
    }

    let (config, _dir) = config("recovering-build-slot-job-wait");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    let shared = Shared::new(1);
    shared.lock().on_host.insert(first, "lane-host".to_string());
    let slots = shared.slots("lane-host");
    slots.set_job_caps(Some(1), Some(1));
    let ask = |id| JobAsk {
        ticket: Some(id),
        repo: "example/widgets".to_string(),
        fix: false,
    };
    let rank = |id| Rank {
        level: crate::types::Priority::Normal,
        not_fix: true,
        fixes_main_at: None,
        urgent_at: None,
        unmarked: true,
        unclaimed: false,
        claimed_at: None,
        ticket: id,
    };
    slots.reserve_job("full", None, ask(first));
    assert!(
        slots
            .take_job("first", &ask(first), rank(first), &Default::default())
            .is_err()
    );
    slots.end_pass(first);
    shared.lock().running.insert(first);
    pass(&Recovering, &shared, &clock, &config, first).unwrap();
    slots.free_key("full");
    assert!(
        slots
            .take_job("second", &ask(second), rank(second), &Default::default())
            .is_err(),
        "a later waiter must not take the recovering ticket's job slot"
    );
}

/// A clock that, once armed, blocks each read until the test lets it
/// go: a store call that waits on SQLite.
struct Stalling {
    armed: std::sync::atomic::AtomicBool,
    entered: Mutex<std::sync::mpsc::Sender<()>>,
    go: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Clock for Stalling {
    fn now(&self) -> Timestamp {
        if self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            let _ = self.entered.lock().unwrap().send(());
            let _ = self.go.lock().unwrap().recv();
        }
        Timestamp(1_000)
    }
}

/// A ticket `yard host forget` took from the worker-backed service host
/// is local: its close is admitted while that worker is gone and has not
/// registered since yardd started.
#[test]
fn a_forgotten_ticket_is_admitted_with_its_service_host_worker_gone() {
    let (mut config, _dir) = config("forgotten-admit");
    let host = config.service.host.clone();
    config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let id = ticket(&store, "a", &[]).id;
    store
        .append_event(id, PLACED, &json!({ "host": host }))
        .unwrap();
    let shared = Shared::new(1);
    shared.lock().awaiting.insert(host.clone());
    let admit = || {
        admit(
            &store,
            &config,
            &Failing,
            &shared,
            id,
            None,
            &mut Default::default(),
        )
        .unwrap()
    };
    // Placed, it waits for its worker.
    let waits = admit().unwrap_err();
    assert!(waits.contains("has not registered"), "{waits}");

    store
        .append_event(
            id,
            "parked",
            &json!({"reason": HOST_LOST, "step": "build", "seen": "", "logs": []}),
        )
        .unwrap();
    let close = json!({"reason": "its host is gone", "by": "switchyard"});
    store.append_event(id, "close.requested", &close).unwrap();
    assert_eq!(admit(), Ok(host));
}

#[test]
fn admit_leaves_the_state_lock_free_while_it_waits_on_the_store() {
    let (config, _dir) = config("admit-lock");
    let (entered, stalled) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel();
    let stalling = Arc::new(Stalling {
        armed: false.into(),
        entered: Mutex::new(entered),
        go: Mutex::new(wait),
    });
    let clock: Arc<dyn Clock> = stalling.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let shared = Arc::new(Shared::new(1));

    stalling
        .armed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let admitting = {
        let (config, shared, clock) = (config.clone(), shared.clone(), clock.clone());
        std::thread::spawn(move || {
            let store = Store::open(&config.database, clock).unwrap();
            admit(
                &store,
                &config,
                &Failing,
                &shared,
                id,
                None,
                &mut Default::default(),
            )
            .unwrap()
        })
    };
    stalled.recv_timeout(Duration::from_secs(10)).unwrap();

    let (locked, got) = std::sync::mpsc::channel();
    let locker = shared.clone();
    std::thread::spawn(move || {
        drop(locker.lock());
        let _ = locked.send(());
    });
    let free = got.recv_timeout(Duration::from_millis(100));
    go.send(()).unwrap();
    assert!(free.is_ok(), "the state lock was held while admit waited");
    assert_eq!(admitting.join().unwrap(), Ok("lane-host".to_string()));
    assert!(shared.lock().running.contains(&id));
}

#[test]
fn a_held_ticket_is_not_admitted_unless_it_is_being_closed() {
    let (config, _dir) = config("admit-held");
    let clock: Arc<dyn Clock> = Arc::new(Watching {
        shared: Arc::new(Shared::new(1)),
        ticket: TicketId(1),
        running: Mutex::new(Vec::new()),
    });
    let store = Store::open(&config.database, clock).unwrap();
    let id = ticket(&store, "a", &[]).id;
    store.hold(id, &crate::store::Hold::Sighting).unwrap();
    let shared = Shared::new(1);
    let admit = || {
        admit(
            &store,
            &config,
            &Failing,
            &shared,
            id,
            None,
            &mut Default::default(),
        )
    };

    let refused = admit().unwrap().unwrap_err();
    assert!(refused.contains("is held"), "{refused}");
    assert!(!shared.lock().running.contains(&id));

    let close = json!({"reason": "duplicate", "by": "flywheel"});
    store.append_event(id, "close.requested", &close).unwrap();
    assert!(admit().unwrap().is_ok());
    assert!(shared.lock().running.contains(&id));
}

/// Order O6: a red main holds merges only; admission starts the ticket.
#[test]
fn a_red_main_refuses_no_start() {
    let (config, _dir) = config("admit-red");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let ticket = ticket(&store, "a", &[]);
    let shared = Arc::new(Shared::new(1));
    shared.lock().red.insert(ticket.repo.clone());

    let admitted = admit(
        &store,
        &config,
        &Failing,
        &shared,
        ticket.id,
        None,
        &mut Default::default(),
    )
    .unwrap();
    assert!(admitted.is_ok(), "{admitted:?}");
    assert!(shared.lock().running.contains(&ticket.id));
    assert!(store.open_conditions().unwrap().is_empty());
}

/// Processing main's first red read panics, the second succeeds; later
/// calls block, so the dispatcher stops ticking once the test has what it needs.
struct PanicsOnce {
    reads: std::sync::atomic::AtomicUsize,
    second: Mutex<std::sync::mpsc::Sender<()>>,
    clock: Arc<crate::ports::clock::fake::FakeClock>,
}

impl Lanes for PanicsOnce {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Red)
    }

    fn main_run(
        &self,
        _: &str,
        _: &[String],
        _: &crate::dispatcher::Filed<'_>,
    ) -> Result<Option<MainRun>, ConductorError> {
        match self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => {
                self.clock.advance(Duration::from_secs(60));
                panic!("filing main's first read panics")
            }
            1 => {
                self.second.lock().unwrap().send(()).unwrap();
                Ok(None)
            }
            _ => loop {
                std::thread::park();
            },
        }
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

#[test]
fn a_tick_that_panics_does_not_end_the_dispatcher() {
    let (mut config, _dir) = config("tick-panics");
    config.service.tick_secs = 0;
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let (second, read_again) = std::sync::mpsc::channel();
    let lanes = Arc::new(PanicsOnce {
        reads: 0.into(),
        second: Mutex::new(second),
        clock: fake,
    });
    let shared = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(config, clock, lanes, shared).unwrap();

    let running = std::thread::spawn(move || dispatcher.run());

    read_again
        .recv_timeout(Duration::from_secs(10))
        .expect("main read again after the panic");
    assert!(!running.is_finished());
}

fn spend(tokens: i64, cost_usd: f64) -> BrakeSpend {
    BrakeSpend {
        tokens,
        cost_usd,
        ..BrakeSpend::default()
    }
}

#[test]
fn the_median_needs_three_merged_tickets() {
    assert_eq!(median(&[spend(1, 1.0), spend(2, 2.0)]), None);
    let spends = [
        spend(30, 1.0),
        spend(10, 9.0),
        spend(20, 5.0),
        spend(99, 2.0),
    ];
    assert_eq!(median(&spends), Some(spend(30, 5.0)));
}
