//! Prevent wasted rental spend, double booking and incorrect ticket bills.
use super::*;
use crate::store::testing::{store, ticket};
use crate::values::ids::Timestamp;
use crate::values::rental::Limits;

fn limits() -> crate::values::rental::Result<Limits> {
    Ok(Limits {
        hours_remaining: Some(100.0),
        period_end: Some("2027-01-01".into()),
        hourly_dollars: Some(0.036),
    })
}

fn run(key: &str, machine: &str) -> CheckMachineReservation {
    // One hour including preparation and idle time, at one dollar/hour.
    CheckMachineReservation {
        key: key.into(),
        machine: machine.into(),
        head: CommitSha("head".into()),
        base: CommitSha("base".into()),
        max_seconds: 3600,
        hourly_dollars: 1.0,
    }
}
fn bill(key: &str, machine: &str, dollars: f64) -> CheckMachineUsage {
    CheckMachineUsage {
        paid_until_ms: 0,
        key: key.into(),
        machine: machine.into(),
        seconds: 1800,
        dollars,
        result: CheckMachineResult::Pass,
        correction: false,
    }
}

#[test]
fn simultaneous_reservations_share_budget_and_never_share_a_machine() {
    for machines in [2, 3] {
        let (store, _) = store();
        let limits = limits();
        let mut tickets = Vec::new();
        for i in 0..machines {
            let id = ticket(&store, "check", &[]).id;
            let request = run(&format!("job-{i}"), &format!("machine-{i}"));
            assert!(
                store
                    .reserve_check_machine(id, &request, machines as f64, &limits)
                    .unwrap()
            );
            // A retry cannot start a second command, even on a different ticket.
            assert!(
                !store
                    .reserve_check_machine(id, &request, machines as f64, &limits)
                    .unwrap()
            );
            tickets.push(id);
        }
        let next = ticket(&store, "next check", &[]).id;
        assert!(
            !store
                .reserve_check_machine(next, &run("next", "free"), machines as f64, &limits)
                .unwrap()
        );
        // Even a larger budget cannot book an occupied machine.
        assert!(
            !store
                .reserve_check_machine(next, &run("next", "machine-0"), 100.0, &limits)
                .unwrap()
        );
        let usage = bill("job-0", "machine-0", 0.25);
        store.settle_check_machine(tickets[0], &usage).unwrap();
        assert!(
            !store
                .reserve_check_machine(next, &run("next", "machine-0"), machines as f64, &limits)
                .unwrap()
        );
        let mut shorter = run("next", "machine-0");
        shorter.max_seconds = 2700; // $0.75, exactly the released amount.
        assert!(
            store
                .reserve_check_machine(next, &shorter, machines as f64, &limits)
                .unwrap()
        );
        let events = store.events(tickets[0]).unwrap();
        let recorded = events
            .iter()
            .find(|e| e.name == CHECK_MACHINE_USAGE)
            .unwrap();
        assert_eq!(
            recorded.payload,
            serde_json::json!({
                "key": "job-0", "machine": "machine-0", "seconds": 1800,
                "dollars": 0.25, "result": "pass", "paid_until_ms": 0
            })
        );
    }
}

#[test]
fn hours_missing_unreadable_or_under_two_refuse_without_a_reservation() {
    let (store, _) = store();
    let id = ticket(&store, "check", &[]).id;
    let mut limits = limits().unwrap();
    for hours in [
        None,
        Some(1.999),
        Some(-1.0),
        Some(f64::NAN),
        Some(f64::INFINITY),
    ] {
        limits.hours_remaining = hours;
        assert!(
            !store
                .reserve_check_machine(id, &run("job", "machine"), 2.0, &Ok(limits.clone()))
                .unwrap()
        );
    }
    for failure in [
        rental::Failure::NoAnswer,
        rental::Failure::Gone,
        rental::Failure::Refused("no account".into()),
    ] {
        assert!(
            !store
                .reserve_check_machine(id, &run("job", "machine"), 2.0, &Err(failure))
                .unwrap()
        );
    }
    assert!(
        !store
            .events(id)
            .unwrap()
            .iter()
            .any(|e| e.name == CHECK_MACHINE_RESERVED)
    );
    limits.hours_remaining = Some(2.0);
    assert!(
        store
            .reserve_check_machine(id, &run("job", "machine"), 2.0, &Ok(limits))
            .unwrap()
    );
}

#[test]
fn settlement_is_owned_idempotent_and_truthful_even_for_an_overrun() {
    let (store, _) = store();
    let id = ticket(&store, "check", &[]).id;
    let other = ticket(&store, "other", &[]).id;
    let limits = limits();
    assert!(
        store
            .settle_check_machine(id, &bill("missing", "machine", 0.0))
            .is_err()
    );
    assert!(
        store
            .reserve_check_machine(id, &run("job", "machine"), 2.0, &limits)
            .unwrap()
    );
    assert!(
        store
            .settle_check_machine(other, &bill("job", "machine", 0.5))
            .is_err()
    );
    assert!(
        store
            .settle_check_machine(id, &bill("job", "wrong", 0.5))
            .is_err()
    );
    for invalid in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(
            store
                .settle_check_machine(id, &bill("job", "machine", invalid))
                .is_err()
        );
    }
    let usage = bill("job", "machine", 2.5);
    store.settle_check_machine(id, &usage).unwrap();
    store.settle_check_machine(id, &usage).unwrap();
    assert!(
        store
            .settle_check_machine(id, &bill("job", "machine", 1.0))
            .is_err()
    );
    assert_eq!(
        store
            .events(id)
            .unwrap()
            .iter()
            .filter(|e| e.name == CHECK_MACHINE_USAGE)
            .count(),
        1
    );
    assert!(
        !store
            .reserve_check_machine(id, &run("new", "machine"), 3.0, &limits)
            .unwrap()
    );
    // Completed keys cannot be reused to rerun a head either.
    assert!(
        !store
            .reserve_check_machine(id, &run("job", "machine"), 100.0, &limits)
            .unwrap()
    );
}

#[test]
fn restart_and_month_rollover_keep_unsettled_liability_but_not_old_bills() {
    let tmp = crate::store::testing::TempDir::new("check-machines", "restart");
    let path = tmp.join("store.db");
    let clock = std::sync::Arc::new(crate::values::clock::fake::FakeClock::new(Timestamp(0)));
    let limits = limits();
    let id;
    {
        let store = Store::open(&path, clock.clone()).unwrap();
        id = ticket(&store, "check", &[]).id;
        assert!(
            store
                .reserve_check_machine(id, &run("old", "old"), 2.0, &limits)
                .unwrap()
        );
        store
            .settle_check_machine(id, &bill("old", "old", 0.5))
            .unwrap();
        assert!(
            store
                .reserve_check_machine(id, &run("open", "open"), 2.0, &limits)
                .unwrap()
        );
    }
    // 1970-02-01T00:00Z: a prior month's unresolved run still costs $1.
    clock.step(Timestamp(2_678_400_000));
    let store = Store::open(&path, clock).unwrap();
    assert!(
        !store
            .reserve_check_machine(id, &run("new", "new"), 1.5, &limits)
            .unwrap()
    );
    assert!(
        store
            .reserve_check_machine(id, &run("new", "new"), 2.0, &limits)
            .unwrap()
    );
    let mut usage = bill("open", "open", 0.25);
    usage.result = CheckMachineResult::NoResult;
    store.settle_check_machine(id, &usage).unwrap();
    // The late bill belongs to February; the January bill is excluded.
    let mut last = run("last", "open");
    last.max_seconds = 2700;
    assert!(
        store
            .reserve_check_machine(id, &last, 2.0, &limits)
            .unwrap()
    );
}

#[test]
fn invalid_prices_and_fractional_charges_cannot_bypass_budget() {
    let (store, _) = store();
    let id = ticket(&store, "check", &[]).id;
    let limits = limits();
    for price in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::MAX] {
        let mut request = run("job", "machine");
        request.hourly_dollars = price;
        assert!(
            store
                .reserve_check_machine(id, &request, 2.0, &limits)
                .is_err()
        );
    }
    for budget in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(
            store
                .reserve_check_machine(id, &run("job", "machine"), budget, &limits)
                .is_err()
        );
    }
    let mut request = run("tiny", "machine");
    request.hourly_dollars = 0.000_001_1;
    assert!(
        !store
            .reserve_check_machine(id, &request, 0.000_001_9, &limits)
            .unwrap()
    );
    assert!(
        store
            .reserve_check_machine(id, &request, 0.000_002, &limits)
            .unwrap()
    );
}

#[test]
fn a_corrected_bill_replaces_the_earlier_one_in_the_months_spend() {
    let (store, _) = store();
    let limits = limits();
    let id = ticket(&store, "check", &[]).id;
    let next = ticket(&store, "next check", &[]).id;
    for (ticket, key, paid_until_ms) in [(id, "first", 3_600_000), (next, "second", 1_800_000)] {
        assert!(
            store
                .reserve_check_machine(ticket, &run(key, "machine"), 10.0, &limits)
                .unwrap()
        );
        let mut usage = bill(key, "machine", 0.5);
        usage.paid_until_ms = paid_until_ms;
        store.settle_check_machine(ticket, &usage).unwrap();
    }
    // All 1800 s of the first bill are taken back, so $0.50 is spent in all;
    // the next run could cost $1 more.
    assert!(
        store
            .reserve_check_machine(id, &run("third", "machine"), 1.5, &limits)
            .unwrap()
    );
}
