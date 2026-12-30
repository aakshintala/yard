use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::store::testing::{store, ticket};
use crate::values::clock::fake::FakeClock;
use crate::values::ids::TicketId;

const MIN: i64 = 60_000;
const DAY: i64 = 86_400_000;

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
            started_ms: None,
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

    let caps = BTreeMap::from([("h".to_string(), 2), ("h2".to_string(), 1)]);
    let figures = store.repo_host_builds(&caps).unwrap();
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
                busy_ms: 95 * MIN,
                open_ms: 2 * 7 * DAY,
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
                cache_suspect: 0,
                worktree_build_mb: None,
                test_peak_mem_mb: None,
                test_disk_mb: None,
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
                busy_ms: 5 * MIN,
                open_ms: 7 * DAY,
                wait_ms: Some(Pair { mid: 0, high: 0 }),
                peak_mem_mb: None,
                job_builds: 0,
                job_slot_ms: 0,
                cache_suspect: 0,
                worktree_build_mb: None,
                test_peak_mem_mb: None,
                test_disk_mb: None,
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
            started_ms: None,
        })
        .unwrap();
    clock.advance(Duration::from_secs(7 * 60));
    let figures = store.repo_host_builds(&caps).unwrap();
    assert_eq!(figures[1].held_ms, 12 * MIN);
    assert_eq!(figures[1].busy_ms, 12 * MIN);

    store.drop_slot_hold("open").unwrap();
    clock.advance(Duration::from_secs(8 * 86_400));
    assert_eq!(store.repo_host_builds(&caps).unwrap(), Vec::new());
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
        started_ms: None,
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

    let figures = store.repo_host_builds(&BTreeMap::new()).unwrap();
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

    let figures = store.repo_host_builds(&BTreeMap::new()).unwrap();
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

    let peak = store.repo_host_builds(&BTreeMap::new()).unwrap()[0]
        .peak_mem_mb
        .unwrap();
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

    let figures = store.repo_host_builds(&BTreeMap::new()).unwrap();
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

fn days(clock: &FakeClock, days: u64) {
    clock.advance(Duration::from_secs(days * 86_400));
}

/// Two slots busy six days, then a cap of one for a day, both builds still
/// held: the cap-one day counts one slot of the two held, so the share is of
/// the slot time there was and no more than 100.
#[test]
fn a_cap_cut_counts_held_time_only_up_to_the_cap_in_effect() {
    let (store, clock) = store();
    store.note_build_cap("h", 2).unwrap();
    store
        .keep_slot_hold(&hold("a", 1, None, None, None))
        .unwrap();
    store
        .keep_slot_hold(&hold("b", 2, None, None, None))
        .unwrap();
    days(&clock, 6);
    store.note_build_cap("h", 1).unwrap();
    days(&clock, 1);

    let figures = store
        .repo_host_builds(&BTreeMap::from([("h".to_string(), 1)]))
        .unwrap();
    assert_eq!(figures[0].held_ms, 14 * DAY);
    assert_eq!(figures[0].open_ms, 13 * DAY);
    assert_eq!(figures[0].busy_ms, 13 * DAY);
}

/// The same, with one build freed a day before the cut: the cap-one day is
/// full, the six before it are 11 of 12 slot-days busy.
#[test]
fn a_week_of_slot_use_is_time_weighted_over_the_caps_in_effect() {
    let (store, clock) = store();
    store.note_build_cap("h", 2).unwrap();
    store
        .keep_slot_hold(&hold("a", 1, None, None, None))
        .unwrap();
    store
        .keep_slot_hold(&hold("b", 2, None, None, None))
        .unwrap();
    days(&clock, 5);
    store.drop_slot_hold("b").unwrap();
    days(&clock, 1);
    store.note_build_cap("h", 1).unwrap();
    days(&clock, 1);

    let figures = store
        .repo_host_builds(&BTreeMap::from([("h".to_string(), 1)]))
        .unwrap();
    assert_eq!(figures[0].open_ms, 13 * DAY);
    assert_eq!(figures[0].busy_ms, 12 * DAY);
}

/// A cap changed before the window began is the cap the window starts with;
/// a host with no change kept yet has the cap it has now.
#[test]
fn the_cap_a_window_starts_with_is_the_one_in_effect_then() {
    let (store, clock) = store();
    store.note_build_cap("h", 2).unwrap();
    store
        .keep_slot_hold(&hold("a", 1, None, None, None))
        .unwrap();
    days(&clock, 8);
    store.note_build_cap("h", 1).unwrap();
    days(&clock, 1);
    store.drop_slot_hold("a").unwrap();
    // A hold on a host with no change of cap kept.
    let mut other = hold("c", 1, None, None, None);
    other.host = "h3".to_string();
    store.keep_slot_hold(&other).unwrap();
    days(&clock, 1);
    store.drop_slot_hold("c").unwrap();

    let caps = BTreeMap::from([("h".to_string(), 1), ("h3".to_string(), 3)]);
    let figures = store.repo_host_builds(&caps).unwrap();
    // Now is day 10, so the window starts at day 3: five days of two slots
    // (to day 8), then two days of one.
    assert_eq!(figures[0].host, "h");
    assert_eq!(figures[0].open_ms, 2 * 5 * DAY + 2 * DAY);
    assert_eq!(figures[1].host, "h3");
    assert_eq!(figures[1].open_ms, 3 * 7 * DAY);
    assert_eq!(figures[1].busy_ms, DAY);
}

/// A hold never freed is never forgotten, past 90 days too, and its time in
/// the window still counts.
#[test]
fn a_hold_still_held_past_90_days_is_kept_and_counted() {
    let (store, clock) = store();
    store
        .keep_slot_hold(&hold("stuck", 1, None, None, None))
        .unwrap();
    days(&clock, 91);
    store
        .keep_slot_hold(&hold("new", 2, None, None, None))
        .unwrap();
    store.drop_slot_hold("new").unwrap();

    let kept: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM builds WHERE key = 'stuck'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 1);
    let figures = store
        .repo_host_builds(&BTreeMap::from([("h".to_string(), 2)]))
        .unwrap();
    assert_eq!(figures[0].held_ms, 7 * DAY);
}

/// A local pass of the whole check on `commit` of `ticket`, by a check job
/// of a run on `host`.
fn passed_then_ci_failed(store: &Store, ticket: TicketId, host: &str, commit: &str) {
    use crate::values::runner::JobKind;
    let run = store.start_run(ticket, host).unwrap();
    let job = store.new_job(run, ticket, JobKind::Check).unwrap();
    store
        .append_event(
            ticket,
            "check.done",
            &json!({"job": job.id.0, "commit": commit}),
        )
        .unwrap();
}

/// The system read uses a fixed number of queries regardless of the number
/// of suspects, while retaining the old per-test flake lookup's results.
#[test]
fn cache_suspects_uses_constant_queries_and_matches_per_test_lookup() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let (mut store, _) = store();
    let id = ticket(&store, "suspects", &[]).id;
    for n in 0..1000 {
        store
            .append_event(id, "unrelated", &json!({"n": n}))
            .unwrap();
    }
    store
        .append_event(id, "flake.seen", &json!({"test": "flaky"}))
        .unwrap();
    store
        .append_event(id, "flake.seen", &json!({"test": null}))
        .unwrap();
    let queries = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&queries);
    store
        .conn
        .authorizer(Some(move |context: AuthContext<'_>| {
            if matches!(context.action, AuthAction::Select) {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            Authorization::Allow
        }))
        .unwrap();

    let mut expected = 0;
    let mut first_queries = None;
    for n in 0..40 {
        let tests: Vec<&str> = match n % 4 {
            0 => vec!["flaky"],
            1 => vec!["flaky", "unrecorded"],
            2 => vec!["unrecorded"],
            _ => vec![],
        };
        store
            .append_event(id, "cache.suspect", &json!({"host": "h", "tests": tests}))
            .unwrap();
        let mut flaked = !tests.is_empty();
        for test in &tests {
            let recorded: bool = store.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM events WHERE name = 'flake.seen' AND json_extract(payload, '$.test') = ?1)",
                [test], |row| row.get(0),
            ).unwrap();
            flaked &= recorded;
        }
        expected += u32::from(!flaked);
        if n == 0 || n == 39 {
            queries.store(0, Ordering::Relaxed);
            let actual = store.cache_suspects().unwrap();
            let count = queries.load(Ordering::Relaxed);
            assert_eq!(
                actual
                    .get(&("example/widgets".to_string(), "h".to_string()))
                    .copied()
                    .unwrap_or(0),
                expected
            );
            if let Some(first) = first_queries {
                assert_eq!(count, first, "query count grew with the number of suspects");
            } else {
                assert!(count > 0);
                first_queries = Some(count);
            }
        }
    }
}

/// One cache-suspect sequence and one whose failed test has a flake record
/// count 1, against the host whose check passed; the same commit failing
/// again counts no second time, and a commit no local check passed counts
/// nothing (t-728, D-728-1).
#[test]
fn a_local_pass_then_a_ci_failure_with_no_flake_record_counts_once() {
    let (store, _) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[]).id;
    let c = ticket(&store, "c", &[]).id;
    passed_then_ci_failed(&store, a, "h", "c1");
    let noted = |ticket, commit, tests: &[&str]| {
        let tests: Vec<String> = tests.iter().map(|test| test.to_string()).collect();
        store
            .note_ci_failed(ticket, commit, &tests, "conductor")
            .unwrap()
    };
    assert!(noted(a, "c1", &["cache::stale"]));
    assert!(!noted(a, "c1", &["cache::stale"]), "once per commit");
    // A flake record names the other ticket's failed test.
    store
        .append_event(
            b,
            "flake.seen",
            &json!({"test": "flaky::one", "commit": "c0", "host": "ci", "source": "ci"}),
        )
        .unwrap();
    passed_then_ci_failed(&store, b, "h", "c2");
    assert!(!noted(b, "c2", &["flaky::one"]));
    // No local check passed this commit.
    assert!(!noted(c, "c3", &["cache::stale"]));
    // A failure naming no test is not a failed test.
    passed_then_ci_failed(&store, c, "h", "c4");
    assert!(!noted(c, "c4", &[]));

    let figures = store.repo_host_builds(&BTreeMap::new()).unwrap();
    let counted: Vec<(&str, &str, u32)> = figures
        .iter()
        .map(|row| (row.repo.as_str(), row.host.as_str(), row.cache_suspect))
        .collect();
    assert_eq!(counted, vec![("example/widgets", "h", 1)]);
}

/// A model job's measured worktree build output gives the median and most
/// per repo and host; a job not measured is left out.
#[test]
fn worktree_build_output_gives_the_median_and_most() {
    use crate::values::runner::{JobKind, JobState, Usage};
    let (store, _) = store();
    let a = ticket(&store, "a", &[]).id;
    let run = store.start_run(a, "h").unwrap();
    for mb in [Some(100), Some(300), Some(2000), None] {
        let job = store.new_job(run, a, JobKind::Build).unwrap();
        let usage = Usage {
            worktree_build_mb: mb,
            ..Usage::default()
        };
        store
            .finish_job_using(job.id, JobState::Succeeded, "log", None, &usage)
            .unwrap();
    }
    let figures = store.repo_host_builds(&BTreeMap::new()).unwrap();
    assert_eq!(figures.len(), 1);
    assert_eq!(
        figures[0].worktree_build_mb,
        Some(Pair {
            mid: 300,
            high: 2000
        })
    );
}

/// What a split check's test slot measured (ci-throughput.md section 7,
/// measure 7) is kept with its build, and a measure that names only the
/// build's own run leaves it.
#[test]
fn a_test_slots_peak_memory_and_disk_are_kept_with_its_build() {
    let (store, clock) = store();
    store
        .keep_slot_hold(&hold("c", 1, None, None, None))
        .unwrap();
    clock.advance(Duration::from_secs(60));
    let measure = BuildMeasure {
        test_peak_mem_mb: Some(5000),
        test_disk_mb: Some(900),
        ..BuildMeasure::default()
    };
    store.note_build_measure("c", &measure).unwrap();
    let later = BuildMeasure {
        peak_mem_mb: Some(100),
        ..BuildMeasure::default()
    };
    store.note_build_measure("c", &later).unwrap();
    store.drop_slot_hold("c").unwrap();

    let figures = &store.repo_host_builds(&BTreeMap::new()).unwrap()[0];
    let one = |mb| Pair { mid: mb, high: mb };
    assert_eq!(figures.test_peak_mem_mb, Some(one(5000)));
    assert_eq!(figures.test_disk_mb, Some(one(900)));
}

#[test]
fn old_build_history_does_not_increase_sql_work() {
    fn work(old: usize) -> (usize, usize) {
        let (mut store, _) = store();
        let now = store.now().0;
        let merged = ticket(&store, "merged", &[]).id;
        store
            .append_event(merged, "merge.done", &json!({}))
            .unwrap();
        store.conn.execute("INSERT INTO builds (key, host, repo, kind, slot, ticket, taken_ms, freed_ms) VALUES ('current', 'host', 'repo', 'check', 1, ?1, ?2, ?3)", params![merged.0, now - MIN, now]).unwrap();
        for i in 0..old {
            store.conn.execute("INSERT INTO builds (key, host, repo, kind, slot, ticket, taken_ms, freed_ms) VALUES (?1, 'host', 'repo', 'check', 1, NULL, ?2, ?3)", params![format!("old-{i}"), now - 10 * DAY, now - 9 * DAY]).unwrap();
        }
        let counted = crate::store::testing::count_work(&mut store);
        assert_eq!(store.repo_host_builds(&BTreeMap::new()).unwrap().len(), 1);
        counted.taken()
    }
    let (store, _) = store();
    for (sql, index, args) in [
        (
            WINDOW_BUILDS,
            "builds_freed_taken",
            vec![store.now().0, store.now().0 - BUILD_DAYS * DAY],
        ),
        (
            MERGED_CHECK_COUNTS,
            "builds_check_ticket",
            vec![store.now().0 - BUILD_DAYS * DAY],
        ),
    ] {
        let mut explain = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let details: Vec<String> = explain
            .query_map(rusqlite::params_from_iter(args), |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            details
                .iter()
                .any(|detail| detail.contains("SEARCH builds") && detail.contains(index)),
            "{details:?}"
        );
        assert!(
            !details.iter().any(|detail| detail.contains("SCAN builds")),
            "{details:?}"
        );
    }
    let small = work(100);
    let big = work(1000);
    assert!(big.0 * 5 <= small.0 * 6, "{small:?} versus {big:?}");
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
}

#[test]
fn old_build_history_does_not_add_window_rows_or_change_figures() {
    let (store, _clock) = store();
    let now = store.now().0;
    let insert = |key: &str, taken: i64, freed: i64| {
        store
            .conn
            .execute(
                "INSERT INTO builds (key, host, repo, kind, slot, taken_ms, freed_ms)
             VALUES (?1, 'host', 'repo', 'check', 1, ?2, ?3)",
                params![key, taken, freed],
            )
            .unwrap();
    };
    insert("current", now - MIN, now);
    for i in 0..10 {
        insert(&format!("old-{i}"), now - 10 * DAY, now - 9 * DAY);
    }
    let window_rows = || {
        store
            .conn
            .prepare(WINDOW_BUILDS)
            .unwrap()
            .query_map(params![now, now - BUILD_DAYS * DAY], |_| Ok(()))
            .unwrap()
            .count()
    };
    let before = store.repo_host_builds(&BTreeMap::new()).unwrap();
    let rows = window_rows();
    assert_eq!(rows, 1);
    for i in 10..100 {
        insert(&format!("old-{i}"), now - 10 * DAY, now - 9 * DAY);
    }
    assert_eq!(window_rows(), rows);
    assert_eq!(store.repo_host_builds(&BTreeMap::new()).unwrap(), before);
}
