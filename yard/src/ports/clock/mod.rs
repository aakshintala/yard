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

    /// Milliseconds the clock's time zone is ahead of UTC at `at`: where its
    /// days start. UTC unless the clock says otherwise.
    fn utc_offset_ms(&self, _at: Timestamp) -> i64 {
        0
    }

    /// Let `duration` pass on this clock: the calling thread sleeps. A
    /// fake clock moves on instead, so a test waits no real time.
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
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

    /// The host's local time zone; UTC if the host cannot say.
    fn utc_offset_ms(&self, at: Timestamp) -> i64 {
        let secs: libc::time_t = at.0.div_euclid(1000);
        // SAFETY: `tm` is plain data that localtime_r fills; both pointers are
        // valid for the call.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&raw const secs, &raw mut tm).is_null() {
                return 0;
            }
            tm.tm_gmtoff * 1000
        }
    }
}
