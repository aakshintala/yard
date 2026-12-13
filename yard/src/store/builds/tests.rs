use std::time::Duration;

use serde_json::json;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::testing::{store, ticket};

const MIN: i64 = 60_000;

/// One build under `key` that waited `wait_ms`, held its slot `held_min`
/// minutes and measured `measure`.
#[allow(clippy::too_many_arguments)]
fn build(
    store: &Store,
    clock: &FakeClock,
    key: &str,
    host: &str,
    ticket: i64,
    job: bool,
    wait_ms: i64,
    held_min: u64,
    measure: BuildMeasure,
) {
    store
        .keep_slot_hold(&SlotHold {
            key: key.to_string(),
            host: host.to_string(),
            ticket: Some(ticket),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: job.then_some(i64::MAX),
            claim_by_ms: None,
            guard_pid: None,
        })
        .unwrap();
    if !job {
        store.note_build_wait(key, wait_ms).unwrap();
    }
    clock.advance(Duration::from_secs(held_min * 60));
    store.note_build_measure(key, &measure).unwrap();
    store.drop_slot_hold(key).unwrap();
}

fn check(run_min: u64, base_min: u64, peak_mem_mb: Option<u64>) -> BuildMeasure {
    BuildMeasure {
        peak_mem_mb,
        run_ms: Some(run_min * 60_000),
        base_ms: Some(base_min * 60_000),
    }
}

/// A store with known checks and slot holds gives the expected figures:
/// checks per merged ticket, check and base times, waits, slot time, peak
/// memory with a build that took no sample left out, and job builds, per
/// repo and host; a week later none is left in the window.
#[test]
fn known_checks_and_slot_holds_give_the_expected_figures() {
    let (store, clock) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[]).id;
    let c = ticket(&store, "c", &[]).id;
    let (s, clock) = (&store, &*clock);
    build(
        s,
        clock,
        "a1",
        "h",
        a.0,
        false,
        MIN,
        10,
        check(8, 2, Some(1000)),
    );
    build(
        s,
        clock,
        "a2",
        "h",
        a.0,
        false,
        2 * MIN,
        20,
        check(16, 4, Some(3000)),
    );
    build(
        s,
        clock,
        "a3",
        "h",
        a.0,
        false,
        3 * MIN,
        30,
        check(24, 6, None),
    );
    build(
        s,
        clock,
        "b1",
        "h",
        b.0,
        false,
        0,
        10,
        check(8, 2, Some(2000)),
    );
    // Ticket c has not merged: its check counts everywhere but per ticket.
    build(
        s,
        clock,
        "c1",
        "h",
        c.0,
        false,
        4 * MIN,
        10,
        check(8, 2, Some(4000)),
    );
    let slot_run = BuildMeasure {
        peak_mem_mb: Some(5000),
        ..BuildMeasure::default()
    };
    build(s, clock, "j1", "h", a.0, true, 0, 15, slot_run);
    build(
        s,
        clock,
        "b2",
        "h2",
        b.0,
        false,
        0,
        5,
        BuildMeasure::default(),
    );
    store.append_event(a, "merge.done", &json!({})).unwrap();
    store.append_event(b, "merge.done", &json!({})).unwrap();

    let figures = store.repo_host_builds().unwrap();
    assert_eq!(
        figures,
        vec![
            RepoHostBuilds {
                repo: "example/widgets".to_string(),
                host: "h".to_string(),
                checks_per_ticket: Some(Pair {
                    mid: 2.0,
                    high: 3.0
                }),
                check_ms: Some(Pair {
                    mid: 8 * MIN,
                    high: 24 * MIN
                }),
                base_ms: Some(Pair {
                    mid: 2 * MIN,
                    high: 6 * MIN
                }),
                held_ms: 95 * MIN,
                wait_ms: Some(Pair {
                    mid: 2 * MIN,
                    high: 4 * MIN
                }),
                peak_mem_mb: Some(Pair {
                    mid: 3000,
                    high: 5000
                }),
                job_builds: 1,
                job_slot_ms: 15 * MIN,
            },
            RepoHostBuilds {
                repo: "example/widgets".to_string(),
                host: "h2".to_string(),
                checks_per_ticket: Some(Pair {
                    mid: 1.0,
                    high: 1.0
                }),
                check_ms: None,
                base_ms: None,
                held_ms: 5 * MIN,
                wait_ms: Some(Pair { mid: 0, high: 0 }),
                peak_mem_mb: None,
                job_builds: 0,
                job_slot_ms: 0,
            },
        ]
    );

    // A build still holding its slot counts its time to now.
    store
        .keep_slot_hold(&SlotHold {
            key: "open".to_string(),
            host: "h2".to_string(),
            ticket: None,
            repo: "example/widgets".to_string(),
            slot: 2,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: None,
            claim_by_ms: None,
            guard_pid: None,
        })
        .unwrap();
    clock.advance(Duration::from_secs(7 * 60));
    let figures = store.repo_host_builds().unwrap();
    assert_eq!(figures[1].held_ms, 12 * MIN);

    store.drop_slot_hold("open").unwrap();
    clock.advance(Duration::from_secs(8 * 86_400));
    assert_eq!(store.repo_host_builds().unwrap(), Vec::new());
}
