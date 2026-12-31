//! A red main's fix goes first (ci-throughput.md, section 6): it sorts
//! ahead of urgent tickets (DECISION-t-863-1), and takes the lane of a
//! ticket waiting on CI when no host that can run it has one free.

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::remote::Connection;
use crate::store::{Reason, Waiting};
use crate::types::Priority;
use crate::worker::protocol::Message;
use std::net::{TcpListener, TcpStream};

/// Main is red. Each pass claims its ticket on the service host, notes it,
/// and ends with the ticket's next scripted outcome (`Done` with none).
struct Red {
    database: PathBuf,
    clock: Arc<FakeClock>,
    host: String,
    outcomes: Mutex<BTreeMap<TicketId, Vec<Outcome>>>,
    passed: Mutex<Vec<TicketId>>,
}

impl Lanes for Red {
    fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        let store = Store::open(&self.database, self.clock.clone()).unwrap();
        self.passed.lock().unwrap().push(id);
        if !store.is_claimed(id).unwrap() {
            store
                .claim(id, &holder(&self.host), Duration::from_secs(3600))
                .unwrap();
        }
        let run = store.start_run(id, &self.host).unwrap();
        let outcome = self
            .outcomes
            .lock()
            .unwrap()
            .get_mut(&id)
            .filter(|left| !left.is_empty())
            .map_or(Outcome::Done, |left| left.remove(0));
        let result = Ok(Report {
            outcome,
            alerts: Vec::new(),
        });
        store
            .end_run(run, crate::conductor::run_outcome(&result))
            .unwrap();
        result
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Red)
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

struct Rig {
    dispatcher: Dispatcher,
    store: Store,
    shared: Arc<Shared>,
    config: Config,
    lanes: Arc<Red>,
    _dir: TempDir,
}

fn rig_with(config: Config, dir: TempDir) -> Rig {
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let fake = Arc::new(Red {
        database: config.database.clone(),
        clock: clock.clone(),
        host: config.service.host.clone(),
        outcomes: Mutex::new(BTreeMap::new()),
        passed: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(1));
    let dispatcher =
        Dispatcher::new(config.clone(), clock.clone(), fake.clone(), shared.clone()).unwrap();
    Rig {
        dispatcher,
        store,
        shared,
        config,
        lanes: fake,
        _dir: dir,
    }
}

/// One host with `lanes` lanes, its repo's main red.
fn rig(name: &str, lanes: u32) -> Rig {
    let (config, dir) = config(name);
    let rig = rig_with(one_build_entry(config, lanes), dir);
    rig.store.record_main(&rig.repo(), true).unwrap();
    rig
}

impl Rig {
    fn repo(&self) -> String {
        self.config.repos.keys().next().unwrap().clone()
    }

    fn tick(&mut self) {
        self.dispatcher.tick().unwrap();
        self.dispatcher.settle();
    }

    fn passed(&self) -> Vec<TicketId> {
        self.lanes.passed.lock().unwrap().clone()
    }

    /// A ticket marked as the fix of the red main.
    fn fix(&self, title: &str) -> TicketId {
        let id = ticket(&self.store, title, &[]).id;
        self.store
            .set_fixes_main(id, true, "surveyor", Some("main is red"))
            .unwrap();
        id
    }

    /// A ticket held on `host`, taking a lane, whose open wait is `reason`.
    fn held(&self, title: &str, host: &str, reason: Option<Reason>) -> TicketId {
        let id = ticket(&self.store, title, &[]).id;
        self.store
            .claim(id, &holder(host), Duration::from_secs(3600))
            .unwrap();
        if let Some(reason) = reason {
            let row = Waiting::new(reason).on(host).holding(true);
            // The store keeps no row before yardd has ticked.
            self.store.yardd_ticked().unwrap();
            write_wait(&self.store, id, Some(&row)).unwrap();
            assert!(self.store.open_wait(id).unwrap().is_some());
        }
        id
    }

    fn evicted(&self, id: TicketId) -> Option<serde_json::Value> {
        let events = self.store.events(id).unwrap();
        events
            .iter()
            .rev()
            .find(|event| event.name == "ticket.evicted")
            .map(|event| event.payload.clone())
    }

    fn stop(&self, id: TicketId) -> Option<String> {
        stopped(&self.store.events(id).unwrap()).map(str::to_string)
    }
}

#[test]
fn a_remote_red_main_fix_starts_over_the_cap_without_a_worker_ceiling() {
    let (mut config, dir) = config("remote-fix-unlimited");
    config = one_build_entry(config, 1);
    let host = config.service.host.clone();
    config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
    let mut rig = rig_with(config, dir);
    let repo = rig.repo();
    rig.store.record_main(&repo, true).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(&host, stream));
    connection.receive(Message::Capacity {
        lanes: None,
        builds: Some(1),
        jobs: Some(2),
        repos: vec![repo],
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    assert!(rig.shared.workers.insert(connection));
    rig.shared
        .slots(&host)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    let filler = rig.held("filler", &host, None);
    rig.shared.lock().not_before.insert(
        filler,
        rig.lanes.clock.monotonic() + Duration::from_secs(3600),
    );
    let fix = rig.fix("fix main");
    rig.tick();
    assert_eq!(rig.passed(), [fix]);
}

/// DECISION-t-863-1: an urgent ticket and a red main's fix both wait for
/// the one lane: the fix starts first, the urgent ticket outranked by it on
/// `main_fix`, though it was filed first.
#[test]
fn a_red_mains_fix_starts_before_an_urgent_ticket() {
    let mut rig = rig("fix-first-urgent", 1);
    let urgent = ticket(&rig.store, "urgent", &[]).id;
    rig.store
        .set_priority(urgent, Priority::Urgent, "owner", Some("needed"))
        .unwrap();
    let fix = rig.fix("fix");
    rig.store
        .set_priority(fix, Priority::Normal, "owner", Some("as filed"))
        .unwrap();

    rig.tick();

    assert_eq!(rig.passed(), [fix]);
    let rows = rig.store.wait_rows(urgent).unwrap();
    assert_eq!(
        rows.last().and_then(|row| row.cause.clone()),
        Some(format!("{fix} main_fix")),
        "{rows:?}"
    );
}

/// The one lane is held by a ticket waiting on CI with no pass or job
/// running: it is parked `evicted`, keeps its claim, and the fix starts in
/// its lane. Once the fix closes, it is unparked.
#[test]
fn a_ticket_waiting_on_ci_gives_its_lane_to_the_fix_and_has_it_back() {
    let mut rig = rig("fix-first-evict", 1);
    let host = rig.config.service.host.clone();
    let victim = rig.held("waits on ci", &host, Some(Reason::Ci));
    let fix = rig.fix("fix");

    rig.tick();

    assert_eq!(rig.stop(victim).as_deref(), Some("parked"));
    let parked = rig.store.events(victim).unwrap();
    let park = parked
        .iter()
        .rev()
        .find(|event| event.name == "parked")
        .unwrap();
    assert_eq!(park.payload["reason"], "evicted");
    assert_eq!(
        rig.evicted(victim),
        Some(json!({"by": crate::store::YARDD, "for": fix.to_string()}))
    );
    assert!(rig.store.is_claimed(victim).unwrap(), "it keeps its claim");
    assert_eq!(rig.passed(), [fix]);

    rig.store.release_claim(fix, &holder(&host)).unwrap();
    rig.store.close_ticket(fix).unwrap();
    rig.tick();

    assert_eq!(rig.stop(victim), None, "unparked once the fix closed");
}

/// Access-only work stays at its step, including an existing eviction park.
#[test]
fn access_only_tickets_are_neither_evicted_nor_unparked() {
    let (mut config, dir) = config("fix-first-access-only-victim");
    config = one_build_entry(config, 1);
    let other = config.repos["example/widgets"].clone();
    config.repos.insert("example/other".into(), other);
    config.repos.get_mut("example/widgets").unwrap().access_only = true;
    let rig = rig_with(config, dir);
    let host = rig.config.service.host.clone();
    let waiting = rig.held("waiting on ci", &host, Some(Reason::Ci));
    let parked = ticket(&rig.store, "already evicted", &[]).id;
    park_here(
        &rig.store,
        parked,
        ParkReason::Evicted,
        "earlier eviction".into(),
    )
    .unwrap();
    let mut new = new_ticket("active fix", &[]);
    new.repo = "example/other".into();
    let fix = rig.store.new_ticket(&new).unwrap().id;
    rig.store.record_main("example/other", true).unwrap();
    rig.store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();

    assert!(rig.dispatcher.evict_for_fixes().unwrap().is_empty());
    rig.dispatcher.end_evictions().unwrap();

    assert_eq!(rig.stop(waiting), None);
    assert_eq!(rig.evicted(waiting), None);
    assert!(rig.store.is_claimed(waiting).unwrap());
    assert_eq!(rig.stop(parked).as_deref(), Some("parked"));
}

/// A retained fix from an access-only repo cannot displace active work.
#[test]
fn access_only_fix_does_not_evict_another_repos_ticket() {
    let (mut config, dir) = config("fix-first-access-only-fix");
    config = one_build_entry(config, 1);
    let mut other = config.repos["example/widgets"].clone();
    other.access_only = true;
    config.repos.insert("example/other".into(), other);
    let rig = rig_with(config, dir);
    let host = rig.config.service.host.clone();
    let waiting = rig.held("waiting on ci", &host, Some(Reason::Ci));
    let mut new = new_ticket("access-only fix", &[]);
    new.repo = "example/other".into();
    let fix = rig.store.new_ticket(&new).unwrap().id;
    rig.store.record_main("example/other", true).unwrap();
    rig.store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();

    assert!(rig.dispatcher.evict_for_fixes().unwrap().is_empty());
    assert_eq!(rig.stop(waiting), None);
    assert_eq!(rig.evicted(waiting), None);
}

/// A ticket waiting on CI that gave its lane up is never evicted, since
/// that frees no lane: the one still holding its lane is, though it began
/// to wait later (worker.md section 6a).
#[test]
fn a_ticket_waiting_on_ci_without_a_lane_is_never_evicted() {
    let mut rig = rig("fix-first-released", 1);
    let host = rig.config.service.host.clone();
    let released = rig.held("without a lane", &host, None);
    let row = Waiting::new(Reason::Ci).on(&host).holding(false);
    rig.store.yardd_ticked().unwrap();
    rig.store.wait_set(released, &row).unwrap();
    let other = rig.held("waits on a job slot", &host, Some(Reason::JobCap));
    let fix = rig.fix("fix");

    rig.tick();
    assert_eq!(rig.evicted(released), None);
    assert_eq!(rig.stop(released), None);
    assert!(!rig.passed().contains(&fix), "{:?}", rig.passed());

    let victim = Waiting::new(Reason::Ci).on(&host).holding(true);
    rig.store.wait_set(released, &row).unwrap();
    rig.store.wait_set(other, &victim).unwrap();
    rig.tick();
    assert_eq!(rig.evicted(released), None);
    assert!(rig.evicted(other).is_some());
    assert!(rig.passed().contains(&fix), "{:?}", rig.passed());
}

/// No ticket on the full host waits on CI: a ticket held there waiting on
/// a job slot, or with no wait at all, is not evicted, and the fix waits.
#[test]
fn no_victim_when_none_is_in_wait_ci_without_a_job() {
    let mut rig = rig("fix-first-none", 1);
    let host = rig.config.service.host.clone();
    let other = rig.held("waits on a job slot", &host, Some(Reason::JobCap));
    let fix = rig.fix("fix");

    rig.tick();

    assert_eq!(rig.stop(other), None);
    assert_eq!(rig.evicted(other), None);
    assert!(!rig.passed().contains(&fix), "{:?}", rig.passed());
}

/// A ticket whose pass is at work is never evicted, though its last row
/// says it waits on CI.
#[test]
fn a_running_ticket_is_never_evicted() {
    let mut rig = rig("fix-first-running", 1);
    let host = rig.config.service.host.clone();
    let running = rig.held("running", &host, Some(Reason::Ci));
    rig.shared.lock().running.insert(running);
    let fix = rig.fix("fix");

    rig.tick();

    assert_eq!(rig.stop(running), None);
    assert_eq!(rig.evicted(running), None);
    assert!(!rig.passed().contains(&fix), "{:?}", rig.passed());
    rig.shared.lock().running.remove(&running);
}

/// The fix is placed on the service host, which is full; a ticket waiting
/// on CI on the second host is skipped: that host cannot run the fix.
#[test]
fn a_victim_on_a_host_that_cannot_run_the_fix_is_skipped() {
    let (config, dir, service) = two_hosts("fix-first-host");
    let mut config = one_build_entry(config, 1);
    config.hosts.get_mut("fit-host").unwrap().lanes = 1;
    let mut rig = rig_with(config, dir);
    rig.store.record_main(&rig.repo(), true).unwrap();
    let busy = rig.held("busy", &service, None);
    let elsewhere = rig.held("waits on ci elsewhere", "fit-host", Some(Reason::Ci));
    let fix = rig.fix("fix");
    rig.store
        .append_event(fix, PLACED, &json!({"host": service}))
        .unwrap();

    rig.tick();

    assert_eq!(rig.stop(elsewhere), None);
    assert_eq!(rig.evicted(elsewhere), None);
    assert_eq!(rig.stop(busy), None);
    assert!(!rig.passed().contains(&fix), "{:?}", rig.passed());
}

/// A fix pinned to a host that is not connected cannot start there, so no
/// ticket waiting on CI is evicted for it.
#[test]
fn a_fix_pinned_to_a_host_that_cannot_run_it_evicts_no_one() {
    let (config, dir, _service) = two_hosts("fix-first-pinned");
    let mut config = one_build_entry(config, 1);
    config.hosts.get_mut("fit-host").unwrap().lanes = 1;
    config.hosts.get_mut("fit-host").unwrap().worker_token = Some("worker.token".into());
    let mut rig = rig_with(config, dir);
    rig.store.record_main(&rig.repo(), true).unwrap();
    let busy = rig.held("waits on ci", "fit-host", Some(Reason::Ci));
    let fix = rig.fix("fix");
    rig.store
        .append_event(fix, PLACED, &json!({"host": "fit-host"}))
        .unwrap();

    rig.tick();

    assert_eq!(rig.stop(busy), None);
    assert_eq!(rig.evicted(busy), None);
    assert!(!rig.passed().contains(&fix), "{:?}", rig.passed());
}
