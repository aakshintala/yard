//! The reads that build a large answer run a few at a time, and give back
//! what they freed (t-1495).
//!
//! Holds: Which `GET`s are heavy, how many run at once and how many may be
//! open.
//!
//! Edit it for: A read that takes tens of MB to answer, or the number that
//! may run or be open together.

use std::sync::{Condvar, Mutex, PoisonError};

use super::places::{Count, Place};

/// Each takes about 30 MB while it is built, on a database of 1,500 tickets
/// and 20,000 posts: with no bound the peak follows the number of clients.
/// Three keep `yardd` under its peak limit ([`crate::memory::PEAK_LIMIT_MB`]).
pub(super) const AT_ONCE: usize = 3;

/// Heavy reads open at once, those waiting for a turn among them. They are
/// counted apart from [`super::MAX_REQUESTS`], so a burst of them takes
/// no place from the rest of the console.
pub(super) const MAX_OPEN: usize = 16;

const HEAVY: [&str; 5] = [
    "/api/tickets",
    "/api/system",
    "/api/inbox",
    "/api/topics",
    "/api/recent",
];

/// Whether a `GET` of `path` is a heavy read.
pub(super) fn is(path: &str) -> bool {
    HEAVY.contains(&path)
}

/// The heavy reads one `yardd` is answering.
pub(crate) struct Reads {
    open: Count,
    turns: Gate,
}

impl Default for Reads {
    fn default() -> Reads {
        Reads {
            open: Count::new(MAX_OPEN),
            turns: Gate::new(AT_ONCE),
        }
    }
}

impl Reads {
    /// Count one more heavy read as open until the place is dropped; `None`
    /// at once when [`MAX_OPEN`] are.
    pub(super) fn place(&self) -> Option<Place> {
        self.open.place()
    }

    /// Wait for a turn to build a heavy answer. Dropping it also gives freed
    /// memory back to the kernel ([`crate::memory::trim`]). Drop it when the
    /// answer is built, before it is written, so a slow client holds no turn.
    pub(super) fn turn(&self) -> Turn<'_> {
        self.turns.enter()
    }

    #[cfg(test)]
    pub(super) fn open(&self) -> usize {
        self.open.open()
    }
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
        let reads = Reads::default();
        let first = reads.turn();
        let _second = reads.turn();
        let _third = reads.turn();
        std::thread::scope(|scope| {
            let (entered, fourth) = mpsc::channel();
            let reads = &reads;
            scope.spawn(move || {
                let _turn = reads.turn();
                let _ = entered.send(());
            });
            assert!(fourth.recv_timeout(Duration::from_millis(100)).is_err());
            drop(first);
            assert!(fourth.recv_timeout(Duration::from_secs(10)).is_ok());
        });
    }

    #[test]
    fn only_the_large_reads_are_heavy() {
        assert!(is("/api/inbox"));
        assert!(is("/api/recent"));
        assert!(!is("/api/nav"));
    }

    #[test]
    fn a_read_over_the_open_cap_gets_no_place_until_one_ends() {
        let reads = Reads::default();
        let mut held: Vec<_> = (0..MAX_OPEN).map(|_| reads.place().unwrap()).collect();
        assert!(reads.place().is_none());
        assert_eq!(reads.open(), MAX_OPEN);
        held.pop();
        assert!(reads.place().is_some());
    }
}
