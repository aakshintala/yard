use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use super::Clock;
use crate::types::Timestamp;

/// A clock that moves only when a test moves it.
pub struct FakeClock(AtomicI64);

impl FakeClock {
    pub fn new(start: Timestamp) -> FakeClock {
        FakeClock(AtomicI64::new(start.0))
    }

    pub fn advance(&self, duration: Duration) {
        self.0.store(self.now().plus(duration).0, Ordering::Relaxed);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        Timestamp(self.0.load(Ordering::Relaxed))
    }
}
