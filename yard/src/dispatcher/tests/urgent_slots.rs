//! An urgent ticket that waits for a build slot goes on over the lane cap
//! once the slot is its to use (order.md section 4).

use super::lane_wait_moves::{Rig, rig};
use super::*;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::ports::job_runner::remote::Connection;
use crate::ports::job_runner::{JobRunner, JobSpec};
use crate::service::gate::{Gated, JobAsk, Need, Starts};
use crate::store::{Caps, Held, Waiting};
use crate::types::{Priority, Tier};
use crate::worker::protocol::Message;
use std::net::{TcpListener, TcpStream};

/// A host whose worker takes `capacity` lanes and whose role cap is one,
/// with `builds` build slots. A filler holds the one lane.
fn full_host(name: &str, capacity: u32, builds: u32) -> Rig {
    let rig = rig(name, |config| {
        let host = config.service.host.clone();
        let host = config.hosts.get_mut(&host).unwrap();
        host.lanes = capacity;
        host.builds = builds;
    });
    let caps = Caps { lanes: 1, builds };
    rig.store.set_caps(&rig.from, caps).unwrap();
    rig.shared.slots(&rig.from).set_cap(builds);
    rig.filler(&rig.from);
    rig
}

fn remote_full_host(name: &str) -> (Rig, Arc<Connection>, TcpStream) {
    let rig = rig(name, |config| {
        let host = config.hosts.get_mut(&config.service.host).unwrap();
        host.worker_token = Some(PathBuf::from("token"));
        host.lanes = 1;
        host.builds = 1;
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (peer, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(&rig.from, stream));
    assert!(rig.shared.workers.insert(connection.clone()));
    rig.shared
        .slots(&rig.from)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    rig.filler(&rig.from);
    (rig, connection, peer)
}

fn report_capacity(connection: &Connection, lanes: Option<u32>, repo: String) {
    connection.receive(Message::Capacity {
        lanes,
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
}

fn need(ticket: TicketId) -> Need {
    Need {
        ticket: Some(ticket),
        retry_secs: 60,
        ..Default::default()
    }
}

fn job_spec(ticket: TicketId) -> JobSpec {
    JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Build,
        worktree: PathBuf::from("w"),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    }
}

impl Rig {
    /// A ticket of `priority` whose job on the full host gave up its lane
    /// for a build slot.
    fn slot_waiter(&self, priority: Priority) -> TicketId {
        let id = ticket(&self.store, "slot waiter", &[]).id;
        if priority == Priority::Urgent {
            self.urgent(id);
        }
        let host = json!({ "host": self.from });
        self.store.append_event(id, "placed", &host).unwrap();
        let who = holder(&self.from);
        let lease = Duration::from_secs(3600);
        self.store.claim(id, &who, lease).unwrap();
        self.store.record_slot_wait(id, "job", "full").unwrap();
        let held = Held {
            ticket: id,
            holder: &who,
            lease,
        };
        self.store.begin_slot_wait(held).unwrap();
        id
    }

    fn urgent(&self, id: TicketId) {
        self.store
            .set_priority(id, Priority::Urgent, "chief", Some("blocks deploys"))
            .unwrap();
    }

    /// Whether the build slot was kept for `id` as its pass began.
    fn got_slot(&self, id: TicketId) -> bool {
        self.lanes.kept.lock().unwrap().contains(&(id, id))
    }

    fn waits_for(&self, id: TicketId) -> String {
        self.store.open_wait(id).unwrap().expect("a wait").reason
    }
}

#[test]
fn an_urgent_ticket_goes_over_the_cap_once_a_build_slot_is_its_own() {
    let mut rig = full_host("urgent-over", 2, 1);
    let slots = rig.shared.slots(&rig.from);
    slots.reserve("x", None);
    let urgent = rig.slot_waiter(Priority::Urgent);
    rig.tick();
    assert!(rig.ran_on(urgent).is_empty(), "no slot, so no lane");
    assert_eq!(rig.waits_for(urgent), "lane_cap");

    slots.free_key("x");
    rig.tick();
    assert_eq!(rig.ran_on(urgent), [rig.from.clone()]);
    assert!(rig.got_slot(urgent));
    // Its pass started no job, so the slot is not kept past it.
    let next = slots.take("next", Duration::ZERO, &need(TicketId(99)));
    assert_eq!(next, Ok(1));
}

#[test]
fn remote_urgent_waiter_needs_a_report_and_respects_an_explicit_ceiling() {
    let (mut rig, connection, _peer) = remote_full_host("urgent-unlimited");
    let urgent = rig.slot_waiter(Priority::Urgent);
    let repo = rig.store.ticket(urgent).unwrap().repo;
    rig.tick();
    assert!(rig.ran_on(urgent).is_empty(), "no capacity report");
    report_capacity(&connection, Some(1), repo.clone());
    rig.tick();
    assert!(rig.ran_on(urgent).is_empty(), "worker ceiling is full");
    report_capacity(&connection, None, repo);
    rig.tick();
    assert_eq!(rig.ran_on(urgent), [rig.from.clone()]);
    assert!(rig.got_slot(urgent));
}

#[test]
fn a_normal_ticket_waits_for_a_lane() {
    let mut rig = full_host("urgent-normal", 2, 1);
    let normal = rig.slot_waiter(Priority::Normal);
    rig.tick();
    assert!(rig.ran_on(normal).is_empty());
    assert_eq!(rig.waits_for(normal), "lane_cap");
}

#[test]
fn an_inherited_urgency_goes_over_the_cap_too() {
    let mut rig = full_host("urgent-inherited", 2, 1);
    let waiter = rig.slot_waiter(Priority::Normal);
    let blocked = ticket(&rig.store, "blocked", &[]).id;
    rig.urgent(blocked);
    rig.store.block(blocked, waiter).unwrap();
    rig.tick();
    assert_eq!(rig.ran_on(waiter), [rig.from.clone()]);
    assert!(rig.got_slot(waiter));
}

#[test]
fn at_the_workers_capacity_the_slot_goes_to_the_next_build() {
    let mut rig = full_host("urgent-capacity", 1, 1);
    let urgent = rig.slot_waiter(Priority::Urgent);
    let slots = rig.shared.slots(&rig.from);
    slots.reserve("x", None);
    assert!(!slots.keep_for(urgent, &need(urgent)));
    slots.end_pass(urgent);
    slots.free_key("x");
    rig.tick();
    assert!(rig.ran_on(urgent).is_empty());
    assert_eq!(rig.waits_for(urgent), "lane_cap");
    let next = slots.take("next", Duration::ZERO, &need(TicketId(99)));
    assert_eq!(next, Ok(1));
}

#[test]
fn only_one_ticket_a_host_is_over_the_cap() {
    let mut rig = full_host("urgent-one", 3, 2);
    let first = rig.slot_waiter(Priority::Urgent);
    let second = rig.slot_waiter(Priority::Urgent);
    rig.tick();
    assert_eq!(rig.ran_on(first), [rig.from.clone()]);
    assert!(rig.ran_on(second).is_empty());

    let held = Held {
        ticket: first,
        holder: &holder(&rig.from),
        lease: Duration::from_secs(3600),
    };
    rig.store.resume_slot_wait(held).unwrap();
    rig.tick();
    assert!(rig.ran_on(second).is_empty());
    assert_eq!(rig.waits_for(second), "lane_cap");
}

#[test]
fn a_full_job_cap_holds_an_urgent_ticket() {
    let mut rig = full_host("urgent-job-cap", 2, 1);
    rig.store.set_job_cap(&rig.from, 1).unwrap();
    let busy = JobAsk {
        ticket: None,
        repo: String::new(),
        fix: false,
    };
    rig.shared.slots(&rig.from).reserve_job("busy", None, busy);
    let urgent = rig.slot_waiter(Priority::Urgent);
    rig.tick();
    assert!(rig.ran_on(urgent).is_empty());
    assert_eq!(rig.waits_for(urgent), "job_cap");
}

/// A ticket waiting on CI without a lane counts toward neither the worker's
/// capacity nor the cap.
#[test]
fn a_ticket_waiting_on_ci_takes_no_lane_from_an_urgent_one() {
    let mut rig = full_host("urgent-ci", 2, 1);
    // A wait is written only once a run has ticked.
    rig.tick();
    let ci = ticket(&rig.store, "on ci", &[]).id;
    let who = holder(&rig.from);
    rig.store
        .claim(ci, &who, Duration::from_secs(3600))
        .unwrap();
    let waiting = Waiting::new(crate::store::Reason::Ci)
        .holding(false)
        .on(&rig.from);
    assert!(rig.store.wait_set(ci, &waiting).unwrap());
    rig.not_due(ci);
    let urgent = rig.slot_waiter(Priority::Urgent);
    rig.tick();
    assert_eq!(rig.ran_on(urgent), [rig.from.clone()]);
}

#[test]
fn a_restart_does_not_let_a_second_urgent_ticket_over_the_cap() {
    let mut rig = full_host("urgent-restart", 3, 2);
    let first = rig.slot_waiter(Priority::Urgent);
    rig.tick();
    assert_eq!(rig.ran_on(first), [rig.from.clone()]);
    let held = Held {
        ticket: first,
        holder: &holder(&rig.from),
        lease: Duration::from_secs(3600),
    };
    rig.store.resume_slot_wait(held).unwrap();

    rig.restart();
    rig.shared.slots(&rig.from).set_cap(2);
    rig.not_due(first);
    let second = rig.slot_waiter(Priority::Urgent);
    rig.tick();
    assert!(rig.ran_on(second).is_empty());
    assert_eq!(rig.waits_for(second), "lane_cap");
}

/// The slot admission kept goes through the gate to the resumed job: its
/// command takes it ahead of a build that asks first.
#[test]
fn the_resumed_job_starts_over_the_cap_and_claims_the_kept_slot() {
    let mut rig = full_host("urgent-handoff", 2, 1);
    let urgent = rig.slot_waiter(Priority::Urgent);
    let (told, seen) = std::sync::mpsc::channel();
    let pass = move |id: TicketId, host: &str, shared: &Shared, store: &Store| {
        if id != urgent {
            return;
        }
        let slots = shared.slots(host);
        let who = holder(host);
        let jobs = FakeJobRunner::new();
        let starts = Starts::default();
        let gate = Gated {
            jobs: &jobs,
            slots: &slots,
            review_slots: None,
            starts: &starts,
            apply_caps: &|| Ok(()),
            clear: &|| {},
            need: &need,
            store,
            holder: &who,
            lease: Duration::from_secs(3600),
            queue: Duration::ZERO,
            retry: Duration::from_secs(60),
            spend_factor: crate::config::Limits::DEFAULT.spend_factor,
            host_check: None,
            remote: None,
            paused: &|| None,
        };
        let spec = job_spec(id);
        let kept = gate.keep_slot(host, &spec);
        let started = gate.start("job", &spec).is_ok();
        let later = slots.take("later", Duration::ZERO, &need(TicketId(99)));
        let own = slots.take("job.slot.1", Duration::ZERO, &need(id));
        told.send((kept, started, later.is_ok(), own)).unwrap();
    };
    *rig.lanes.on_pass.lock().unwrap() = Some(Box::new(pass));
    rig.tick();
    assert_eq!(seen.try_recv(), Ok((Some(true), true, false, Ok(1))));
}
