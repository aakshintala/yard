//! The engine's half of a role's move to another machine
//! (docs/design/role-machines.md, section 5): the stops a pending move waits
//! for, and the jobs of a machine abandoned as lost once it answers again.
//!
//! Edit for: what stops before a thread's placement changes. What a move
//! records is in `store/role_moves.rs`.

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
        let ended = match lost.activation {
            Some(_) => match jobs.find(&lost.key) {
                Ok(Some(handle)) => match super::read(jobs, &handle) {
                    Ok((ended, _)) => Some(ended),
                    Err(_) => continue,
                },
                Ok(None) => None,
                Err(_) => continue,
            },
            None => None,
        };
        store.reconcile_lost_job(&lost, ended.as_ref())?;
    }
    Ok(())
}

fn finish(store: &Store, jobs: &dyn JobRunner, asked: &RoleMove) -> Result<(), String> {
    let words = |error: StoreError| error.to_string();
    for helper in store.kept_helpers_of_move(asked).map_err(words)? {
        super::helpers::stop_helper(store, jobs, &helper, "its thread moves to another machine")?;
        store.drop_moved_helper(helper.id).map_err(words)?;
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
