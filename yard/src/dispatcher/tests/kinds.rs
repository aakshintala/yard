//! A host for a label (worker.md section 6, t-835): a repo's
//! `host_for_label` keeps a labelled ticket on a host of its kind and
//! sends the others to another kind first. Both hosts are workers that
//! report their `os`, so nothing here hangs on the OS the test runs on.

use std::net::{TcpListener, TcpStream};

use super::*;
use crate::config::HostKind;
use crate::gauges::Gauges;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::remote::Connection;
use crate::worker::protocol::Message;

const LABEL: &str = "area:app";

#[path = "own_work.rs"]
mod own_work;

/// Each pass ends `Done`.
struct Idle;

impl Lanes for Idle {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        Ok(Report {
            outcome: Outcome::Done,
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

struct Rig {
    config: Config,
    store: Store,
    clock: Arc<FakeClock>,
    shared: Arc<Shared>,
    repo: String,
    // Each worker's far end, kept open while the rig lives.
    _peers: Vec<TcpStream>,
    _dir: TempDir,
}

/// A repo with `host_for_label = { "area:app" = "mac" }` and a worker of one
/// lane for each `(host, os)` in `workers`, connected and read. The service
/// host runs through a worker that never connects.
fn rig(name: &str, workers: &[(&str, &str)]) -> Rig {
    let (config, dir) = config(name);
    let mut config = one_build_entry(config, 1);
    let template = config.hosts.values().next().unwrap().clone();
    for host in config.hosts.values_mut() {
        host.worker_token = Some(PathBuf::from("token"));
    }
    for (host, _) in workers {
        let mut entry = template.clone();
        entry.lanes = 1;
        entry.worker_token = Some(PathBuf::from("token"));
        config.hosts.insert(host.to_string(), entry);
    }
    let repo = config.repos.keys().next().unwrap().clone();
    config
        .repos
        .get_mut(&repo)
        .unwrap()
        .host_for_label
        .insert(LABEL.to_string(), HostKind::Mac);
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone())
        .unwrap()
        .with_routing(config.park_routing());
    let shared = Arc::new(Shared::new(4));
    let mut peers = Vec::new();
    for (host, os) in workers {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        peers.push(listener.accept().unwrap().0);
        let connection = Arc::new(Connection::new(host, stream));
        connection.receive(Message::Capacity {
            lanes: Some(1),
            builds: Some(1),
            jobs: None,
            repos: vec![repo.clone()],
            only_marked: false,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
            os: Some(os.to_string()),
            split: false,
        });
        assert!(shared.workers.insert(connection));
        shared.slots(host).set_gauges(Some(Gauges::default()));
    }
    Rig {
        config,
        store,
        clock,
        shared,
        repo,
        _peers: peers,
        _dir: dir,
    }
}

/// The Mac and a Linux host, `rh2`.
fn mac_and_rh2(name: &str) -> Rig {
    rig(name, &[("mac", "mac"), ("rh2", "linux")])
}

impl Rig {
    /// A ready ticket carrying `labels`.
    fn ticket(&self, labels: &[&str]) -> Ticket {
        let id = ticket(&self.store, "t", &[]).id;
        for label in labels {
            self.store.label(id, label, false).unwrap();
        }
        let row = self.store.ticket(id).unwrap();
        assert_eq!(row.repo, self.repo);
        row
    }

    /// A ticket claimed on `host`, taking its one lane.
    fn fill(&self, host: &str) {
        let id = ticket(&self.store, "filler", &[]).id;
        self.store
            .claim(id, &holder(host), Duration::from_secs(3600))
            .unwrap();
    }

    fn place(&self, ticket: &Ticket) -> Result<String, Unplaced> {
        placement(&self.store, &self.config, &self.shared, ticket, &mut |_| {
            Fit::Fits
        })
        .unwrap()
    }
}

fn placement_rig(name: &str) -> Rig {
    let mut rig = rig(name, &[("host-a", "mac"), ("host-b", "linux")]);
    rig.config
        .repos
        .get_mut(&rig.repo)
        .unwrap()
        .host_for_label
        .clear();
    rig
}

#[test]
fn parked_tickets_are_counted_when_placing_new_work() {
    let rig = placement_rig("kind-parked-placement");
    let mut on_a = Vec::new();
    let mut on_b = None;
    for host in ["host-a", "host-a", "host-a", "host-b"] {
        let parked = rig.ticket(&[]);
        rig.store
            .append_event(parked.id, "placed", &serde_json::json!({"host": host}))
            .unwrap();
        rig.store
            .claim(parked.id, &holder(host), Duration::from_secs(3600))
            .unwrap();
        rig.store
            .append_event(
                parked.id,
                "parked",
                &serde_json::json!({"step": "build", "reason": "environment"}),
            )
            .unwrap();
        if host == "host-a" {
            on_a.push(parked.id);
        } else {
            on_b = Some(parked.id);
        }
    }
    let ready = rig.ticket(&[]);
    assert_eq!(rig.place(&ready), Ok("host-b".to_string()));
    assert!(
        in_flight(&rig.store, &rig.config, &rig.shared, None)
            .unwrap()
            .is_empty()
    );
    // Closed and unparked work is not charged as returning parked work.
    rig.store.close_ticket(on_a[0]).unwrap();
    rig.store
        .append_event(on_a[1], "unparked", &serde_json::json!({"by": "surveyor"}))
        .unwrap();
    // Release its claim too: otherwise it is now active work, not backlog.
    rig.store.release_claim(on_a[1], &holder("host-a")).unwrap();
    assert_eq!(
        rig.place(&ready),
        Ok("host-a".to_string()),
        "equal total load ties in config order"
    );
    rig.store.close_ticket(on_b.unwrap()).unwrap();
    assert_eq!(rig.place(&ready), Ok("host-b".to_string()));
    for reason in ["host_lost", "stopped"] {
        rig.store
            .append_event(
                on_a[2],
                "parked",
                &serde_json::json!({"step": "build", "reason": reason}),
            )
            .unwrap();
    }
    assert_eq!(
        rig.place(&ready),
        Ok("host-a".to_string()),
        "a forgotten worktree will not return, even after another stop"
    );
}

#[test]
fn recurring_machine_fault_holds_new_work_until_success_or_role_unpark() {
    for (outcome, reason) in [
        ("done", "pass_failed"),
        ("approved", "environment"),
        ("findings", "environment"),
        ("role", "pass_failed"),
    ] {
        let mut rig = placement_rig("kind-machine-fault");
        let ready = rig.ticket(&[]);
        let mut last = ready.id;
        for number in 0..3 {
            let parked = rig.ticket(&[]);
            last = parked.id;
            rig.store
                .append_event(parked.id, "placed", &serde_json::json!({"host": "host-a"}))
                .unwrap();
            rig.store.append_event(parked.id, "parked", &serde_json::json!({
                "step": "build", "reason": reason,
                "seen": format!("git clone damaged for t-{number}\nhost: host-a\njob: {number}")
            })).unwrap();
            // No returning work to bias the score: this checks the fault
            // hold itself rather than the parked-pressure regression.
            rig.store
                .append_event(parked.id, "close.requested", &serde_json::json!({}))
                .unwrap();
            assert_eq!(
                rig.place(&ready),
                Ok(if number < 2 { "host-a" } else { "host-b" }.to_string())
            );
            if number < 2 {
                rig.clock.advance(Duration::from_secs(15 * 60));
            }
        }
        let hold = rig
            .store
            .open_conditions()
            .unwrap()
            .into_iter()
            .find(|condition| condition.name == "host:host-a:placement")
            .unwrap();
        assert_eq!(hold.role, rig.config.alerts.host.first());
        assert!(hold.alerted);
        assert!(hold.detail.unwrap().contains("git clone damaged"));
        // A hold does not simply time out, and survives a fresh store read.
        rig.store = Store::open(&rig.config.database, rig.clock.clone())
            .unwrap()
            .with_routing(rig.config.park_routing());
        let elsewhere = rig.ticket(&[]);
        rig.store
            .append_event(
                elsewhere.id,
                "placed",
                &serde_json::json!({"host": "host-b"}),
            )
            .unwrap();
        rig.store
            .append_event(
                elsewhere.id,
                "job.ended",
                &serde_json::json!({"job": 0, "outcome": "done"}),
            )
            .unwrap();
        rig.clock.advance(Duration::from_secs(3600));
        assert_eq!(rig.place(&ready), Ok("host-b".to_string()));
        let mut marked = ready.clone();
        marked.host_mark = Some("host-a".to_string());
        assert_eq!(rig.place(&marked), Ok("host-a".to_string()));
        rig.fill("host-b");
        assert_eq!(
            rig.place(&ready),
            Ok("host-a".to_string()),
            "all free hosts held: fall back"
        );
        for id in rig.store.held_by(&holder("host-b")).unwrap() {
            rig.store.release_claim(id, &holder("host-b")).unwrap();
        }
        assert_eq!(rig.place(&ready), Ok("host-b".to_string()));
        if outcome != "role" {
            // A job on this host clears it even when its ticket and run
            // belong to another host (as for a remote check).
            let run = rig.store.start_run(elsewhere.id, "host-b").unwrap();
            let job = rig
                .store
                .new_job(run, elsewhere.id, crate::ports::job_runner::JobKind::Build)
                .unwrap();
            rig.store.set_job_host(job.id, "host-a").unwrap();
            rig.store
                .append_event(
                    elsewhere.id,
                    "job.ended",
                    &serde_json::json!({"job": job.id, "outcome": outcome}),
                )
                .unwrap();
        } else {
            rig.store
                .append_event(last, "unparked", &serde_json::json!({"by": "surveyor"}))
                .unwrap();
        }
        assert_eq!(rig.place(&ready), Ok("host-a".to_string()));
        assert!(
            !rig.store
                .open_conditions()
                .unwrap()
                .iter()
                .any(|condition| condition.name == "host:host-a:placement")
        );
    }
}

#[test]
fn unplaced_and_forgotten_tickets_do_not_clear_fault_holds() {
    let rig = placement_rig("kind-forgotten-fault");
    for host in ["host-a", "host-b"] {
        for _ in 0..3 {
            let t = rig.ticket(&[]);
            rig.store
                .append_event(t.id, "placed", &serde_json::json!({"host": host}))
                .unwrap();
            rig.store
                .append_event(
                    t.id,
                    "parked",
                    &serde_json::json!({
                        "step": "build", "reason": "environment", "seen": "broken clone"
                    }),
                )
                .unwrap();
        }
    }
    let held = || rig.store.placement_faults("host-a").unwrap();
    assert_eq!(held().len(), 2);
    let forgotten = rig.ticket(&[]);
    rig.store
        .append_event(
            forgotten.id,
            "placed",
            &serde_json::json!({"host": "host-b"}),
        )
        .unwrap();
    rig.store
        .append_event(
            forgotten.id,
            "parked",
            &serde_json::json!({"reason": "host_lost"}),
        )
        .unwrap();
    rig.store
        .append_event(
            forgotten.id,
            "unparked",
            &serde_json::json!({"by": "surveyor"}),
        )
        .unwrap();
    let unplaced = rig.ticket(&[]);
    rig.store
        .append_event(
            unplaced.id,
            "unparked",
            &serde_json::json!({"by": "surveyor"}),
        )
        .unwrap();
    assert_eq!(held().len(), 2, "neither unpark identifies a host");
    rig.store
        .append_event(
            forgotten.id,
            "placed",
            &serde_json::json!({"host": "host-b"}),
        )
        .unwrap();
    rig.store
        .append_event(
            forgotten.id,
            "unparked",
            &serde_json::json!({"by": "surveyor"}),
        )
        .unwrap();
    let holds = held();
    assert!(holds.contains_key("host-a"));
    assert!(
        !holds.contains_key("host-b"),
        "a new placement identifies the host again"
    );
    let legacy = rig.ticket(&[]);
    rig.store
        .append_event(legacy.id, "claim.done", &serde_json::json!({}))
        .unwrap();
    rig.store
        .append_event(
            legacy.id,
            "unparked",
            &serde_json::json!({"by": "surveyor"}),
        )
        .unwrap();
    assert!(
        held().is_empty(),
        "a legacy claim identifies the service host"
    );
    for _ in 0..3 {
        let t = rig.ticket(&[]);
        rig.store
            .append_event(
                t.id,
                "parked",
                &serde_json::json!({
                    "reason": "environment", "seen": "broken clone"
                }),
            )
            .unwrap();
    }
    assert!(
        held().is_empty(),
        "parks without a host do not create a hold"
    );
}

#[test]
fn different_faults_repeated_tickets_and_old_parks_do_not_hold_a_host() {
    for spaced in [false, true] {
        let rig = placement_rig("kind-different-faults");
        let ready = rig.ticket(&[]);
        let faults = if spaced {
            ["clone damaged"; 3]
        } else {
            ["clone damaged", "disk full", "permission refused"]
        };
        for fault in faults {
            let parked = rig.ticket(&[]);
            rig.store
                .append_event(parked.id, "placed", &serde_json::json!({"host": "host-a"}))
                .unwrap();
            for _ in 0..3 {
                rig.store.append_event(parked.id, "parked", &serde_json::json!({"step": "build", "reason": "environment", "seen": fault})).unwrap();
            }
            rig.store
                .append_event(parked.id, "close.requested", &serde_json::json!({}))
                .unwrap();
            assert_eq!(rig.place(&ready), Ok("host-a".to_string()));
            if spaced {
                rig.clock.advance(Duration::from_secs(31 * 60));
            }
        }
        assert!(
            !rig.store
                .open_conditions()
                .unwrap()
                .iter()
                .any(|condition| condition.name == "host:host-a:placement")
        );
    }
}

/// A labelled ticket goes to the Mac, and stays there with its lane taken
/// while rh2 has one free; a tick gives it the lane wait with the rule.
#[test]
fn a_labelled_ticket_waits_for_the_mac_with_rh2_free() {
    let rig = mac_and_rh2("kind-labelled-waits");
    let labelled = rig.ticket(&[LABEL]);
    assert_eq!(rig.place(&labelled), Ok("mac".to_string()));

    rig.fill("mac");
    assert_eq!(rig.place(&labelled), Ok("mac".to_string()), "not rh2");
    let lanes = Arc::new(Idle);
    let mut dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        lanes,
        rig.shared.clone(),
    )
    .unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    let open = rig
        .store
        .open_wait(labelled.id)
        .unwrap()
        .expect("a wait row");
    assert_eq!(open.reason, "lane_cap", "{open:?}");
    assert_eq!(open.host.as_deref(), Some("mac"), "{open:?}");
    let detail = open.detail.unwrap_or_default();
    assert!(
        detail.ends_with("; waits for a lane on a mac host (area:app)"),
        "{detail}"
    );
    assert!(
        !rig.store
            .held_by(&holder("rh2"))
            .unwrap()
            .contains(&labelled.id)
    );
}

/// An unlabelled ticket takes rh2 over the Mac while both have a lane free,
/// and with the key unset goes where it always did: the first in order.
#[test]
fn an_unlabelled_ticket_takes_rh2_over_the_mac() {
    let mut rig = mac_and_rh2("kind-unlabelled-rh2");
    let plain = rig.ticket(&[]);
    assert_eq!(rig.place(&plain), Ok("rh2".to_string()));

    let repo = rig.repo.clone();
    rig.config
        .repos
        .get_mut(&repo)
        .unwrap()
        .host_for_label
        .clear();
    assert_eq!(rig.place(&plain), Ok("mac".to_string()), "config order");
}

/// With every other lane taken, an unlabelled ticket takes the Mac's.
#[test]
fn an_unlabelled_ticket_takes_the_mac_when_every_other_lane_is_taken() {
    let rig = mac_and_rh2("kind-unlabelled-mac");
    rig.fill("rh2");
    assert_eq!(rig.place(&rig.ticket(&[])), Ok("mac".to_string()));
}

/// A host past its guard has no free lane: the unlabelled ticket takes the
/// Mac.
#[test]
fn an_unlabelled_ticket_with_rh2_past_its_guard_takes_the_mac() {
    let rig = mac_and_rh2("kind-unlabelled-guard");
    rig.shared.slots("rh2").set_gauges(Some(Gauges {
        cpu_pressure: Some(85),
        max_cpu_pressure: Some(40),
        ..Default::default()
    }));
    assert!(rig.shared.slots("rh2").past_a_limit().is_some());
    assert_eq!(rig.place(&rig.ticket(&[])), Ok("mac".to_string()));
}

/// A `host:` mark overrides the label.
#[test]
fn a_host_mark_overrides_the_label() {
    let rig = mac_and_rh2("kind-marked");
    let mut marked = rig.ticket(&[LABEL]);
    marked.host_mark = Some("rh2".to_string());
    assert_eq!(rig.place(&marked), Ok("rh2".to_string()));
}

/// Labels naming two kinds hold the ticket; two naming one kind are that
/// kind.
#[test]
fn labels_naming_two_kinds_hold_the_ticket() {
    let mut rig = mac_and_rh2("kind-both");
    let repo = rig.repo.clone();
    let rules = &mut rig.config.repos.get_mut(&repo).unwrap().host_for_label;
    rules.insert("area:server".to_string(), HostKind::Linux);
    rules.insert("area:ios".to_string(), HostKind::Mac);
    let both = rig.ticket(&[LABEL, "area:server"]);
    let held = rig.place(&both).unwrap_err();
    assert_eq!(
        held.to_string(),
        "labels name both mac and linux; remove one"
    );
    assert_eq!(held.reason(), Reason::Host);

    let one_kind = rig.ticket(&[LABEL, "area:ios"]);
    assert_eq!(rig.place(&one_kind), Ok("mac".to_string()));
}

/// With no Mac connected, a labelled ticket waits rather than taking rh2,
/// and its line says so.
#[test]
fn a_labelled_ticket_with_no_mac_connected_waits() {
    let rig = rig("kind-no-mac", &[("rh2", "linux")]);
    let waits = rig.place(&rig.ticket(&[LABEL])).unwrap_err();
    assert_eq!(
        waits.to_string(),
        format!(
            "waits for a lane on a mac host (area:app): no connected mac host lists {}",
            rig.repo
        )
    );
    assert_eq!(waits.reason(), Reason::Host);
    assert_eq!(rig.place(&rig.ticket(&[])), Ok("rh2".to_string()));
}

/// A lane-wait move keeps the preference: an unlabelled ticket waiting on a
/// full Linux host moves to the other Linux host with a lane, not to the Mac
/// that ties it on lanes and comes first in config order; a labelled one
/// moves only to the Mac.
#[test]
fn a_lane_wait_move_spares_the_mac_for_an_unlabelled_ticket() {
    let rig = rig(
        "kind-move",
        &[("mac", "mac"), ("rh2", "linux"), ("rh3", "linux")],
    );
    rig.fill("rh2");
    let dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        Arc::new(Idle),
        rig.shared.clone(),
    )
    .unwrap();
    let plan = dispatcher.plan().unwrap();
    let plain = rig.ticket(&[]);
    let to = dispatcher.move_target(&plain, "rh2", &plan, None).unwrap();
    assert_eq!(to.as_deref(), Some("rh3"));

    let labelled = rig.ticket(&[LABEL]);
    let to = dispatcher
        .move_target(&labelled, "rh2", &plan, None)
        .unwrap();
    assert_eq!(to.as_deref(), Some("mac"));

    rig.fill("rh3");
    let plan = dispatcher.plan().unwrap();
    let to = dispatcher.move_target(&plain, "rh2", &plan, None).unwrap();
    assert_eq!(
        to, None,
        "the ready labelled ticket keeps the Mac for its own work"
    );
    rig.store.label(labelled.id, LABEL, true).unwrap();
    let to = dispatcher.move_target(&plain, "rh2", &plan, None).unwrap();
    assert_eq!(
        to.as_deref(),
        Some("mac"),
        "the Mac when it has no work of its own"
    );
}

/// A ticket already placed on a Linux host, whose labels now need the Mac
/// (the key set or a label added since), waits there with the rule's words:
/// no pass runs on rh2, and its worktree is not moved.
#[test]
fn a_ticket_placed_on_the_wrong_kind_waits_instead_of_running() {
    let rig = mac_and_rh2("kind-pinned");
    let labelled = rig.ticket(&[LABEL]);
    rig.store
        .append_event(labelled.id, PLACED, &serde_json::json!({ "host": "rh2" }))
        .unwrap();
    let mut dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        Arc::new(Idle),
        rig.shared.clone(),
    )
    .unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    let open = rig.store.open_wait(labelled.id).unwrap().expect("a wait");
    assert_eq!(open.reason, "host", "{open:?}");
    assert_eq!(open.host.as_deref(), Some("rh2"), "{open:?}");
    let detail = open.detail.unwrap_or_default();
    assert!(
        detail.contains("labelled area:app for a mac host"),
        "{detail}"
    );
    assert!(rig.store.jobs(labelled.id).unwrap().is_empty());
}

#[test]
fn a_ticket_placed_on_a_host_of_unknown_kind_waits_instead_of_running() {
    // A worker that reports an OS that is neither kind, as one too old to
    // say would: the rule cannot show it is a mac, and has no fallback.
    let rig = rig("kind-unknown", &[("mac", "mac"), ("rh2", "plan9")]);
    let labelled = rig.ticket(&[LABEL]);
    rig.store
        .append_event(labelled.id, PLACED, &serde_json::json!({ "host": "rh2" }))
        .unwrap();
    let mut dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        Arc::new(Idle),
        rig.shared.clone(),
    )
    .unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    let open = rig.store.open_wait(labelled.id).unwrap().expect("a wait");
    assert_eq!(open.reason, "host", "{open:?}");
    assert_eq!(open.host.as_deref(), Some("rh2"), "{open:?}");
    let detail = open.detail.unwrap_or_default();
    assert!(detail.contains("whose kind is not known"), "{detail}");
    assert!(rig.store.jobs(labelled.id).unwrap().is_empty());
}

#[test]
fn a_ticket_holding_a_claim_on_the_wrong_kind_waits_instead_of_running() {
    let rig = mac_and_rh2("kind-claimed");
    let labelled = rig.ticket(&[LABEL]);
    rig.store
        .append_event(labelled.id, PLACED, &serde_json::json!({ "host": "rh2" }))
        .unwrap();
    rig.store
        .claim(
            labelled.id,
            &crate::dispatcher::holder("rh2"),
            Duration::from_secs(3600),
        )
        .unwrap();
    let mut dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        Arc::new(Idle),
        rig.shared.clone(),
    )
    .unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    let open = rig.store.open_wait(labelled.id).unwrap().expect("a wait");
    assert_eq!(open.reason, "host", "{open:?}");
    assert_eq!(open.host.as_deref(), Some("rh2"), "{open:?}");
    let detail = open.detail.unwrap_or_default();
    assert!(
        detail.contains("labelled area:app for a mac host"),
        "{detail}"
    );
    assert!(rig.store.jobs(labelled.id).unwrap().is_empty());
}
