//! Time. The store stamps every row through this port, so a test controls
//! lease expiry by moving a [`fake::FakeClock`].

pub mod fake;

use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::types::Timestamp;

pub trait Clock: Send + Sync {
    /// The wall clock: what the store stamps rows with. It can step back.
    fn now(&self) -> Timestamp;

    /// Time since a fixed origin in this process, which never steps back
    /// when the wall clock does: for waits kept only in memory.
    fn monotonic(&self) -> Duration {
        static ORIGIN: OnceLock<Instant> = OnceLock::new();
        ORIGIN.get_or_init(Instant::now).elapsed()
    }
}

/// The host's wall clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Timestamp(0).plus(since_epoch)
    }
}
