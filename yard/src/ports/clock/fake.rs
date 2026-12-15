use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use super::Clock;
use crate::types::Timestamp;

/// A clock that moves only when a test moves it.
pub struct FakeClock {
    wall: AtomicI64,
    /// Milliseconds since the clock was made, for [`Clock::monotonic`].
    elapsed: AtomicI64,
    /// Milliseconds the clock's zone is ahead of UTC; 0 until a test sets it.
    offset: AtomicI64,
}

impl FakeClock {
    pub fn new(start: Timestamp) -> FakeClock {
        FakeClock {
            wall: AtomicI64::new(start.0),
            elapsed: AtomicI64::new(0),
            offset: AtomicI64::new(0),
        }
    }

    /// Time passes: the wall and monotonic clocks both move.
    pub fn advance(&self, duration: Duration) {
        let ms = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        self.wall.fetch_add(ms, Ordering::Relaxed);
        self.elapsed.fetch_add(ms, Ordering::Relaxed);
    }

    /// The wall clock is set to `to`, as by hand or an NTP step; no time
    /// passes.
    pub fn step(&self, to: Timestamp) {
        self.wall.store(to.0, Ordering::Relaxed);
    }

    /// The clock's time zone is `offset_ms` ahead of UTC (negative west).
    pub fn set_utc_offset(&self, offset_ms: i64) {
        self.offset.store(offset_ms, Ordering::Relaxed);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        Timestamp(self.wall.load(Ordering::Relaxed))
    }

    fn monotonic(&self) -> Duration {
        Duration::from_millis(self.elapsed.load(Ordering::Relaxed).unsigned_abs())
    }

    fn utc_offset_ms(&self, _at: Timestamp) -> i64 {
        self.offset.load(Ordering::Relaxed)
    }

    /// No real time passes: the clock moves on by `duration`.
    fn sleep(&self, duration: Duration) {
        self.advance(duration);
    }
}

/// The host's clocks, with monotonic time running `times` as fast as real
/// time: for a test whose code waits out a span on [`Clock::monotonic`]
/// that no test step can move a [`FakeClock`] past.
pub struct HurriedClock {
    origin: std::time::Instant,
    times: u32,
}

impl HurriedClock {
    pub fn new(times: u32) -> HurriedClock {
        HurriedClock {
            origin: std::time::Instant::now(),
            times,
        }
    }
}

impl Clock for HurriedClock {
    fn now(&self) -> Timestamp {
        super::SystemClock.now()
    }

    fn monotonic(&self) -> Duration {
        self.origin.elapsed() * self.times
    }
}
