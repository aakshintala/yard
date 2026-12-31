//! The waits of tickets whose worktree is on a rented host that sleeps, and
//! what asks for it (machines.md section 3, worker.md section 6b).

use super::wait_rows::{Rig, reasons, rig_with};
use super::*;
use crate::ports::github::{Check, CheckState, Mergeable, PrSnapshot, PrState};
use crate::store::machine_asks::{ASLEEP, UP};
use crate::store::machines::RentedMachine;
use crate::store::{Reason, Waiting};

const RENTED: &str = "rented-1";

/// The service host, and a rented one whose machine is `wanted`.
fn rig(name: &str, wanted: &str) -> Rig {
    let rig = rig_with(name, 2, |config| {
        let mut host = config.hosts[&config.service.host].clone();
        host.worker_token = Some(PathBuf::from("token"));
        host.rented = Some(crate::config::rentals::RentedHost {
            rental: "boat".into(),
            size: "default".into(),
            idle_minutes: 20,
            monthly_limit_usd: crate::config::Fraction(40.0),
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
