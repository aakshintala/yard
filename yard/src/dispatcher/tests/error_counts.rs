//! Counting a ticket's pass errors toward its park, across restarts and
//! unparks.

use super::*;

/// Each pass ends with the next scripted error and records its run with
/// the outcome the conductor stores for it.
struct Scripted {
    database: PathBuf,
    clock: Arc<crate::ports::clock::fake::FakeClock>,
    errors: Mutex<Vec<ConductorError>>,
}

impl Lanes for Scripted {
    fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        let store = Store::open(&self.database, self.clock.clone()).unwrap();
        let run = store.start_run(id, "test-host").unwrap();
        let result = Err(self.errors.lock().unwrap().remove(0));
        store
            .end_run(run, crate::conductor::run_outcome(&result))
            .unwrap();
        self.clock.advance(Duration::from_millis(1));
        result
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

/// An error, a claim lost to a close request, a restart, then an error
/// while closing: two errors, so no park, and the close can run again.
#[test]
fn a_lost_claim_between_errors_does_not_count_toward_a_park_across_a_restart() {
    let (config, _dir) = config("claim-lost-restart");
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let failed = || {
        ConductorError::Port(PortError::Failed {
            port: "git",
            message: "cannot lock ref".to_string(),
        })
    };
    let lost = ConductorError::Store(StoreError::ClaimLost {
        ticket: id,
        holder: "run@h".to_string(),
    });
    let lanes = Scripted {
        database: config.database.clone(),
        clock: clock.clone(),
        errors: Mutex::new(vec![failed(), lost, failed()]),
    };
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let run = |shared: &Shared| {
        shared.lock().running.insert(id);
        assert!(pass(&lanes, shared, &dyn_clock, &config, id).is_err());
    };

    let before = Shared::new(1);
    run(&before);
    let close = json!({"reason": "duplicate", "by": "flywheel"});
    store.append_event(id, "close.requested", &close).unwrap();
    run(&before);
    // yardd restarts: its count is gone, the stored runs are not.
    let after = Shared::new(1);
    run(&after);

    assert!(reasons(&store, id).is_empty());
    assert_eq!(
        store.events(id).unwrap().pop().unwrap().name,
        "close.requested"
    );
    let outcomes: Vec<_> = store
        .runs(id)
        .unwrap()
        .into_iter()
        .map(|run| run.outcome.unwrap())
        .collect();
    assert_eq!(outcomes, ["error", "claim_lost", "error"]);
}

/// Every pass records a run that ends in an error, as the conductor does.
struct Erring {
    database: PathBuf,
    clock: Arc<crate::ports::clock::fake::FakeClock>,
    /// How far the clock moves after each run.
    step: Duration,
}

impl Lanes for Erring {
    fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        let store = Store::open(&self.database, self.clock.clone()).unwrap();
        let run = store.start_run(id, "test-host").unwrap();
        store.end_run(run, "error").unwrap();
        self.clock.advance(self.step);
        Failing.pass(id, &Shared::new(1))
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

/// One erring pass over the ticket on `shared`.
fn err(lanes: &Erring, shared: &Shared, config: &Config, id: TicketId) {
    let clock: Arc<dyn Clock> = lanes.clock.clone();
    shared.lock().running.insert(id);
    assert!(pass(lanes, shared, &clock, config, id).is_err());
}

pub(super) fn reasons(store: &Store, id: TicketId) -> Vec<String> {
    store
        .events(id)
        .unwrap()
        .iter()
        .filter(|event| event.name == "parked")
        .map(|event| event.payload["reason"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn errors_before_a_restart_count_toward_the_pass_failed_park() {
    let (config, _dir) = config("restart");
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let lanes = Erring {
        database: config.database.clone(),
        clock,
        step: Duration::from_millis(1),
    };

    let before = Shared::new(1);
    err(&lanes, &before, &config, id);
    err(&lanes, &before, &config, id);
    assert!(reasons(&store, id).is_empty());

    // yardd restarts: its memory is gone, the runs are not.
    let after = Shared::new(1);
    err(&lanes, &after, &config, id);
    assert_eq!(reasons(&store, id), ["pass_failed"]);
}

#[test]
fn an_unpark_starts_the_count_again_after_a_restart() {
    let (config, _dir) = config("unpark");
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let lanes = Erring {
        database: config.database.clone(),
        clock: clock.clone(),
        step: Duration::from_millis(1),
    };
    let before = Shared::new(1);
    for _ in 0..MAX_ERRORS {
        err(&lanes, &before, &config, id);
    }
    assert_eq!(reasons(&store, id), ["pass_failed"]);

    clock.advance(Duration::from_millis(1));
    store
        .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
        .unwrap();
    let after = Shared::new(1);
    err(&lanes, &after, &config, id);
    err(&lanes, &after, &config, id);
    assert_eq!(reasons(&store, id), ["pass_failed"]);
    err(&lanes, &after, &config, id);
    assert_eq!(reasons(&store, id), ["pass_failed", "pass_failed"]);
}

#[test]
fn an_unpark_starts_the_count_again_without_a_restart() {
    let (config, _dir) = config("unpark-memory");
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let lanes = Erring {
        database: config.database.clone(),
        clock: clock.clone(),
        step: Duration::from_millis(1),
    };
    let shared = Shared::new(1);
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    // Two errors that wrote no run, then the ticket is stopped and
    // unparked by other means.
    for _ in 0..2 {
        shared.lock().running.insert(id);
        assert!(pass(&Failing, &shared, &dyn_clock, &config, id).is_err());
    }
    clock.advance(Duration::from_millis(1));
    store
        .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
        .unwrap();

    err(&lanes, &shared, &config, id);
    assert!(reasons(&store, id).is_empty());
}

#[test]
fn runs_and_an_unpark_in_one_millisecond_are_ordered_by_the_record() {
    let (config, _dir) = config("unpark-same-ms");
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    // The clock never moves.
    let lanes = Erring {
        database: config.database.clone(),
        clock,
        step: Duration::ZERO,
    };
    err(&lanes, &Shared::new(1), &config, id);
    err(&lanes, &Shared::new(1), &config, id);
    store
        .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
        .unwrap();

    // Each pass on a fresh `Shared`, as after a restart.
    err(&lanes, &Shared::new(1), &config, id);
    err(&lanes, &Shared::new(1), &config, id);
    assert!(reasons(&store, id).is_empty());
    err(&lanes, &Shared::new(1), &config, id);
    assert_eq!(reasons(&store, id), ["pass_failed"]);
}
