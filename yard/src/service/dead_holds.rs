//! A worker host's dead build holds, given back when its worker registers.

use super::Shared;
use super::slot;
use crate::store::{Store, StoreError};

/// Free each hold of `host` taken by a `yard slot run` that is past its end,
/// claimed, and whose key is not among `guards`, the guards the worker
/// reports running: the guard is gone, and nothing else frees a hold on a host
/// yardd does not run (repos.md section 3). Drops it from the store and from
/// the host's slots in memory, whenever the worker registers, so a hold kept
/// while its guards were unknown, or extended by an earlier yardd, is checked
/// again. Returns how many were freed.
pub fn drop_dead_holds(
    store: &Store,
    shared: &Shared,
    host: &str,
    guards: &[String],
) -> Result<usize, StoreError> {
    let now_ms = crate::ports::job_runner::remote::now_ms();
    let mut freed = 0;
    for hold in store.slot_holds(host)? {
        let ended = hold.until_ms.is_some_and(|until| until < now_ms);
        if hold.key.contains(slot::MARK)
            && ended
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
            drop_dead_holds(&store, &shared, host, std::slice::from_ref(&live.key)).unwrap();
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
}
