//! Tickets placed on a rented host that sleeps, their waits, and what asks
//! for it (machines.md section 3, worker.md section 6b).

use super::wait_rows::{Rig, reasons, rig_with};
use super::*;
use crate::ports::github::{Check, CheckState, Mergeable, PrSnapshot, PrState};
use crate::service::deploy::HostUpdate;
use crate::store::machine_asks::{ASLEEP, UP};
use crate::store::machines::{MachineCapacity, RentedMachine};
use crate::store::{Reason, Waiting};

const RENTED: &str = "rented-1";

/// The service host, and a rented one whose machine is `wanted`.
fn rig(name: &str, wanted: &str) -> Rig {
    rig_edited(name, wanted, |_| {})
}

fn rig_edited(name: &str, wanted: &str, edit: impl FnOnce(&mut Config)) -> Rig {
    let rig = rig_with(name, 2, |config| {
        edit(config);
        let mut host = config.hosts[&config.service.host].clone();
        host.worker_token = Some(PathBuf::from("token"));
        host.rented = Some(crate::config::rentals::RentedHost {
            rental: "boat".into(),
            size: "default".into(),
            idle_minutes: 20,
            monthly_limit_usd: crate::config::Fraction(100.0),
            toolchain: None,
        });
        config.hosts.insert(RENTED.into(), host);
        for repo in config.repos.values_mut() {
            repo.required_checks = vec!["test".into()];
        }
    });
    let machine = RentedMachine {
        id: 0,
        host: RENTED.into(),
        service: "boat".into(),
        service_id: Some("m-1".into()),
        label: "yard-rented-1".into(),
        wanted: wanted.into(),
        why: "idle".into(),
        setup_step: None,
        leaving_step: None,
        question: "none".into(),
        size: "default".into(),
        hourly_price: 0.036,
        storage_price: 0.0,
        plan: "$20 a month".into(),
        monthly_limit: 40.0,
        gone: false,
    };
    rig.store.create_rented_machine(&machine).unwrap();
    rig
}

/// A ticket whose worktree is on the rented host.
fn placed(rig: &Rig) -> TicketId {
    let id = ticket(&rig.store, "placed", &[]).id;
    let host = json!({"host": RENTED});
    let event = crate::values::constants::PLACED;
    rig.store.append_event(id, event, &host).unwrap();
    id
}

fn open(rig: &Rig, id: TicketId) -> (String, Option<String>) {
    let open = rig.store.open_wait(id).unwrap().expect("no open row");
    assert_eq!(open.host.as_deref(), Some(RENTED));
    (open.reason, open.cause)
}

fn waking(cause: &str) -> (String, Option<String>) {
    ("host_waking".into(), Some(cause.into()))
}

/// What a person can still do nothing about is no "not connected": the row
/// says the host is on its way, and it is what wakes the machine.
#[test]
fn a_ticket_on_a_sleeping_rented_host_waits_for_it_to_wake() {
    let mut rig = rig("waking-row", ASLEEP);
    let (works, closes) = (placed(&rig), placed(&rig));
    let close = json!({"by": "owner", "reason": "not needed"});
    rig.store
        .request_close(closes, "close.requested", &close)
        .unwrap();
    rig.tick();
    assert_eq!(open(&rig, works), waking("starting"));
    assert_eq!(open(&rig, closes), waking("starting"));

    let edit = |edit: &dyn Fn(&mut RentedMachine)| {
        let mut machine = rig.store.live_rented_machine(RENTED).unwrap().unwrap();
        edit(&mut machine);
        rig.store.update_rented_machine(&machine).unwrap();
    };
    edit(&|machine| {
        machine.wanted = UP.into();
        machine.setup_step = Some("tools".into());
    });
    rig.advance(60);
    rig.tick();
    assert_eq!(open(&rig, works), waking("setup"));
}

/// Nothing wakes a machine yard holds: its tickets wait on a missing host.
#[test]
fn a_ticket_on_a_held_rented_host_waits_on_the_host() {
    let mut rig = rig("waking-held", ASLEEP);
    let id = placed(&rig);
    let machine = rig.store.live_rented_machine(RENTED).unwrap().unwrap();
    let mut watch = rig.store.machine_watch(machine.id).unwrap();
    watch.held = true;
    rig.store.put_machine_watch(machine.id, &watch).unwrap();
    rig.tick();
    assert_eq!(open(&rig, id).0, "host");
}

/// The host slept while checks ran. The ticket keeps its row until they end,
/// and no pass runs there to see that: the PR refresh does.
#[test]
fn checks_that_end_ask_their_sleeping_host_up() {
    let mut rig = rig("waking-ci", ASLEEP);
    let id = placed(&rig);
    let pr = json!({"pr": 1});
    rig.store.append_event(id, "open_pr.done", &pr).unwrap();
    let read = |state| PrSnapshot {
        head: crate::types::CommitSha("c1".into()),
        state: PrState::Open,
        checks: vec![Check {
            name: "test".into(),
            state,
            conclusion: None,
            run: None,
            queued: false,
            platform: None,
        }],
        mergeable: Mergeable::Mergeable,
        merge_commit: None,
        behind: false,
        draft: false,
    };
    rig.pr(read(CheckState::Pending));
    rig.tick();
    let ci = Waiting::new(Reason::Ci).holding(true);
    rig.store.wait_set(id, &ci).unwrap();
    rig.advance(120);
    rig.tick();
    assert_eq!(reasons(&rig.rows(id)).last(), Some(&"ci"));

    rig.pr(read(CheckState::Passed));
    rig.advance(120);
    rig.tick();
    assert_eq!(open(&rig, id), waking("starting"));
}

/// What the rented host's worker last said, kept while its machine sleeps.
fn reported(rig: &Rig, lanes: u32, system: &str) {
    let machine = rig.store.live_rented_machine(RENTED).unwrap().unwrap();
    let capacity = MachineCapacity {
        lanes: Some(lanes),
        repos: rig.config.repos.keys().cloned().collect(),
        system: Some(system.into()),
    };
    rig.store
        .put_machine_capacity(machine.id, &capacity)
        .unwrap();
}

/// The machine costs money only when no connected host has a lane, and one
/// lane there is never promised to two tickets.
#[test]
fn a_new_ticket_wakes_a_sleeping_host_only_when_no_other_has_a_lane() {
    let mut rig = rig("waking-new", ASLEEP);
    reported(&rig, 1, "linux");
    rig.filler("busy");
    let runs = ticket(&rig.store, "runs", &[]).id;
    rig.script(runs, vec![super::wait_rows::ci()]);
    let wakes = ticket(&rig.store, "wakes", &[]).id;
    let waits = ticket(&rig.store, "waits", &[]).id;
    rig.tick();
    assert_eq!(open(&rig, wakes), waking("starting"));
    let wait = rig.store.open_wait(waits).unwrap().unwrap();
    assert_ne!(wait.reason, "host_waking");
    let ran = rig.store.open_wait(runs).unwrap();
    assert!(ran.is_none_or(|row| row.host.as_deref() != Some(RENTED)));
    // Nothing of it is on that disk, so a lane that frees takes it.
    assert_eq!(rig.store.placed_on(wakes).unwrap(), None);
}

/// No machine is woken for a ticket that could not run there or may not
/// start, nor one that yard holds.
#[test]
fn a_ticket_that_cannot_run_there_wakes_no_machine() {
    for case in ["kind", "repo", "held", "limit", "marked"] {
        let mut rig = rig_edited(&format!("no-wake-{case}"), ASLEEP, |config| {
            for repo in config.repos.values_mut() {
                let mac = crate::config::HostKind::Mac;
                repo.host_for_label.insert("area:app".into(), mac);
            }
            if case == "limit" {
                config.started_limit = Some(0);
            }
        });
        reported(&rig, 1, "linux");
        for title in ["one", "two"] {
            rig.filler(title);
        }
        let machine = rig.store.live_rented_machine(RENTED).unwrap().unwrap();
        let mut watch = rig.store.machine_watch(machine.id).unwrap();
        let id = ticket(&rig.store, "new", &[]).id;
        match case {
            "kind" => rig.store.label(id, "area:app", false).map(|_| ()).unwrap(),
            "repo" => {
                let none = MachineCapacity {
                    lanes: Some(1),
                    repos: Vec::new(),
                    system: None,
                };
                rig.store.put_machine_capacity(machine.id, &none).unwrap();
            }
            "held" => watch.held = true,
            "marked" => watch.only_marked = true,
            _ => {}
        }
        rig.store.put_machine_watch(machine.id, &watch).unwrap();
        rig.tick();
        let wait = rig.store.open_wait(id).unwrap().unwrap();
        assert_ne!(wait.reason, "host_waking", "{case}");
    }
}

fn no_money(cause: &str) -> (String, Option<String>) {
    ("host_spend".into(), Some(cause.into()))
}

/// A month's money that is used up holds both kinds of ticket, and says so
/// rather than that the host wakes. A yes to a higher limit, or a new month,
/// lets both go on.
#[test]
fn the_monthly_limit_holds_new_and_started_tickets_until_there_is_money() {
    for higher in [true, false] {
        let mut rig = rig(&format!("limit-{higher}"), ASLEEP);
        reported(&rig, 2, "linux");
        for title in ["one", "two"] {
            rig.filler(title);
        }
        let now = rig.store.now().0;
        let run = rig.store.begin_machine_run(1, now, 50.0).unwrap();
        rig.advance(3600);
        rig.store.end_machine_run(run, rig.store.now().0).unwrap();
        let started = placed(&rig);
        let new = ticket(&rig.store, "new", &[]).id;
        rig.tick();
        for id in [started, new] {
            assert_eq!(open(&rig, id), no_money("limit"), "{id}");
        }
        assert_eq!(rig.store.placed_on(new).unwrap(), None);
        if higher {
            let mut row = rig.store.live_rented_machine(RENTED).unwrap().unwrap();
            row.monthly_limit = 100.0;
            rig.store.update_machine_yes(&row).unwrap();
        } else {
            rig.advance(31 * 24 * 3600);
        }
        rig.tick();
        for id in [started, new] {
            assert_eq!(open(&rig, id), waking("starting"), "{id}, higher {higher}");
        }
    }
}

/// With money for two hours, work that is on the machine goes on, and no new
/// ticket starts what could not end there.
#[test]
fn too_few_hours_hold_only_a_new_ticket() {
    let mut rig = rig("few-hours", ASLEEP);
    reported(&rig, 2, "linux");
    for title in ["one", "two"] {
        rig.filler(title);
    }
    let now = rig.store.now().0;
    let run = rig
        .store
        .begin_machine_run(1, now, 40.0 - 2.0 * 0.036)
        .unwrap();
    rig.advance(3600);
    rig.store.end_machine_run(run, rig.store.now().0).unwrap();
    let started = placed(&rig);
    let new = ticket(&rig.store, "new", &[]).id;
    rig.tick();
    assert_eq!(open(&rig, started), waking("starting"));
    assert_eq!(open(&rig, new), no_money("limit"));
}

/// A start still to be sent takes its charge from the hours a new ticket has;
/// once sent it is in the count, and is not taken twice.
#[test]
fn a_start_still_to_come_is_charged_before_a_new_ticket_is_placed() {
    for sent in [false, true] {
        let mut rig = rig(
            &format!("start-charge-{sent}"),
            if sent { UP } else { ASLEEP },
        );
        reported(&rig, 2, "linux");
        for title in ["one", "two"] {
            rig.filler(title);
        }
        // Four hours at a dollar are left, as a ticket needs, and a start
        // costs one more.
        let mut row = rig.store.live_rented_machine(RENTED).unwrap().unwrap();
        (row.hourly_price, row.monthly_limit) = (1.0, if sent { 5.5 } else { 4.5 });
        rig.store.update_machine_yes(&row).unwrap();
        let mut watch = rig.store.machine_watch(1).unwrap();
        watch.start_charge = 1.0;
        rig.store.put_machine_watch(1, &watch).unwrap();
        if sent {
            let now = rig.store.now().0;
            rig.store.begin_machine_op(1, "start", "key", now).unwrap();
            rig.store.begin_machine_run(1, now, 1.0).unwrap();
            rig.advance(60);
        }
        let new = ticket(&rig.store, "new", &[]).id;
        rig.tick();
        let wait = open(&rig, new);
        match sent {
            true => assert_eq!(wait.0, "host_waking"),
            false => assert_eq!(wait, no_money("limit")),
        }
    }
}

/// The close that shows new tickets to need more hours than there is money
/// for counts from the next tick.
#[test]
fn a_close_that_raises_the_hours_a_ticket_needs_holds_the_next_at_once() {
    let mut rig = rig("more-hours", ASLEEP);
    reported(&rig, 2, "linux");
    let mut long: Vec<_> = (0..10).map(|_| placed(&rig)).collect();
    rig.advance(30 * 3600);
    let close = |store: &Store, id: TicketId| {
        let done = json!({});
        store.append_event(id, "after_merge.done", &done).unwrap();
        crate::store::testing::execute(
            store,
            "UPDATE tickets SET state = 'closed' WHERE id = ?1",
            [id.0],
        );
    };
    let last = long.pop().unwrap();
    long.into_iter().for_each(|id| close(&rig.store, id));
    // Money for ten hours is left.
    let now = rig.store.now().0;
    let run = rig
        .store
        .begin_machine_run(1, now, 40.0 - 10.0 * 0.036)
        .unwrap();
    rig.advance(3600);
    rig.store.end_machine_run(run, rig.store.now().0).unwrap();
    for title in ["one", "two"] {
        rig.filler(title);
    }
    let new = ticket(&rig.store, "new", &[]).id;
    rig.tick();
    assert_eq!(open(&rig, new), waking("starting"), "nine say nothing");
    close(&rig.store, last);
    rig.advance(60);
    rig.tick();
    assert_eq!(open(&rig, new), no_money("limit"));
}

/// No price within the yes: the ticket says that, and not that its host wakes.
#[test]
fn a_ticket_waits_for_a_price_yard_may_pay() {
    let mut rig = rig("no-price", ASLEEP);
    reported(&rig, 2, "linux");
    let mut watch = rig.store.machine_watch(1).unwrap();
    watch.no_price = true;
    rig.store.put_machine_watch(1, &watch).unwrap();
    let started = placed(&rig);
    rig.tick();
    assert_eq!(open(&rig, started), no_money("price"));
}

/// A machine that wakes on an old build is refused until its helper has put
/// yardd's in. When the helper cannot, waiting for it would never end.
#[test]
fn a_ticket_waits_for_the_update_of_its_host_and_not_for_one_that_failed() {
    let mut rig = rig("waking-updating", UP);
    let id = placed(&rig);
    let helpers = |rig: &Rig, update| rig.shared.helpers.note_update(RENTED, update);
    helpers(&rig, Some(HostUpdate::Going));
    rig.tick();
    assert_eq!(open(&rig, id), waking("updating"));

    helpers(&rig, Some(HostUpdate::Failed));
    rig.advance(60);
    rig.tick();
    assert_eq!(open(&rig, id).0, "host");
}

/// A yes to delete can land after a tick read which machines rest. A ticket
/// placed on that machine then would be lost with its disk.
#[test]
fn no_ticket_is_placed_on_a_machine_that_is_leaving() {
    use crate::gauges::Gauges;
    use crate::ports::job_runner::remote::Connection;
    use crate::worker::protocol::Message;
    use std::net::{TcpListener, TcpStream};

    for (name, wanted, leaving) in [
        ("leaving-not", UP, None),
        ("leaving-yes", "deleted", None),
        ("leaving-step", UP, Some("drained")),
    ] {
        let mut rig = rig(name, UP);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let _peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let connection = Arc::new(Connection::new(RENTED, listener.accept().unwrap().0));
        let id = ticket(&rig.store, "new", &[]).id;
        let row = rig.store.ticket(id).unwrap();
        connection.receive(Message::Capacity {
            lanes: Some(2),
            builds: Some(1),
            jobs: None,
            repos: vec![row.repo.clone()],
            only_marked: false,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
            os: None,
            split: false,
        });
        assert!(rig.shared.workers.insert(connection));
        rig.shared.slots(RENTED).set_gauges(Some(Gauges::default()));
        // Only the rented host may take it, and the tick's reading says it can.
        rig.dispatcher.config.hosts.retain(|host, _| host == RENTED);
        let mut machine = rig.store.live_rented_machine(RENTED).unwrap().unwrap();
        machine.wanted = wanted.into();
        machine.leaving_step = leaving.map(String::from);
        rig.store.update_rented_machine(&machine).unwrap();
        let placed = placement(
            &rig.store,
            &rig.dispatcher.config,
            &rig.shared,
            &row,
            &mut |_| Fit::Fits,
        )
        .unwrap();
        let takes = wanted == UP && leaving.is_none();
        assert_eq!(placed.ok().as_deref(), takes.then_some(RENTED), "{name}");
    }
}
