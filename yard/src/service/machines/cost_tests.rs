//! The month's count (machines.md section 4, "The count").

use super::*;
use crate::store::machines::MachineCost;
use crate::store::testing;

const HOUR: i64 = 3_600_000;
/// 2027-01-01 00:00 UTC.
const NEW_YEAR: i64 = 1_798_761_600_000;

/// A machine at a dollar an hour, with `storage` a month.
fn rented(store: &Store, storage: f64) -> RentedMachine {
    let row = RentedMachine {
        id: 0,
        host: "rented-1".into(),
        service: "boat".into(),
        service_id: Some("m-1".into()),
        label: "yard-rented-1".into(),
        wanted: "up".into(),
        why: "work".into(),
        setup_step: None,
        leaving_step: None,
        question: "none".into(),
        size: "default".into(),
        hourly_price: 1.0,
        storage_price: storage,
        plan: "basic".into(),
        monthly_limit: 20.0,
        gone: false,
    };
    let id = store.create_rented_machine(&row).unwrap();
    store.rented_machine(id).unwrap().unwrap()
}

fn money(store: &Store, machine: &RentedMachine, watch: &MachineWatch, now: i64) -> Money {
    Money::read(store, machine, watch, machine.monthly_limit, now).unwrap()
}

/// A month's end parts one run into two months, in UTC and over a year.
#[test]
fn a_run_over_the_months_end_counts_in_both() {
    let (store, _) = testing::store();
    let machine = rented(&store, 0.0);
    let watch = MachineWatch::default();
    store
        .begin_machine_run(machine.id, NEW_YEAR - 3 * HOUR, 1.0)
        .unwrap();
    let before = money(&store, &machine, &watch, NEW_YEAR - 1);
    assert_eq!(before.month.name, "2026-12");
    assert!((before.spent() - 3.0).abs() < 0.001, "{}", before.spent());
    let after = money(&store, &machine, &watch, NEW_YEAR + 2 * HOUR);
    assert_eq!(after.month.name, "2027-01");
    assert_eq!(after.spent(), 2.0);
}

/// A later price list changes no start that was charged before it. While an
/// answer is missing the higher charge stands, and a start from before
/// charges were kept takes the one of now.
#[test]
fn each_start_counts_at_the_charge_of_its_own_time() {
    let (store, _) = testing::store();
    let machine = rented(&store, 0.0);
    let start = |charges: &[f64]| {
        let op = store
            .begin_machine_op(machine.id, "start", "key", NEW_YEAR)
            .unwrap();
        for charge in charges {
            store.note_start_charge(machine.id, *charge).unwrap();
        }
        store.answer_machine_op(op, "starting", NEW_YEAR).unwrap();
    };
    start(&[2.0]);
    start(&[1.0, 3.0, 0.0]);
    start(&[]);
    let spent = |start_charge| {
        let watch = MachineWatch {
            start_charge,
            ..MachineWatch::default()
        };
        money(&store, &machine, &watch, NEW_YEAR + HOUR).spent()
    };
    assert_eq!((spent(0.0), spent(0.5)), (5.0, 5.5));
}

/// The service's figure has the storage charged so far in it: that is not
/// added again, and what the month will still charge is set aside.
#[test]
fn a_figure_with_storage_in_it_is_charged_no_storage_again() {
    let (store, _) = testing::store();
    let machine = rented(&store, 4.0);
    // January has 744 hours: a quarter of it is left.
    let read = NEW_YEAR + 558 * HOUR;
    let cost = MachineCost {
        month: "2027-01".into(),
        service_cost: Some(10.0),
        told: false,
    };
    store.put_machine_cost(machine.id, &cost).unwrap();
    let watch = MachineWatch {
        cost_read_at: Some(read),
        ..MachineWatch::default()
    };
    let money = money(&store, &machine, &watch, read);
    assert_eq!(money.spent(), 10.0);
    // Of $20: ten are used and one more goes to storage.
    assert_eq!(money.lasts_until() - read, 9 * HOUR);
}

/// Storage counts for the whole month at once, a start for each call but a
/// refused one, and what is left is what neither they nor the wake that keeps
/// the disk need.
#[test]
fn storage_and_each_start_are_charged_and_the_wake_is_set_aside() {
    let (store, _) = testing::store();
    let machine = rented(&store, 5.0);
    let watch = MachineWatch {
        start_charge: 0.5,
        keeps_disk: true,
        ..MachineWatch::default()
    };
    let sent = |answer: Option<&str>| {
        let op = store
            .begin_machine_op(machine.id, "start", "key", NEW_YEAR)
            .unwrap();
        if let Some(answer) = answer {
            store.answer_machine_op(op, answer, NEW_YEAR).unwrap();
        }
    };
    sent(Some("starting"));
    sent(Some("refused: no room"));
    sent(None);
    let run = store.begin_machine_run(machine.id, NEW_YEAR, 1.0).unwrap();
    store.end_machine_run(run, NEW_YEAR + 4 * HOUR).unwrap();
    let money = money(&store, &machine, &watch, NEW_YEAR + 10 * HOUR);
    // Four hours, two starts and the storage.
    assert_eq!(money.spent(), 10.0);
    // Ten dollars less a start and ten minutes: 9 h 20 min.
    let lasts = money.lasts_until() - (NEW_YEAR + 10 * HOUR);
    assert_eq!(lasts, 9 * HOUR + HOUR / 3);
    assert!(money.takes_new(9.3) && !money.takes_new(9.4));
}
