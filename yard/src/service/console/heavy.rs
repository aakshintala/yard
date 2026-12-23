//! The reads that build a large answer run a few at a time, and give back
//! what they freed (t-1495).
//!
//! Holds: Which `GET`s are heavy and how many run at once.
//!
//! Edit it for: A read that takes tens of MB to answer, or the number that
//! may run together.

use std::sync::{Condvar, Mutex, PoisonError};

/// Each takes about 30 MB while it is built, on a database of 1,500 tickets
/// and 20,000 posts: with no bound the peak follows the number of clients.
/// Four keep `yardd` under its peak limit ([`crate::memory::PEAK_LIMIT_MB`]).
const AT_ONCE: usize = 4;

const HEAVY: [&str; 4] = ["/api/tickets", "/api/system", "/api/inbox", "/api/topics"];

static READS: Gate = Gate::new(AT_ONCE);

/// Wait for a turn to build the answer to a `GET` of `path`; `None` at once
/// for a path that is not heavy. Dropping it also gives freed memory back to
/// the kernel ([`crate::memory::trim`]). Drop it when the answer is built, before it
/// is written, so a slow client holds no turn.
pub(super) fn turn(path: &str) -> Option<Turn<'static>> {
    HEAVY.contains(&path).then(|| READS.enter())
}

struct Gate {
    free: Mutex<usize>,
    freed: Condvar,
}

pub(super) struct Turn<'a>(&'a Gate);

impl Gate {
    const fn new(turns: usize) -> Gate {
        Gate {
            free: Mutex::new(turns),
            freed: Condvar::new(),
        }
    }

    fn enter(&self) -> Turn<'_> {
        // A count is whole even when a holder of the lock panicked.
        let free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        let mut free = self
            .freed
            .wait_while(free, |free| *free == 0)
            .unwrap_or_else(PoisonError::into_inner);
        *free -= 1;
        Turn(self)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        // While the turn is still held, so the next read starts trimmed.
        crate::memory::trim();
        *self.0.free.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.0.freed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_turn_past_the_number_waits_for_one_to_be_given_back() {
        let gate = Gate::new(2);
        let first = gate.enter();
        let _second = gate.enter();
        std::thread::scope(|scope| {
            let (entered, third) = mpsc::channel();
            let gate = &gate;
            scope.spawn(move || {
                let _turn = gate.enter();
                let _ = entered.send(());
            });
            assert!(third.recv_timeout(Duration::from_millis(100)).is_err());
            drop(first);
            assert!(third.recv_timeout(Duration::from_secs(10)).is_ok());
        });
    }

    #[test]
    fn only_the_heavy_reads_take_a_turn() {
        assert!(turn("/api/inbox").is_some());
        assert!(turn("/api/nav").is_none());
    }
}
