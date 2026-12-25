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

    /// The short name of the clock's time zone at `at`, as `PST`.
    fn zone_abbreviation(&self, _at: Timestamp) -> String {
        "UTC".to_string()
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
        local_time(at).map_or(0, |tm| tm.tm_gmtoff * 1000)
    }

    fn zone_abbreviation(&self, at: Timestamp) -> String {
        match local_time(at) {
            Some(tm) if !tm.tm_zone.is_null() => {
                // SAFETY: a non-null `tm_zone` names a NUL-terminated string
                // the C library keeps.
                let name = unsafe { std::ffi::CStr::from_ptr(tm.tm_zone) };
                name.to_string_lossy().into_owned()
            }
            _ => "UTC".to_string(),
        }
    }
}

/// `at` on the wall clock of this process's time zone, or `None` if the host
/// cannot say.
fn local_time(at: Timestamp) -> Option<libc::tm> {
    let secs: libc::time_t = at.0.div_euclid(1000);
    // SAFETY: `tm` is plain data that localtime_r fills; both pointers are
    // valid for the call.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&raw const secs, &raw mut tm).is_null()).then_some(tm)
    }
}
