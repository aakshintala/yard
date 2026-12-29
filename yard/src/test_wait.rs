//! The one wait every test shares: wait for a named condition, under one
//! generous bound, and fail naming the condition.
//!
//! A test that waits for something to happen waits here, never on a deadline
//! of its own: a loaded host runs out of a short deadline first, and each
//! copy of one used to be raised one flake at a time. `YARD_TEST_WAIT_SECS`
//! raises the bound for a slow host. A test whose subject is time itself (a
//! timeout, a lease) keeps its own bound and says why.
//!
//! The crate's unit tests reach it as `crate::testing::wait`; an integration
//! test includes this file with `#[path = "../src/test_wait.rs"] mod test_wait;`.

#![allow(dead_code)]

use std::time::{Duration, Instant};

/// The bound when `YARD_TEST_WAIT_SECS` is not set. Long enough that only a
/// condition that will never hold reaches it.
const DEFAULT_SECS: u64 = 120;

/// How long a sleeping wait sleeps between looks.
const STEP: Duration = Duration::from_millis(20);

/// The bound on every wait: `YARD_TEST_WAIT_SECS`, or two minutes.
pub(crate) fn bound() -> Duration {
    // hermetic: the host's opt-in bound for a slow host, named above
    let secs = std::env::var("YARD_TEST_WAIT_SECS")
        .ok()
        .and_then(|secs| secs.trim().parse().ok())
        .unwrap_or(DEFAULT_SECS);
    Duration::from_secs(secs)
}

/// Wait until `done` holds, looking every 20 ms; fail the test naming `what`
/// once the bound passes.
pub(crate) fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Deadline::new(what);
    while !done() {
        std::thread::sleep(deadline.left().min(STEP));
    }
}

/// The bound on one wait that blocks some other way than sleeping, such as
/// a socket read or a kernel watch: it hands out the time left.
pub(crate) struct Deadline {
    what: String,
    until: Instant,
}

impl Deadline {
    pub(crate) fn new(what: impl Into<String>) -> Deadline {
        Deadline {
            what: what.into(),
            until: Instant::now() + bound(),
        }
    }

    /// The time left, never zero: fails the test naming the condition once
    /// the bound has passed.
    pub(crate) fn left(&self) -> Duration {
        let left = self.until.saturating_duration_since(Instant::now());
        assert!(
            !left.is_zero(),
            "timed out after {:?} waiting for {} (raise YARD_TEST_WAIT_SECS on a slow host)",
            bound(),
            self.what
        );
        left
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_condition_that_holds_ends_the_wait() {
        let mut looks = 0;
        wait_until("the third look", || {
            looks += 1;
            looks == 3
        });
        assert_eq!(looks, 3);
    }

    #[test]
    fn a_passed_deadline_fails_naming_the_condition() {
        let deadline = Deadline {
            what: "the widget".into(),
            until: Instant::now(),
        };
        let failed = std::panic::catch_unwind(|| deadline.left()).unwrap_err();
        let message = failed.downcast_ref::<String>().unwrap();
        assert!(message.contains("waiting for the widget"), "{message}");
    }
}
