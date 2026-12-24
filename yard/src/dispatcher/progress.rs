//! How long the tick running now has run and what it is doing, in memory
//! shared with `yard status` (pipeline.md, "Tick cadence"), so a dispatcher
//! stuck in one step is seen without that step writing anything.
//!
//! Holds: The running tick's start and step, and when it counts as long.
//!
//! Edit it for: How a tick's progress is noted or read.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// Minutes a tick runs before `yard status` says so: ten times the default
/// `[service] tick_secs` (D-1694-1).
pub const LONG_TICK_MINUTES: u64 = 5;

/// A tick that has run [`LONG_TICK_MINUTES`] or more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LongTick {
    /// How long it has run.
    pub ran: Duration,
    /// The step it is in, in plain words: "reading main's CI".
    pub step: &'static str,
}

/// The tick running now, `None` between ticks.
#[derive(Default)]
pub struct TickProgress(Mutex<Option<Running>>);

struct Running {
    /// The clock's monotonic reading as the tick began.
    started: Duration,
    step: &'static str,
}

impl TickProgress {
    /// Note that a tick began at `now`, a monotonic reading. It ends when
    /// the returned guard drops, so also on an error or a panic.
    pub fn begin(&self, now: Duration) -> TickRunning<'_> {
        self.set(Some(Running {
            started: now,
            step: "starting",
        }));
        TickRunning(self)
    }

    /// The tick running at `now`, a monotonic reading, once it is long.
    pub fn long(&self, now: Duration) -> Option<LongTick> {
        let running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let running = running.as_ref()?;
        let ran = now.saturating_sub(running.started);
        (ran >= Duration::from_secs(LONG_TICK_MINUTES * 60)).then_some(LongTick {
            ran,
            step: running.step,
        })
    }

    fn set(&self, running: Option<Running>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = running;
    }
}

/// A tick under way, over when this drops.
pub struct TickRunning<'a>(&'a TickProgress);

impl TickRunning<'_> {
    /// The tick goes on to `step`, said in plain words.
    pub fn step(&self, step: &'static str) {
        let mut running = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(running) = running.as_mut() {
            running.step = step;
        }
    }
}

impl Drop for TickRunning<'_> {
    fn drop(&mut self) {
        self.0.set(None);
    }
}
