//! A worker host's dead build holds, given back when its worker names its
//! running guards, at `register` or `heartbeat`.

use super::Shared;
use super::slot;
use crate::ports::clock::SystemClock;
use crate::store::{Store, StoreError};
use std::sync::Arc;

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
pub fn beat(
    config: &crate::config::Config,
    shared: &Shared,
    host: &str,
    guards: Option<Vec<String>>,
    store: &mut Option<Store>,
    named: &mut Option<Vec<String>>,
) {
    let Some(guards) = guards else {
        return;
    };
    let mut earlier = named.take().unwrap_or_default();
    let reserving = shared.lock().awaiting.contains(host);
    let swept = !reserving && {
        if store.is_none() {
            *store = Store::open_configured(config, Arc::new(SystemClock))
                .inspect_err(|error| eprintln!("yardd: opening the store for {host}: {error}"))
                .ok();
        }
        store.as_ref().is_some_and(|store| {
            drop_dead_holds(store, shared, host, &guards, &earlier)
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
    *named = Some(match swept {
        true => guards,
        false => earlier,
    });
}

/// Free each claimed hold of `host` taken by a `yard slot run` whose key is
/// not among `guards`, the guards the worker reports running, when it is past
/// its end or its key is among `earlier`, the guards the worker named last on
/// this connection: the guard is gone, and nothing else frees a hold on a host
/// yardd does not run (repos.md, The command). Drops it from the store and
/// from the host's slots in memory, whenever the worker names its guards, so a
/// hold kept while its guards were unknown, or extended by an earlier yardd,
/// is checked again. Returns how many were freed.
pub fn drop_dead_holds(
    store: &Store,
    shared: &Shared,
    host: &str,
    guards: &[String],
    earlier: &[String],
) -> Result<usize, StoreError> {
    let now_ms = crate::ports::job_runner::remote::now_ms();
    let mut freed = 0;
    for hold in store.slot_holds(host)? {
        let ended = hold.until_ms.is_some_and(|until| until < now_ms);
        let gone = ended || earlier.contains(&hold.key);
        if hold.key.contains(slot::MARK)
            && gone
            && hold.claim_by_ms.is_none()
            && !guards.contains(&hold.key)
        {
            store.drop_slot_hold(&hold.key)?;
            shared.slots(host).free_key(&hold.key);
            freed += 1;
        }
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

    /// A worker that registers again with no guards, after an earlier register
    /// left the hold in place, frees it from the store and the live slots; one
    /// that names the guard keeps it.
    #[test]
    fn a_later_register_frees_a_dead_hold_and_keeps_one_whose_guard_runs() {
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
            until_ms: Some(1),
            claim_by_ms: None,
            guard_pid: None,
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
            };
            shared
                .slots(host)
                .reserve_numbered(&held.key, None, need, Some(held.slot));
        }
        let freed =
            drop_dead_holds(&store, &shared, host, std::slice::from_ref(&live.key), &[]).unwrap();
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
            host,
            std::slice::from_ref(&live.key),
            &earlier,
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
            crate::config::Config::parse(&crate::config::testing::text("yard.db"), &dir).unwrap();
        // A directory where the database should be: opening it fails.
        std::fs::create_dir(&config.database).unwrap();
        let host = "box";
        let shared = Shared::new(8);
        let key = |tag: &str| format!("t-1-build-1{}{tag}", slot::MARK);
        let (gone, live) = (key("gone"), key("live"));
        // The register named both; this heartbeat names the live one only.
        let (mut store, mut named) = (None, Some(vec![gone.clone(), live.clone()]));
        beat(
            &config,
            &shared,
            host,
            Some(vec![live.clone()]),
            &mut store,
            &mut named,
        );
        assert!(store.is_none());
        assert_eq!(named, Some(vec![gone.clone(), live.clone()]));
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
        assert_eq!(named, Some(vec![live]));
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
        };
        let (gone, live) = (hold("gone", 1), hold("live", 2));
        for held in [&gone, &live] {
            store.keep_slot_hold(held).unwrap();
        }
        let shared = Shared::new(8);
        shared.lock().awaiting.insert(host.to_string());
        let config = crate::config::Config::parse(
            &crate::config::testing::text("yard.db"),
            std::path::Path::new("."),
        )
        .unwrap();
        // `store` is given, so the config's database is never opened.
        let mut kept = Some(store);
        let mut named = Some(vec![gone.key.clone()]);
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
        assert_eq!(named, Some(vec![gone.key.clone(), live.key.clone()]));
        assert_eq!(listed(&kept), vec![gone.key.clone(), live.key.clone()]);
        shared.lock().awaiting.clear();
        beat(&config, &shared, host, live_only, &mut kept, &mut named);
        assert_eq!(named, Some(vec![live.key.clone()]));
        assert_eq!(listed(&kept), vec![live.key.clone()]);
    }
}
