//! The dispatcher's wake signal (pipeline.md, "Tick cadence"): raised by a
//! job's end, a pass's end, a socket command that changes what a tick acts
//! on, and a config reload, so the next tick runs once the two-second floor has passed instead of waiting out `tick_secs`.
//!
//! Holds: The wake flag, the wait on it, and the slot-wake mailbox and
//! per-ticket allowance shared by all hosts. Neither locks dispatcher state.
//!
//! Edit it for: How a wake is raised, waited on or taken.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

/// One flag, not a count: any number of raises before the next tick is
/// taken make one woken tick.
#[derive(Default)]
pub(crate) struct Wake {
    raised: Mutex<bool>,
    changed: Condvar,
    /// Threads inside [`Wake::wait`] now.
    waiting: AtomicUsize,
    /// Separate from dispatcher state: slot callers enqueue after releasing
    /// their lock. Requests for a running pass survive until it finishes.
    slots: Mutex<std::collections::BTreeSet<crate::types::TicketId>>,
    slot_again: Mutex<std::collections::HashMap<crate::types::TicketId, Duration>>,
}

impl Wake {
    pub(crate) fn slot_cooldown(
        &self,
        ticket: crate::types::TicketId,
        now: Duration,
    ) -> Option<Duration> {
        self.slot_again
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&ticket)
            .copied()
            .filter(|again| now < *again)
    }

    /// Reserve the cross-host allowance without raising the wake or touching
    /// dispatcher state. The slot caller raises it after releasing its lock.
    pub(crate) fn claim_slot(
        &self,
        ticket: crate::types::TicketId,
        now: Duration,
        retry: Duration,
    ) -> Result<(), Duration> {
        let mut again = self
            .slot_again
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        again.retain(|_, until| now < *until);
        if let Some(until) = again.get(&ticket) {
            return Err(*until);
        }
        again.insert(ticket, now + retry);
        Ok(())
    }

    pub(crate) fn slot(&self, ticket: crate::types::TicketId) {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(ticket);
        self.raise();
    }

    /// With dispatcher state locked, consume only requests whose pass has
    /// finished. A rate limit, error or other wait keeps its retry time.
    pub(crate) fn retry_slots(&self, state: &mut crate::service::State) {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|ticket| {
                if state.running.contains(ticket) {
                    return true;
                }
                if state.build_slot_waits.contains(ticket) {
                    state.not_before.remove(ticket);
                }
                false
            });
    }

    /// Ask for a tick soon. Cheap, never blocks on the dispatcher.
    pub(crate) fn raise(&self) {
        *self.raised.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    /// Whether a wake is waiting to be taken.
    pub(crate) fn raised(&self) -> bool {
        *self.raised.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Clear the flag as a tick is about to run: a raise after this makes
    /// another tick.
    pub(crate) fn take(&self) -> bool {
        std::mem::take(&mut *self.raised.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Wait up to `most`, returning early once the flag is raised; at once
    /// when it already is.
    pub(crate) fn wait(&self, most: Duration) {
        let raised = self.raised.lock().unwrap_or_else(PoisonError::into_inner);
        // Counted under the lock: a thread seeing the count then raising
        // finds this one blocked in the condition variable, not before it.
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let _ = self
            .changed
            .wait_timeout_while(raised, most, |raised| !*raised)
            .unwrap_or_else(PoisonError::into_inner);
        self.waiting.fetch_sub(1, Ordering::SeqCst);
    }

    /// How many threads are blocked in [`Wake::wait`]; a test uses it to
    /// raise only once the wait has begun.
    #[cfg(test)]
    pub(crate) fn waiters(&self) -> usize {
        self.waiting.load(Ordering::SeqCst)
    }
}
