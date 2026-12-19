//! A row of a ticket's record that does not parse stops the brakes for that
//! ticket, never a skipped row (t-1090).

use super::quota::Noting;
use super::*;

/// Append to `id` a `claim.done` whose payload does not parse.
fn bad_row(store: &Store, id: TicketId) {
    store
        .append_event(id, "claim.done", &json!({"bogus": 1}))
        .unwrap();
}

/// The spend brake's read of a ticket with a bad row is an error for that
/// ticket: admission refuses it with the error, and the tick goes on to
/// start the next ticket.
#[test]
fn a_bad_row_stops_admission_of_its_ticket_alone() {
    let (config, _dir) = config("bad-row-admit");
    let config = one_build_entry(config, 4);
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let bad = ticket(&store, "bad", &[]).id;
    let good = ticket(&store, "good", &[]).id;
    bad_row(&store, bad);
    let lanes = Arc::new(Noting(Mutex::new(Vec::new())));
    let shared = Arc::new(Shared::new(4));

    let admitted = admission(
        &store,
        &config,
        &*lanes,
        &shared,
        bad,
        None,
        &mut Medians::new(),
    );
    assert!(
        matches!(&admitted, Err(StoreError::BadEvent { ticket, .. }) if *ticket == bad),
        "{admitted:?}"
    );
    assert!(!shared.lock().running.contains(&bad));

    let mut dispatcher =
        Dispatcher::new(config.clone(), clock, lanes.clone(), shared.clone()).unwrap();
    assert_eq!(dispatcher.tick().unwrap(), [good]);
    dispatcher.settle();
    assert_eq!(*lanes.0.lock().unwrap(), [good]);
}

/// Whether a ticket is out of quota is not judged from a partial record: a
/// bad row is an error.
#[test]
fn a_bad_row_makes_out_of_quota_an_error() {
    let (config, _dir) = config("bad-row-quota");
    let config = one_build_entry(config, 4);
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "bad", &[]).id;
    at_build(&store, id);
    store
        .quota_depleted("p-build", Timestamp(1_000 + 60 * 60_000))
        .unwrap();
    let view = store.quota_view(&config.quota).unwrap().launching();
    let shared = Arc::new(Shared::new(4));
    let host = config.service.host.clone();
    let dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared).unwrap();
    let ticket = store.ticket(id).unwrap();

    let good = store.events(id).unwrap();
    assert!(
        dispatcher
            .out_of_quota(&view, &ticket, &good, &host)
            .unwrap()
            .is_some()
    );
    bad_row(&store, id);
    let events = store.events(id).unwrap();
    let out = dispatcher.out_of_quota(&view, &ticket, &events, &host);
    assert!(
        matches!(&out, Err(StoreError::BadEvent { ticket, .. }) if *ticket == id),
        "{out:?}"
    );
}

/// A bad row in a ticket's record counts toward its error streak as a pass
/// error does: the `pass_errors`th tick that cannot read it parks it
/// `pass_failed`, and the other ticket starts all the while.
#[test]
fn a_bad_row_counts_toward_the_pass_failed_park() {
    let (mut config, _dir) = config("bad-row-park");
    config.limits.pass_errors = 2;
    let config = one_build_entry(config, 4);
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let store = Store::open(&config.database, dyn_clock.clone()).unwrap();
    let bad = ticket(&store, "bad", &[]).id;
    bad_row(&store, bad);
    let lanes = Arc::new(Noting(Mutex::new(Vec::new())));
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config.clone(), dyn_clock, lanes, shared).unwrap();
    let parked = |store: &Store| {
        store
            .events(bad)
            .unwrap()
            .iter()
            .any(|event| event.name == "parked")
    };
    assert!(dispatcher.tick().unwrap().is_empty());
    assert!(!parked(&store));
    clock.advance(Duration::from_secs(config.service.wait_secs + 1));
    assert!(dispatcher.tick().unwrap().is_empty());
    assert!(parked(&store));
}

/// A bad row that does not pin the ticket to a host is read in placement:
/// the stop target errors, and repeated ticks park the ticket as pass errors
/// do, rather than leaving it placed nowhere for ever.
#[test]
fn an_unplaced_ticket_with_a_bad_row_parks_after_the_pass_error_limit() {
    let (mut config, _dir) = config("bad-row-unpinned");
    config.limits.pass_errors = 2;
    let config = one_build_entry(config, 4);
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let store = Store::open(&config.database, dyn_clock.clone()).unwrap();
    let bad = ticket(&store, "bad", &[]).id;
    store
        .append_event(bad, "build.done", &json!({"bogus": 1}))
        .unwrap();
    let good = ticket(&store, "good", &[]).id;
    let lanes = Arc::new(Noting(Mutex::new(Vec::new())));
    let shared = Arc::new(Shared::new(4));
    let mut dispatcher = Dispatcher::new(config.clone(), dyn_clock, lanes, shared).unwrap();
    let parked = |store: &Store| {
        store
            .events(bad)
            .unwrap()
            .iter()
            .any(|event| event.name == "parked")
    };
    assert_eq!(dispatcher.tick().unwrap(), [good]);
    assert!(!parked(&store));
    // Ticks inside the retry delay do not count again, so never park it.
    for _ in 0..3 {
        dispatcher.tick().unwrap();
    }
    assert!(!parked(&store));
    clock.advance(Duration::from_secs(config.service.wait_secs + 1));
    dispatcher.tick().unwrap();
    assert!(parked(&store));
}
