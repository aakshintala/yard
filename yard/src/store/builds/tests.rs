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
            claim_by_ms: job.then_some(i64::MAX),
            guard_pid: None,
        })
        .unwrap();
    if job {
        store.claim_slot_hold(key, Some(1)).unwrap();
    } else {
        store.note_build_wait(key, wait_ms).unwrap();
    }
    clock.advance(Duration::from_secs(held_min * 60));
    store.note_build_measure(key, &measure).unwrap();
    store.drop_slot_hold(key).unwrap();
}

fn check(run_min: u32, base_min: u32, peak_mem_mb: Option<u32>) -> BuildMeasure {
    BuildMeasure {
        peak_mem_mb,
        run_ms: Some(run_min * 60_000),
        base_ms: Some(base_min * 60_000),
        ..BuildMeasure::default()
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
                host_slots_seen: 1,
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
                host_slots_seen: 1,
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
    // It held slot 2: the host had at least two slots.
    assert_eq!(figures[1].host_slots_seen, 2);

    store.drop_slot_hold("open").unwrap();
    clock.advance(Duration::from_secs(8 * 86_400));
    assert_eq!(store.repo_host_builds().unwrap(), Vec::new());
}

fn hold(
    key: &str,
    slot: u32,
    ticket: Option<i64>,
    claim_by_ms: Option<i64>,
    until_ms: Option<i64>,
) -> SlotHold {
    SlotHold {
        key: key.to_string(),
        host: "h".to_string(),
        ticket,
        repo: "example/widgets".to_string(),
        slot,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms,
        claim_by_ms,
        guard_pid: None,
    }
}

/// A `yard slot run` with no timeout (`check_timeout_secs = 0`) has no
/// `until_ms`, and is still a job build, not a check.
#[test]
fn a_slot_run_with_no_timeout_is_a_job_build_not_a_check() {
    let (store, clock) = store();
    let t = ticket(&store, "t", &[]).id;
    store
        .keep_slot_hold(&hold("j", 1, Some(t.0), Some(i64::MAX), None))
        .unwrap();
    store.claim_slot_hold("j", Some(1)).unwrap();
    clock.advance(Duration::from_secs(5 * 60));
    store.drop_slot_hold("j").unwrap();
    store.append_event(t, "merge.done", &json!({})).unwrap();

    let figures = store.repo_host_builds().unwrap();
    assert_eq!(figures.len(), 1);
    assert_eq!(figures[0].job_builds, 1);
    assert_eq!(figures[0].job_slot_ms, 5 * MIN);
    assert_eq!(figures[0].checks_per_ticket, None);
}

/// A slot run given back before its guard claimed it ran nothing: it holds
/// its slot's time but is no job build.
#[test]
fn a_slot_run_dropped_before_its_claim_is_no_job_build() {
    let (store, clock) = store();
    store
        .keep_slot_hold(&hold("gone", 1, None, Some(i64::MAX), Some(i64::MAX)))
        .unwrap();
    clock.advance(Duration::from_secs(3 * 60));
    store.drop_slot_hold("gone").unwrap();
    store
        .keep_slot_hold(&hold("ran", 1, None, Some(i64::MAX), Some(i64::MAX)))
        .unwrap();
    store.claim_slot_hold("ran", Some(1)).unwrap();
    clock.advance(Duration::from_secs(4 * 60));
    store.drop_slot_hold("ran").unwrap();

    let figures = store.repo_host_builds().unwrap();
    assert_eq!(figures[0].job_builds, 1);
    assert_eq!(figures[0].job_slot_ms, 4 * MIN);
    assert_eq!(figures[0].held_ms, 7 * MIN);
}

/// A check that failed and ran again, and its base run, are three builds in
/// one slot: each peak counts, and a run that took no sample stays out.
#[test]
fn a_checks_rerun_and_base_peaks_each_count_as_a_build() {
    let (store, clock) = store();
    store
        .keep_slot_hold(&hold("c", 1, None, None, None))
        .unwrap();
    clock.advance(Duration::from_secs(60));
    let measure = BuildMeasure {
        peak_mem_mb: Some(1024),
        rerun_peak_mem_mb: Some(2048),
        base_peak_mem_mb: Some(3072),
        ..BuildMeasure::default()
    };
    store.note_build_measure("c", &measure).unwrap();
    store.drop_slot_hold("c").unwrap();
    store
        .keep_slot_hold(&hold("d", 1, None, None, None))
        .unwrap();
    // The first run ended before a sample: only its rerun has a figure.
    let measure = BuildMeasure {
        rerun_peak_mem_mb: Some(4096),
        ..BuildMeasure::default()
    };
    store.note_build_measure("d", &measure).unwrap();
    store.drop_slot_hold("d").unwrap();

    let peak = store.repo_host_builds().unwrap()[0].peak_mem_mb.unwrap();
    // 1, 2, 3 and 4 GB: median by nearest rank is 2 GB, the most is 4.
    assert_eq!(
        peak,
        Pair {
            mid: 2048,
            high: 4096
        }
    );
}

/// A check that ran 31 days ago for a ticket that merges today still counts
/// for it, and a build still held is never forgotten; one past 90 days is.
#[test]
fn builds_are_kept_while_their_ticket_may_merge_or_their_hold_is_held() {
    let (store, clock) = store();
    let t = ticket(&store, "t", &[]).id;
    let u = ticket(&store, "u", &[]).id;
    store
        .keep_slot_hold(&hold("old", 1, Some(t.0), None, None))
        .unwrap();
    clock.advance(Duration::from_secs(60));
    store.drop_slot_hold("old").unwrap();
    store
        .keep_slot_hold(&hold("open", 2, Some(u.0), None, None))
        .unwrap();
    clock.advance(Duration::from_secs(31 * 86_400));
    store.append_event(t, "merge.done", &json!({})).unwrap();
    // Another build forgets what is past its keep.
    store
        .keep_slot_hold(&hold("new", 1, Some(u.0), None, None))
        .unwrap();
    store.drop_slot_hold("new").unwrap();

    let figures = store.repo_host_builds().unwrap();
    assert_eq!(
        figures[0].checks_per_ticket,
        Some(Pair {
            mid: 1.0,
            high: 1.0
        })
    );
    let kept = |store: &Store| -> Vec<String> {
        let mut statement = store
            .conn
            .prepare("SELECT key FROM builds ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(kept(&store), ["old", "open", "new"]);

    store.drop_slot_hold("open").unwrap();
    clock.advance(Duration::from_secs(60 * 86_400));
    store
        .keep_slot_hold(&hold("later", 1, None, None, None))
        .unwrap();
    // The two oldest are past 90 days; "new" is 60 days old, its ticket open.
    assert_eq!(kept(&store), ["new", "later"]);
}

/// Two slots busy all week and a cap cut to one since: the host had two
/// slots of time, so it is no more than fully busy.
#[test]
fn slot_capacity_seen_in_the_window_outlasts_a_cut_cap() {
    let (store, clock) = store();
    store
        .keep_slot_hold(&hold("a", 1, None, None, None))
        .unwrap();
    store
        .keep_slot_hold(&hold("b", 2, None, None, None))
        .unwrap();
    clock.advance(Duration::from_secs(6 * 86_400));
    store.drop_slot_hold("a").unwrap();
    store.drop_slot_hold("b").unwrap();
    let figures = store.repo_host_builds().unwrap();
    assert_eq!(figures[0].host_slots_seen, 2);
    assert_eq!(figures[0].held_ms, 12 * 86_400_000);
}
