//! A worker host's dead build holds, given back when its worker names its
//! running guards, at `register` or `heartbeat`.

use super::Shared;
use super::slot;
use crate::StoreConfig;
use crate::ports::clock::SystemClock;
use crate::store::{Store, StoreError};
use std::sync::Arc;

/// The guards a worker named in its last listing on one connection, and when
/// that listing reached yardd, on the store's clock.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Heard {
    pub(crate) keys: Vec<String>,
    pub(crate) at_ms: i64,
}

/// Take a heartbeat's `guards`: free `host`'s holds whose guard is gone, and
/// keep them in `named`, the guards the worker has named on this connection
/// that no sweep has yet judged. A heartbeat that names none drops nothing and
/// forgets nothing (repos.md, The command). `store` is opened at the first
/// call and kept.
///
/// Nothing is dropped while the host's `reserve` is in flight (`awaiting`): it
/// reads the store's holds before it puts them in the slots, so a hold dropped
/// between would be put back with nothing left to free it. The guards are
/// still remembered. A sweep that fails (the store will not open, or a hold
/// will not drop) keeps what was named before as well as this list, so the
/// next heartbeat judges the same evidence again.
pub(crate) fn beat(
    config: &crate::config::Config,
    shared: &Shared,
    host: &str,
    guards: Option<Vec<String>>,
    store: &mut Option<Store>,
    named: &mut Option<Heard>,
) {
    let Some(guards) = guards else {
        return;
    };
    let (mut earlier, listed_ms) = match named.take() {
        Some(heard) => (heard.keys, heard.at_ms),
        None => (Vec::new(), i64::MIN),
    };
    let reserving = shared.lock().awaiting.contains(host);
    let swept = !reserving && {
        if store.is_none() {
            *store = Store::open_configured(config, Arc::new(SystemClock))
                .inspect_err(|error| eprintln!("yardd: opening the store for {host}: {error}"))
                .ok();
        }
        store.as_ref().is_some_and(|store| {
            drop_dead_holds(store, shared, config, host, &guards, (&earlier, listed_ms))
                .inspect_err(|error| eprintln!("yardd: freeing {host}'s dead holds: {error}"))
                .is_ok()
        })
    };
    if !swept {
        for key in &guards {
            if !earlier.contains(key) {
                earlier.push(key.clone());
            }
        }
    }
    let at_ms = store
        .as_ref()
        .map_or_else(crate::ports::job_runner::remote::now_ms, |store| {
            store.now().0
        });
    *named = Some(match swept {
        true => Heard {
            keys: guards,
            at_ms,
        },
        false => Heard {
            keys: earlier,
            at_ms: listed_ms,
        },
    });
}

/// How long before a listing reached yardd it may have been read: a guard
/// that claimed its hold later than that before the listing before may be
/// missing from this one, though it runs.
const LISTING_TRANSIT_MS: i64 = 5_000;

/// Free each claimed hold of `host` taken by a `yard slot run` that is over
/// (repos.md, The command). One past its deadline is freed whatever the
/// worker names, and is left to the gate's sweep (D-848-1). One whose key is not
/// among `guards`, the guards the worker reports running, is freed when its
/// key is among `earlier`, the guards the worker named last on this
/// connection, or when it was claimed before `listed_ms` (the time that
/// listing reached yardd, or the connection's, on the store's clock) by more
/// than [`LISTING_TRANSIT_MS`]: a live guard that claimed then is in this
/// listing, so the guard is gone, as after a worker's restart, and nothing
/// else frees a hold on a host yardd does not run. Drops it from the store
/// and from the host's slots in memory. Returns how many were freed.
pub(crate) fn drop_dead_holds(
    store: &Store,
    shared: &Shared,
    config: &crate::config::Config,
    host: &str,
    guards: &[String],
    (earlier, listed_ms): (&[String], i64),
) -> Result<usize, StoreError> {
    let now_ms = crate::ports::job_runner::remote::now_ms();
    // A hold's start is the store's time, as `claim_slot_hold` writes it.
    let stored_now = store.now().0;
    let mut freed = 0;
    for hold in store.slot_holds(host)? {
        // A role session's hold (no repo) has its guard in its account
        // runner's state folder, which this listing does not cover: the
        // gate asks that runner (`slot::guards_of`).
        if !hold.key.contains(slot::MARK) || hold.claim_by_ms.is_some() || hold.repo.is_empty() {
            continue;
        }
        let named = guards.contains(&hold.key);
        let ended = slot::deadline_passed(config, &hold, now_ms, stored_now);
        let settled = hold
            .started_ms
            .is_some_and(|started| started + LISTING_TRANSIT_MS < listed_ms);
        // A hold past its deadline is the gate's to expire: the worker is
        // asked to kill its command from the dispatcher's tick, not from the
        // thread that reads the worker's connection, which could not read
        // the answer.
        if ended || named || !(settled || earlier.contains(&hold.key)) {
            continue;
        }
        store.drop_slot_hold(&hold.key)?;
        shared
            .slots(host)
            .free_key_reason(&hold.key, "guard not listed");
        freed += 1;
    }
    Ok(freed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::service::gate::Need;
    use crate::store::SlotHold;
    use crate::store::testing::{store, ticket};

    fn config() -> crate::config::Config {
        crate::config::Config::parse(
            &crate::config::testing::full("yard.db"),
            std::path::Path::new("."),
        )
        .unwrap()
    }

    /// Only actual lifecycle transitions produce lines.
    #[test]
    fn slot_lifecycle_logs_only_transitions() {
        const CHILD: &str = "YARD_TEST_SLOT_LIFECYCLE_LOG";
        // hermetic: the test sets this marker only for its child below.
        if std::env::var_os(CHILD).is_some() {
            let slots = super::super::gate::BuildSlots::new(1);
            slots.set_host("box");
            let need = Need {
                claim_within: Some(std::time::Duration::from_secs(60)),
                ..Need::default()
            };
            slots.take("run", std::time::Duration::ZERO, &need).unwrap();
            assert!(
                slots
                    .take("waiting", std::time::Duration::ZERO, &need)
                    .is_err()
            );
            assert!(slots.claim("run", None).unwrap());
            assert!(slots.claim("run", Some(42)).unwrap());
            slots.free_key_reason("run", "guard asked");
            slots.free_key_reason("run", "guard asked");
            return;
        }
        let name = "service::dead_holds::tests::slot_lifecycle_logs_only_transitions";
        let output = crate::testing::command(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        let lines: Vec<_> = stderr.lines().collect();
        assert_eq!(lines.len(), 3, "{stderr}");
        for (line, action) in lines.iter().zip(["grant", "claim", "free"]) {
            assert!(
                line.contains(action) && line.contains("key=run host=box slot=1"),
                "{line}"
            );
        }
        assert!(lines[2].contains("reason=guard asked"));
    }

    /// The worker's guard listing leaves an explanation in yardd's log.
    #[test]
    fn an_unlisted_guard_free_is_logged() {
        // hermetic: the test sets this marker only for its child below.
        if std::env::var_os("YARD_TEST_UNLISTED_LOG").is_some() {
            a_later_register_frees_a_dead_hold_and_keeps_one_whose_guard_runs();
            return;
        }
        let name = "service::dead_holds::tests::an_unlisted_guard_free_is_logged";
        let output = crate::testing::command(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("YARD_TEST_UNLISTED_LOG", "1")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.lines().any(|line| line.contains("guard not listed")
                && line.contains("host=box")
                && line.contains("slot=1")
                && line.contains("dead")),
            "missing free log: {stderr}"
        );
    }

    /// A worker that registers again with no guards, after an earlier register
    /// left the hold in place, frees it from the store and the live slots; one
    /// that names the guard keeps it.
    #[test]
    fn a_later_register_frees_a_dead_hold_and_keeps_one_whose_guard_runs() {
        let (store, clock) = store();
        let host = "box";
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, host).unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap().key;
        let hold = |tag: &str, slot: u32| SlotHold {
            key: format!("{job}{}{tag}", slot::MARK),
            host: host.to_string(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        let (dead, live) = (hold("dead", 1), hold("live", 2));
        let shared = Shared::new(8);
        for held in [&dead, &live] {
            store.keep_slot_hold(held).unwrap();
            let need = Need {
                ticket: Some(id),
                repo: held.repo.clone(),
                builds: None,
                mem_mb: 0,
                disk_gb: 0,
                hold_secs: None,
                claim_within: None,
                fix: false,
                first: false,
                test_mem_mb: 0,
                test_disk_gb: 0,
                ..Need::default()
            };
            shared
                .slots(host)
                .reserve_numbered(&held.key, None, need, Some(held.slot));
        }
        // Long enough after the claims that a live guard would be listed.
        clock.advance(std::time::Duration::from_secs(120));
        let listed = store.now().0;
        let freed = drop_dead_holds(
            &store,
            &shared,
            &config(),
            host,
            std::slice::from_ref(&live.key),
            (&[], listed),
        )
        .unwrap();
        assert_eq!(freed, 1);
        assert_eq!(shared.slots(host).number(&dead.key), None);
        assert_eq!(shared.slots(host).number(&live.key), Some(2));
        let kept: Vec<String> = store
            .slot_holds(host)
            .unwrap()
            .into_iter()
            .map(|held| held.key)
            .collect();
        assert_eq!(kept, vec![live.key]);
    }

    /// A hold past its deadline is not freed here, whether or not the worker
    /// names its guard: the gate's expiry asks the worker to kill the command
    /// and set its directory aside, then records the event (D-848-1); a drop
    /// here would free the slot with none of that.
    #[test]
    fn a_hold_past_its_deadline_is_left_to_the_gates_expiry() {
        let (store, _) = store();
        let host = "box";
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, host).unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap().key;
        let long_ago = crate::ports::job_runner::remote::now_ms() - 3 * 3_600_000;
        let stuck = SlotHold {
            key: format!("{job}{}stuck", slot::MARK),
            host: host.to_string(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(long_ago),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        store.keep_slot_hold(&stuck).unwrap();
        let shared = Shared::new(8);
        for guards in [vec![stuck.key.clone()], Vec::new()] {
            let freed = drop_dead_holds(
                &store,
                &shared,
                &config(),
                host,
                &guards,
                (std::slice::from_ref(&stuck.key), store.now().0),
            )
            .unwrap();
            assert_eq!(freed, 0);
        }
        assert_eq!(store.slot_holds(host).unwrap().len(), 1);
    }

    /// A worker's hold claimed before the listing could have been in flight
    /// whose guard the worker does not name, as after a restart of the worker,
    /// is freed at the first listing (t-848), not a minute later; one claimed
    /// moments before it is left for its guard to be listed.
    #[test]
    fn a_settled_hold_whose_guard_is_not_named_is_freed_at_the_first_listing() {
        let (store, clock) = store();
        let host = "box";
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, host).unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap().key;
        let hold = |tag: &str| SlotHold {
            key: format!("{job}{}{tag}", slot::MARK),
            host: host.to_string(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        let (old, fresh) = (hold("old"), hold("fresh"));
        store.keep_slot_hold(&old).unwrap();
        clock.advance(std::time::Duration::from_secs(10));
        store.keep_slot_hold(&fresh).unwrap();
        clock.advance(std::time::Duration::from_secs(1));
        let shared = Shared::new(8);
        let listed = store.now().0;
        let freed = drop_dead_holds(&store, &shared, &config(), host, &[], (&[], listed)).unwrap();
        assert_eq!(freed, 1);
        let kept: Vec<String> = store
            .slot_holds(host)
            .unwrap()
            .into_iter()
            .map(|held| held.key)
            .collect();
        assert_eq!(kept, vec![fresh.key]);
    }

    /// A hold that has not ended is dropped only when an earlier listing
    /// named its guard and this one does not.
    #[test]
    fn an_unended_hold_is_dropped_only_when_its_guard_was_seen_then_gone() {
        let (store, _) = store();
        let host = "box";
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, host).unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap().key;
        let hold = |tag: &str, slot: u32| SlotHold {
            key: format!("{job}{}{tag}", slot::MARK),
            host: host.to_string(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        let (gone, live, unseen) = (hold("gone", 1), hold("live", 2), hold("unseen", 3));
        for held in [&gone, &live, &unseen] {
            store.keep_slot_hold(held).unwrap();
        }
        let shared = Shared::new(8);
        let earlier = vec![gone.key.clone(), live.key.clone()];
        let freed = drop_dead_holds(
            &store,
            &shared,
            &config(),
            host,
            std::slice::from_ref(&live.key),
            (&earlier, i64::MIN),
        )
        .unwrap();
        assert_eq!(freed, 1);
        let kept: Vec<String> = store
            .slot_holds(host)
            .unwrap()
            .into_iter()
            .map(|held| held.key)
            .collect();
        assert_eq!(kept, vec![live.key, unseen.key]);
    }

    /// A heartbeat whose sweep fails (here the store will not open) keeps what
    /// the connection named before as well as its own list, so the heartbeat
    /// that comes when the store is back still sees a guard it named earlier
    /// and frees the hold of one now gone.
    #[test]
    fn a_failed_sweep_keeps_the_guards_seen_for_the_next_heartbeat() {
        let dir = crate::testing::temp_path("beat-failed-sweep");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let config =
            crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
        // A directory where the database should be: opening it fails.
        std::fs::create_dir(&config.database).unwrap();
        let host = "box";
        let shared = Shared::new(8);
        let key = |tag: &str| format!("t-1-build-1{}{tag}", slot::MARK);
        let (gone, live) = (key("gone"), key("live"));
        // The register named both; this heartbeat names the live one only.
        let (mut store, mut named) = (
            None,
            Some(Heard {
                keys: vec![gone.clone(), live.clone()],
                at_ms: 7,
            }),
        );
        beat(
            &config,
            &shared,
            host,
            Some(vec![live.clone()]),
            &mut store,
            &mut named,
        );
        assert!(store.is_none());
        assert_eq!(
            named,
            Some(Heard {
                keys: vec![gone.clone(), live.clone()],
                at_ms: 7
            })
        );
        // The store is back, and holds a hold per guard, neither ended.
        std::fs::remove_dir(&config.database).unwrap();
        let opened = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
        let id = ticket(&opened, "t", &[]).id;
        for (key, slot) in [(&gone, 1), (&live, 2)] {
            opened
                .keep_slot_hold(&SlotHold {
                    key: key.clone(),
                    host: host.to_string(),
                    ticket: Some(id.0),
                    repo: "example/widgets".to_string(),
                    slot,
                    builds: None,
                    mem_mb: 0,
                    disk_gb: 0,
                    until_ms: Some(i64::MAX),
                    claim_by_ms: None,
                    guard_pid: None,
                    started_ms: None,
                })
                .unwrap();
        }
        beat(
            &config,
            &shared,
            host,
            Some(vec![live.clone()]),
            &mut store,
            &mut named,
        );
        let kept: Vec<String> = opened
            .slot_holds(host)
            .unwrap()
            .into_iter()
            .map(|held| held.key)
            .collect();
        assert_eq!(kept, vec![live.clone()]);
        assert_eq!(named.map(|heard| heard.keys), Some(vec![live]));
    }

    /// While the host's reserve is in flight a heartbeat drops nothing, since
    /// the reserve would put the hold back in the slots; it remembers the
    /// guards, and the first heartbeat after the reserve frees the hold.
    #[test]
    fn a_beat_while_the_reserve_is_in_flight_drops_nothing_and_remembers() {
        let (store, _) = store();
        let host = "box";
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, host).unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap().key;
        let hold = |tag: &str, slot: u32| SlotHold {
            key: format!("{job}{}{tag}", slot::MARK),
            host: host.to_string(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        let (gone, live) = (hold("gone", 1), hold("live", 2));
        for held in [&gone, &live] {
            store.keep_slot_hold(held).unwrap();
        }
        let shared = Shared::new(8);
        shared.lock().awaiting.insert(host.to_string());
        let config = config();
        // `store` is given, so the config's database is never opened.
        let mut kept = Some(store);
        let mut named = Some(Heard {
            keys: vec![gone.key.clone()],
            at_ms: 0,
        });
        let listed = |kept: &Option<Store>| -> Vec<String> {
            let holds = kept.as_ref().unwrap().slot_holds(host).unwrap();
            holds.into_iter().map(|held| held.key).collect()
        };
        let live_only = Some(vec![live.key.clone()]);
        beat(
            &config,
            &shared,
            host,
            live_only.clone(),
            &mut kept,
            &mut named,
        );
        assert_eq!(
            named.as_ref().map(|heard| heard.keys.clone()),
            Some(vec![gone.key.clone(), live.key.clone()])
        );
        assert_eq!(listed(&kept), vec![gone.key.clone(), live.key.clone()]);
        shared.lock().awaiting.clear();
        beat(&config, &shared, host, live_only, &mut kept, &mut named);
        assert_eq!(named.map(|heard| heard.keys), Some(vec![live.key.clone()]));
        assert_eq!(listed(&kept), vec![live.key.clone()]);
    }
}
