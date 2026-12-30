//! The engine's half of a role's move to another machine
//! (docs/design/role-machines.md, section 5): the stops a pending move waits
//! for, and the jobs of a machine abandoned as lost once it answers again.
//!
//! Edit for: what stops before a thread's placement changes. What a move
//! records is in `store/role_moves.rs`.

use std::time::Duration;

use crate::ports::job_runner::JobRunner;
use crate::store::{Activation, RoleMove, Store, StoreError};

/// Stop what is left of each pending move's old placement and change the
/// placement of those with nothing left. The running session and its own
/// helpers are stopped with their activation, before this.
pub(super) fn drive(store: &Store, jobs: &dyn JobRunner) -> Result<(), StoreError> {
    for asked in store.pending_role_moves()? {
        if let Err(why) = finish(store, jobs, &asked) {
            eprintln!("role move {}: not finished: {why}", asked.id);
            store.role_move_unconfirmed(asked.id, &why)?;
        }
    }
    for lost in store.lost_jobs()? {
        // Still unreachable: the owner was warned, and the next tick asks again.
        if jobs.stop(&lost.key).is_err() {
            continue;
        }
        // A stop that was accepted is not an end: ask again until it is one.
        let handle = match jobs.find(&lost.key) {
            Ok(handle) => handle,
            Err(_) => continue,
        };
        let ended = match handle {
            Some(handle) => {
                let waited = store.heed_remover(jobs.wait_for(&handle, Duration::ZERO));
                if !matches!(waited, Ok(Some(_))) {
                    continue;
                }
                match lost.activation {
                    Some(_) => match super::read(store, jobs, &handle) {
                        Ok((ended, _)) => Some(ended),
                        Err(_) => continue,
                    },
                    None => None,
                }
            }
            None => None,
        };
        store.reconcile_lost_job(&lost, ended.as_ref())?;
    }
    Ok(())
}

fn finish(store: &Store, jobs: &dyn JobRunner, asked: &RoleMove) -> Result<(), String> {
    let words = |error: StoreError| error.to_string();
    for helper in store.kept_helpers_of_move(asked).map_err(words)? {
        store.drop_moved_helper(helper.id).map_err(words)?;
        let why = "its thread moves to another machine";
        super::helpers::stop_helper_confirmed(store, jobs, &helper, why)?;
    }
    store.finish_role_move(asked.id).map_err(words)?;
    Ok(())
}

/// A stop of running `row` failed: a move that waits for it says why.
pub(super) fn unconfirmed(store: &Store, row: &Activation, why: &str) -> Result<(), StoreError> {
    if row.stop_requested_at.is_none() {
        return Ok(());
    }
    store.role_move_stop_failed(row, why)
}
