//! Harness waits ending, and the lanes harness waiters take.

use super::*;

/// A ticket marked for the first host, holding its harness wait at a
/// build, and a dispatcher over `lanes` that is paused: no pass follows.
fn harness_waiter(
    name: &str,
    lanes: Arc<Gap>,
) -> (
    Dispatcher,
    Arc<Shared>,
    Store,
    Arc<crate::ports::clock::fake::FakeClock>,
    TicketId,
    String,
    TempDir,
) {
    let (config, dir) = config(name);
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut new = crate::store::testing::new_ticket("marked", &[]);
    new.repo = repo;
    let id = store.new_ticket(&new).unwrap().id;
    let host = config.hosts.keys().next().unwrap().clone();
    store.set_host_mark(id, Some(&host), "surveyor").unwrap();
    let shared = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(config, clock, lanes, shared.clone()).unwrap();
    shared.lock().paused = true;
    let name = crate::store::harness_condition(&host);
    store
        .harness_hold(&name, id, "build", crate::types::Tier::Normal, &[])
        .unwrap();
    (dispatcher, shared, store, fake, id, name, dir)
}

/// D-164-1: a harness wait ends on the tick where the host reads a
/// harness entry to run, though a pause keeps every pass from starting,
/// and no alert follows for a wait already over. A reading that fails
/// leaves the wait as it is.
#[test]
fn a_harness_wait_ends_on_the_tick_its_gap_goes_though_no_pass_starts() {
    let lanes = Arc::new(Gap(Mutex::new(None)));
    let (mut dispatcher, shared, store, fake, id, _, _dir) =
        harness_waiter("harness-gap", lanes.clone());
    dispatcher.tick().unwrap();
    assert_eq!(store.open_conditions().unwrap().len(), 1);
    *lanes.0.lock().unwrap() = Some(true);
    dispatcher.tick().unwrap();
    // The gap also keeps the ready ticket off every host: `fit:` opens
    // beside the harness wait (models.md M6).
    let open = store.open_conditions().unwrap();
    let names: Vec<&str> = open.iter().map(|open| open.name.as_str()).collect();
    assert_eq!(names, ["fit:questions", "host:lane-host:harness"]);
    // The wait is past its alert time and the entry appears: the tick
    // closes the wait before it alerts.
    fake.advance(Duration::from_secs(3600 * 24));
    *lanes.0.lock().unwrap() = Some(false);
    dispatcher.tick().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
    let alerts = store
        .read_posts(&crate::store::PostFilter {
            addressee: "switchyard",
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap();
    assert!(
        alerts
            .iter()
            .all(|post| !post.body.contains("can run no harness")),
        "{alerts:?}"
    );
    // It is to be admitted against the lane cap again as it starts.
    assert!(shared.lock().harness_resumed.contains(&id));
}

/// A ticket marked for the first host, which is a remote host with no
/// worker connected, holding its harness wait at a build under the mark
/// `not-harness:claude`, on a paused dispatcher.
fn disconnected_waiter(
    name: &str,
) -> (
    Dispatcher,
    Arc<Shared>,
    Store,
    Arc<crate::ports::clock::fake::FakeClock>,
    TicketId,
    String,
    TempDir,
) {
    let (mut config, dir) = config(name);
    let repo = config.repos.keys().next().unwrap().clone();
    let host = config.hosts.keys().next().unwrap().clone();
    config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut new = crate::store::testing::new_ticket("marked", &[]);
    new.repo = repo;
    let id = store.new_ticket(&new).unwrap().id;
    store.set_host_mark(id, Some(&host), "surveyor").unwrap();
    store
        .set_not_harness(id, "claude", false, "surveyor")
        .unwrap();
    let lanes = Arc::new(Gap(Mutex::new(None)));
    let shared = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(config, clock, lanes, shared.clone()).unwrap();
    shared.lock().paused = true;
    let name = crate::store::harness_condition(&host);
    store
        .harness_hold(
            &name,
            id,
            "build",
            crate::types::Tier::Normal,
            &["claude".to_string()],
        )
        .unwrap();
    (dispatcher, shared, store, fake, id, name, dir)
}

fn harness_alerts(store: &Store) -> usize {
    store
        .read_posts(&crate::store::PostFilter {
            addressee: "switchyard",
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap()
        .iter()
        .filter(|post| post.body.contains("can run no harness"))
        .count()
}

/// D-164-2: with the host's worker not connected, clearing the
/// `not-harness` mark ends the wait on the next tick, and no harness
/// alert goes out while the entries cannot be read.
#[test]
fn a_harness_wait_ends_when_the_not_harness_mark_clears_with_the_worker_gone() {
    let (mut dispatcher, shared, store, fake, id, name, _dir) = disconnected_waiter("harness-gone");
    fake.advance(Duration::from_secs(3600 * 24));
    dispatcher.tick().unwrap();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .any(|open| open.name == name),
        "the mark is still on: the wait stays"
    );
    assert_eq!(harness_alerts(&store), 0);
    store
        .set_not_harness(id, "claude", true, "surveyor")
        .unwrap();
    dispatcher.tick().unwrap();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .all(|open| open.name != name)
    );
    assert!(shared.lock().harness_resumed.contains(&id));
    assert_eq!(harness_alerts(&store), 0);
}

/// D-164-2: with the worker not connected, removing the host mark ends
/// the wait on the next tick too.
#[test]
fn a_harness_wait_ends_when_the_host_mark_goes_with_the_worker_gone() {
    let (mut dispatcher, _, store, _, id, name, _dir) = disconnected_waiter("harness-gone-host");
    dispatcher.tick().unwrap();
    store.set_host_mark(id, None, "surveyor").unwrap();
    dispatcher.tick().unwrap();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .all(|open| open.name != name)
    );
}

/// [`harness_waiter`] with the waiter's claim taken on its host, so
/// [`host_lanes`] counts it as the console and `yard status` do.
fn claimed_harness_waiter(
    name: &str,
) -> (
    Config,
    Arc<Shared>,
    Store,
    TicketId,
    String,
    String,
    TempDir,
) {
    let lanes = Arc::new(Gap(Mutex::new(None)));
    let (dispatcher, shared, store, _, id, wait, dir) = harness_waiter(name, lanes);
    let config = dispatcher.config.clone();
    let host = config.hosts.keys().next().unwrap().clone();
    store
        .claim(id, &holder(&host), Duration::from_secs(3600))
        .unwrap();
    (config.clone(), shared, store, id, wait, host, dir)
}

/// D-164-1: a ticket that waits on a harness holds no lane, so with a
/// cap of one another ticket may start; it takes one again once the wait
/// ends. t-336: let go of the wait and marked resumed, it still takes
/// none until `admit` lets it in.
#[test]
fn a_ticket_that_waits_for_a_harness_takes_no_lane() {
    let (config, shared, store, id, name, host, _dir) = claimed_harness_waiter("harness-lane");
    let count = || host_lanes(&store, &config, &shared, &host).unwrap();
    let used = count();
    assert!(used.taking.is_empty(), "{used:?}");
    assert!(!takes_lane(&store, id).unwrap());
    store.condition_release(&name, id).unwrap();
    assert_eq!(count().taking, [id]);
    shared.lock().harness_resumed.insert(id);
    let used = count();
    assert!(used.taking.is_empty(), "{used:?}");
    assert_eq!(used.held_parked, [id]);
}

/// t-336: a ticket let go of a harness wait but not yet admitted takes
/// no lane in the console and status count, as in [`in_flight`]; once
/// its pass runs it takes one.
#[test]
fn a_resumed_harness_waiter_takes_no_lane_until_its_pass_runs() {
    let (config, shared, store, id, name, host, _dir) =
        claimed_harness_waiter("harness-resumed-lane");
    resume_harness_wait(&store, &shared, &name, id).unwrap();
    let used = host_lanes(&store, &config, &shared, &host).unwrap();
    assert!(used.taking.is_empty(), "{used:?}");
    assert_eq!(used.held_parked, [id]);
    {
        let mut state = shared.lock();
        state.running.insert(id);
        state.on_host.insert(id, host.clone());
    }
    let used = host_lanes(&store, &config, &shared, &host).unwrap();
    assert_eq!(used.taking, [id]);
}

/// t-336: a lane count taken at any step of a harness wait's release
/// never shows the idle waiter taking a lane: before the store lets the
/// wait go the ticket is marked resumed, and after it the mark is still
/// there. The counts run inside the release, between its steps, so the
/// interleaving is fixed.
#[test]
fn a_lane_count_at_each_step_of_a_harness_release_never_counts_the_waiter() {
    let (config, shared, store, id, name, host, _dir) =
        claimed_harness_waiter("harness-resume-steps");
    let count = || host_lanes(&store, &config, &shared, &host).unwrap();
    assert!(count().taking.is_empty());
    let mut seen = Vec::new();
    resume_with(&shared, id, || {
        assert!(shared.lock().harness_resumed.contains(&id), "marked first");
        seen.push(count());
        let released = store.condition_release(&name, id);
        seen.push(count());
        released
    })
    .unwrap();
    assert!(store.conditions_held(id).unwrap().is_empty());
    seen.push(count());
    for used in &seen {
        assert!(used.taking.is_empty(), "{seen:?}");
        assert_eq!(used.held_parked, [id]);
    }
    // A release that fails takes the mark off: the wait still holds.
    let failed = resume_with(&shared, TicketId(id.0 + 1000), || {
        Err(StoreError::NotWal("test".into()))
    });
    assert!(failed.is_err());
    assert!(
        !shared
            .lock()
            .harness_resumed
            .contains(&TicketId(id.0 + 1000))
    );
}

/// t-336: on a one-lane host, ticket A finishing and resumed ticket B
/// being admitted never shows two lanes in use. [`host_lanes`] reads the
/// claims, the running set, the resumed marks and each standing under
/// one hold of the state lock, so a count falls between two steps of the
/// handover, never inside one; every such point is counted here.
#[test]
fn a_lane_count_at_each_step_of_a_handover_to_a_resumed_waiter_counts_one_lane() {
    let (config, shared, store, b, name, host, _dir) =
        claimed_harness_waiter("harness-handover-steps");
    let a = ticket(&store, "a", &[]).id;
    let lease = Duration::from_secs(3600);
    {
        let mut state = shared.lock();
        state.running.insert(a);
        state.on_host.insert(a, host.clone());
    }
    store.claim(a, &holder(&host), lease).unwrap();
    resume_harness_wait(&store, &shared, &name, b).unwrap();
    let count = || host_lanes(&store, &config, &shared, &host).unwrap();
    let mut seen = vec![count()];
    // A finishes: it gives up its claim, then its running mark.
    store.release_claim(a, &holder(&host)).unwrap();
    seen.push(count());
    shared.lock().running.remove(&a);
    seen.push(count());
    // `admit` lets B in: it is marked running, then `start` takes its
    // resumed mark off.
    {
        let mut state = shared.lock();
        state.running.insert(b);
        state.on_host.insert(b, host.clone());
    }
    seen.push(count());
    shared.lock().harness_resumed.remove(&b);
    seen.push(count());
    let taking: Vec<Vec<TicketId>> = seen.into_iter().map(|used| used.taking).collect();
    assert_eq!(
        taking,
        [vec![a], vec![a], vec![], vec![b], vec![b]],
        "a one-lane host counted as using more than one lane"
    );
}

/// t-336 (P-1190): no one can change the claims, the running set or the
/// resumed marks between the reads of one [`host_lanes`] count: at each
/// point between them the state lock is still held. A count that read
/// the claims and the marks under separate holds would let a handover
/// in, and this fails.
#[test]
fn a_lane_count_holds_the_state_lock_across_all_its_reads() {
    let (config, shared, store, _id, _name, host, _dir) =
        claimed_harness_waiter("harness-lock-across");
    let mut points = 0;
    let used = host_lanes_between(&store, &config, &shared, &host, || {
        points += 1;
        assert!(
            shared.try_lock().is_none(),
            "the state lock was free at read {points}"
        );
    })
    .unwrap();
    assert_eq!(points, 3);
    assert!(used.taking.is_empty());
}

/// Every lane of `host` but `free` held by a filler ticket.
fn fill_lanes(store: &Store, config: &Config, shared: &Shared, host: &str, free: u32) {
    let lanes = caps(store, config, shared, host).unwrap().lanes;
    for n in 0..lanes.saturating_sub(free) {
        let filler = ticket(store, &format!("filler {n}"), &[]).id;
        store
            .claim(filler, &holder(host), Duration::from_secs(3600))
            .unwrap();
    }
}

/// D-164-1: two tickets let go of the same host's harness wait together
/// do not count each other against the lane: with one lane free, the
/// first is admitted, the second waits for the lane the first took.
#[test]
fn two_tickets_let_go_of_a_harness_wait_together_do_not_block_each_other() {
    let lanes = Arc::new(Gap(Mutex::new(Some(false))));
    let (mut dispatcher, shared, store, _, first, name, _dir) =
        harness_waiter("harness-resumed-pair", lanes);
    let host = crate::store::harness_host(&name).unwrap().to_string();
    let config = dispatcher.config.clone();
    let mut new = crate::store::testing::new_ticket("second", &[]);
    new.repo = store.ticket(first).unwrap().repo;
    let second = store.new_ticket(&new).unwrap().id;
    store
        .set_host_mark(second, Some(&host), "surveyor")
        .unwrap();
    store
        .harness_hold(&name, second, "build", crate::types::Tier::Normal, &[])
        .unwrap();
    for id in [first, second] {
        store
            .claim(id, &holder(&host), Duration::from_secs(3600))
            .unwrap();
    }
    fill_lanes(&store, &config, &shared, &host, 1);
    // The gap is gone for both on this tick.
    dispatcher.tick().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
    shared.lock().paused = false;
    let admit = |id| {
        admit(
            &store,
            &config,
            &Failing,
            &shared,
            id,
            Some(&host),
            &mut Default::default(),
        )
        .unwrap()
    };
    let admitted = admit(first);
    assert!(admitted.is_ok(), "{admitted:?}");
    let refused = admit(second);
    assert!(
        refused.as_ref().is_err_and(|why| why.contains("lanes")),
        "{refused:?}"
    );
}

/// D-164-1: a ticket whose host mark is removed while it waits on the
/// host's harness needs a free lane to start, as one whose gap ended
/// does, though another ticket took the lane it left.
#[test]
fn a_ticket_that_loses_its_host_mark_needs_a_lane_to_start() {
    let lanes = Arc::new(Gap(Mutex::new(None)));
    let (mut dispatcher, shared, store, _, id, name, _dir) =
        harness_waiter("harness-unmarked-lane", lanes);
    let host = crate::store::harness_host(&name).unwrap().to_string();
    let config = dispatcher.config.clone();
    store
        .claim(id, &holder(&host), Duration::from_secs(3600))
        .unwrap();
    fill_lanes(&store, &config, &shared, &host, 0);
    store.set_host_mark(id, None, "surveyor").unwrap();
    dispatcher.tick().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
    shared.lock().paused = false;
    let refused = admit(
        &store,
        &config,
        &Failing,
        &shared,
        id,
        Some(&host),
        &mut Default::default(),
    )
    .unwrap();
    assert!(
        refused.as_ref().is_err_and(|why| why.contains("lanes")),
        "{refused:?}"
    );
}
