//! The review gate (identities.md, the amendment of 2026-12-06, "The fence
//! around `trust-on`"): one lock in `yardd`, held shared or alone. Posting
//! `yard/review` and starting a merge each hold it shared from their check of
//! the review trust counter to the end of their call to GitHub, so they do
//! not wait on each other. `yard review trust-on` holds it alone while it
//! raises the counter, so it waits only for the posts and merges already
//! under way, and no longer than a call to GitHub may take.
//!
//! One gate per store file, so the passes and the `trust-on` of one `yardd`
//! share it and a test's store has its own.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::store::{Store, Trust};

/// Which act a pass is about to take under the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Posting `yard/review`.
    Post,
    /// Starting a merge.
    Merge,
}

impl Act {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Act::Post => "post yard/review",
            Act::Merge => "merge",
        }
    }
}

/// A hook a test sets to hold a pass at one point of an act.
pub(crate) type Hold = Box<dyn FnMut(Act) + Send>;

#[derive(Default)]
struct State {
    /// Acts under way.
    shared: usize,
    /// `trust-on` holds the gate.
    alone: bool,
    /// `trust-on` waits for it: no new act starts meanwhile, so the wait is
    /// for the acts already under way only.
    waiting: usize,
}

#[derive(Default)]
pub struct ReviewGate {
    state: Mutex<State>,
    changed: Condvar,
    before_check: Mutex<Option<Hold>>,
    after_check: Mutex<Option<Hold>>,
}

/// Held by an act under way; dropping it ends the act.
pub(crate) struct Shared<'a>(&'a ReviewGate);

impl Drop for Shared<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.shared -= 1;
        self.0.changed.notify_all();
    }
}

/// Held by `trust-on`; dropping it lets acts start again.
pub(crate) struct Alone<'a>(&'a ReviewGate);

impl Drop for Alone<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.alone = false;
        self.0.changed.notify_all();
    }
}

impl ReviewGate {
    /// The gate of the store file `store` opened: one per file in this
    /// process.
    pub fn of(store: &Store) -> Arc<ReviewGate> {
        static GATES: OnceLock<Mutex<HashMap<String, Arc<ReviewGate>>>> = OnceLock::new();
        let gates = GATES.get_or_init(Mutex::default);
        let mut gates = gates.lock().unwrap_or_else(PoisonError::into_inner);
        gates.entry(store.gate_key()).or_default().clone()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start an act: waits while `trust-on` holds the gate or waits for it.
    pub(crate) fn shared(&self) -> Shared<'_> {
        let mut state = self.lock();
        while state.alone || state.waiting > 0 {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.shared += 1;
        Shared(self)
    }

    /// Take the gate alone, once every act under way has ended; `Err` with
    /// the count still under way when they have not within `limit`, and
    /// then nothing is held.
    pub(crate) fn alone(&self, limit: Duration) -> Result<Alone<'_>, usize> {
        let until = Instant::now() + limit;
        let mut state = self.lock();
        state.waiting += 1;
        while state.shared > 0 || state.alone {
            let now = Instant::now();
            if now >= until {
                let under_way = state.shared;
                state.waiting -= 1;
                self.changed.notify_all();
                return Err(under_way);
            }
            state = self
                .changed
                .wait_timeout(state, until - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.waiting -= 1;
        state.alone = true;
        Ok(Alone(self))
    }

    /// How many acts are under way.
    pub fn under_way(&self) -> usize {
        self.lock().shared
    }

    /// How many callers of [`ReviewGate::alone`] are waiting for the acts
    /// under way to return.
    pub fn waiting(&self) -> usize {
        self.lock().waiting
    }

    /// For a test: run `hold` each time a pass is about to take the gate for
    /// an act, after it read its events and before it reads the counter
    /// again. `None` removes it.
    pub fn hold_before_check(&self, hold: Option<Hold>) {
        *self
            .before_check
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = hold;
    }

    /// For a test: run `hold` each time a pass has read the counter again
    /// under the gate and found it where it was, before its call to GitHub.
    pub fn hold_after_check(&self, hold: Option<Hold>) {
        *self
            .after_check
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = hold;
    }

    pub(crate) fn before_check(&self, act: Act) {
        Self::run(&self.before_check, act);
    }

    pub(crate) fn after_check(&self, act: Act) {
        Self::run(&self.after_check, act);
    }

    fn run(hold: &Mutex<Option<Hold>>, act: Act) {
        // Taken out while it runs, so a hold that blocks does not keep the
        // slot locked from a test that sets another.
        let taken = hold.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(mut run) = taken {
            run(act);
            // Kept for the next act, unless the test set another meanwhile.
            let mut slot = hold.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.is_none() {
                *slot = Some(run);
            }
        }
    }
}

/// `yard review trust-on` (identities.md, the amendment of 2026-12-06):
/// refused, writing nothing, while any of `repos` allows auto-merge, as
/// `allows` reads it from GitHub, or cannot be read; otherwise it takes
/// the review gate alone, once the posts and merges under way have ended,
/// and turns trust on, which raises the counter in the same write. Refused
/// too when an act is still under way after `limit`, the longest a call to
/// GitHub takes.
pub fn trust_on(
    store: &Store,
    repos: &[String],
    allows: &dyn Fn(&str) -> Result<bool, String>,
    limit: Duration,
    by: &str,
) -> Result<Trust, String> {
    for repo in repos {
        match allows(repo) {
            Ok(false) => {}
            Ok(true) => {
                return Err(format!(
                    "{repo} allows auto-merge, which would merge on a yard/review status \
                     yardd did not act on: turn it off in the repo's settings first"
                ));
            }
            Err(error) => {
                return Err(format!(
                    "could not read whether {repo} allows auto-merge: {error}"
                ));
            }
        }
    }
    let gate = ReviewGate::of(store);
    let _alone = gate.alone(limit).map_err(|under_way| {
        format!(
            "{under_way} post or merge of yard/review was still under way after {} s; \
             run it again",
            limit.as_secs()
        )
    })?;
    store.trust_reviews(by).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// Block until a caller of [`ReviewGate::alone`] is waiting.
    fn waits_for_alone(gate: &ReviewGate) {
        let until = Instant::now() + Duration::from_secs(10);
        while gate.lock().waiting == 0 {
            assert!(Instant::now() < until, "nobody asked for the gate alone");
            std::thread::yield_now();
        }
    }

    #[test]
    fn acts_share_the_gate_and_trust_on_waits_for_those_under_way() {
        let gate = Arc::new(ReviewGate::default());
        let first = gate.shared();
        let second = gate.shared();
        assert_eq!(gate.under_way(), 2);
        let (done, took) = mpsc::channel();
        let waiting = gate.clone();
        let thread = std::thread::spawn(move || {
            let alone = waiting.alone(Duration::from_secs(10)).is_ok();
            done.send(alone).unwrap();
        });
        // The thread has asked for the gate alone once it is counted as
        // waiting; only then does an empty channel show it is blocked.
        waits_for_alone(&gate);
        assert!(
            took.try_recv().is_err(),
            "trust-on went past an act under way"
        );
        drop(first);
        // One act is still under way, so the wait cannot have ended.
        assert!(took.try_recv().is_err());
        assert_eq!(gate.under_way(), 1);
        drop(second);
        assert!(took.recv_timeout(Duration::from_secs(5)).unwrap());
        thread.join().unwrap();
    }

    #[test]
    fn trust_on_waits_no_longer_than_its_limit() {
        let gate = ReviewGate::default();
        let _under_way = gate.shared();
        let started = Instant::now();
        assert_eq!(gate.alone(Duration::from_millis(100)).err(), Some(1));
        assert!(started.elapsed() < Duration::from_secs(5));
        // Nothing is held after: a new act starts.
        drop(gate.shared());
    }
}
