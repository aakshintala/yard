//! The fake clock: time that moves only when a test moves it.
//!
//! Edit it for: A change to the `Clock` port, in the same PR as `mod.rs`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use super::Clock;
use crate::values::ids::Timestamp;

/// A clock that moves only when a test moves it.
pub struct FakeClock {
    wall: AtomicI64,
    /// Milliseconds since the clock was made, for [`Clock::monotonic`].
    elapsed: AtomicI64,
    /// Milliseconds the clock's zone is ahead of UTC; 0 until a test sets it.
    offset: AtomicI64,
    /// The zone's changes of offset, oldest first; when there are any they
    /// stand in place of `offset`.
    changes: Mutex<Vec<ZoneChange>>,
}

/// From `from` on, the zone is `offset_ms` ahead of UTC and is called `name`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ZoneChange {
    pub(crate) from: Timestamp,
    pub(crate) offset_ms: i64,
    pub(crate) name: &'static str,
}

impl FakeClock {
    pub fn new(start: Timestamp) -> FakeClock {
        FakeClock {
            wall: AtomicI64::new(start.0),
            elapsed: AtomicI64::new(0),
            offset: AtomicI64::new(0),
            changes: Mutex::new(Vec::new()),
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
    #[cfg(test)]
    pub(crate) fn set_utc_offset(&self, offset_ms: i64) {
        self.set_zone(Vec::new());
        self.offset.store(offset_ms, Ordering::Relaxed);
    }

    /// The clock's time zone changes its offset at these instants, oldest
    /// first. The first also stands for every time before it.
    #[cfg(test)]
    pub(crate) fn set_zone(&self, changes: Vec<ZoneChange>) {
        *self.changes.lock().unwrap_or_else(|e| e.into_inner()) = changes;
    }

    /// The zone America/Los_Angeles from late 2025 to 2027's end.
    #[cfg(test)]
    pub(crate) fn set_los_angeles(&self) {
        const HOUR: i64 = 60 * 60 * 1000;
        let at = |seconds: i64, hours: i64| ZoneChange {
            from: Timestamp(seconds * 1000),
            offset_ms: hours * HOUR,
            name: if hours == -8 { "PST" } else { "PDT" },
        };
        self.set_zone(vec![
            at(1_762_074_000, -8), // 2025-11-02T09:00Z
            at(1_772_964_000, -7), // 2026-03-08T10:00Z
            at(1_793_523_600, -8), // 2026-11-01T09:00Z
            at(1_805_018_400, -7), // 2027-03-14T10:00Z
            at(1_825_578_000, -8), // 2027-11-07T09:00Z
        ]);
    }

    fn change_at(&self, at: Timestamp) -> Option<ZoneChange> {
        let changes = self.changes.lock().unwrap_or_else(|e| e.into_inner());
        let past = changes.iter().rev().find(|change| change.from <= at);
        past.or(changes.first()).copied()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        Timestamp(self.wall.load(Ordering::Relaxed))
    }

    fn monotonic(&self) -> Duration {
        Duration::from_millis(self.elapsed.load(Ordering::Relaxed).unsigned_abs())
    }

    fn utc_offset_ms(&self, at: Timestamp) -> i64 {
        self.change_at(at).map_or_else(
            || self.offset.load(Ordering::Relaxed),
            |change| change.offset_ms,
        )
    }

    fn zone_abbreviation(&self, at: Timestamp) -> String {
        if let Some(change) = self.change_at(at) {
            return change.name.to_string();
        }
        match self.offset.load(Ordering::Relaxed) {
            0 => "UTC".to_string(),
            offset => {
                let minutes = offset.abs() / 60_000;
                let sign = if offset < 0 { '-' } else { '+' };
                format!("UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
            }
        }
    }

    /// No real time passes: the clock moves on by `duration`.
    fn sleep(&self, duration: Duration) {
        self.advance(duration);
    }
}
