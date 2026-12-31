//! What `yardd` was doing while its memory moved: the dispatcher's tick and
//! its passes, and requests by kind, with its own memory read as each starts
//! and ends (`docs/contracts.md`, Service).
//!
//! Holds: The work running now and what is noted of each five-minute window
//! until the dispatcher's tick writes it.
//!
//! Edit it for: What is noted of a piece of work.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::memory::Own;
use crate::ports::clock::Clock;
use crate::store::{Store, StoreError, WorkKind, WorkWindow};

const WINDOW_MS: i64 = 300_000;

/// A tick's step is listed only when memory rose this much over it: every
/// tick runs every step, and the tick itself is always listed.
const STEP_RISE_BYTES: u64 = 1 << 20;

type Reader = Box<dyn Fn() -> Option<Own> + Send + Sync>;

pub(crate) struct WorkLog {
    read: Mutex<Reader>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    next: u64,
    running: HashMap<u64, Running>,
    /// Windows with something not yet written, by their start.
    windows: BTreeMap<i64, BTreeMap<String, WorkKind>>,
    dirty: bool,
}

struct Running {
    name: Cow<'static, str>,
    start: Option<Own>,
    /// Listed only when memory rose over it.
    step: bool,
    /// The last window that counted this run.
    counted: Option<i64>,
}

impl Default for WorkLog {
    fn default() -> Self {
        WorkLog {
            read: Mutex::new(Box::new(crate::memory::own)),
            state: Mutex::default(),
        }
    }
}

/// A piece of work under way, over when this drops.
pub(crate) struct Span<'a> {
    log: &'a WorkLog,
    clock: &'a dyn Clock,
    id: u64,
}

impl Span<'_> {
    pub(crate) fn rename(&self, name: String) {
        if let Some(running) = self.log.state().running.get_mut(&self.id) {
            running.name = name.into();
        }
    }
}

impl Drop for Span<'_> {
    fn drop(&mut self) {
        let now = self.log.read();
        let at = self.clock.now().0;
        let mut state = self.log.state();
        if let Some(mut running) = state.running.remove(&self.id) {
            state.note(&mut running, now, at);
        }
    }
}

impl State {
    fn note(&mut self, running: &mut Running, now: Option<Own>, at: i64) {
        let pair = running.start.zip(now);
        let rise = pair.map(|(a, b)| b.now_bytes.saturating_sub(a.now_bytes));
        let peak_rise = pair.map(|(a, b)| b.peak_bytes.saturating_sub(a.peak_bytes));
        if running.step && rise.max(peak_rise).is_none_or(|n| n < STEP_RISE_BYTES) {
            return;
        }
        let high = running
            .start
            .map(|own| own.now_bytes)
            .max(now.map(|own| own.now_bytes));
        let window = at.div_euclid(WINDOW_MS) * WINDOW_MS;
        let kind = self
            .windows
            .entry(window)
            .or_default()
            .entry(running.name.to_string())
            .or_default();
        if running.counted.replace(window) != Some(window) {
            kind.runs += 1;
        }
        kind.rise_bytes = kind.rise_bytes.max(rise);
        kind.peak_rise_bytes = kind.peak_rise_bytes.max(peak_rise);
        kind.high_bytes = kind.high_bytes.max(high);
        self.dirty = true;
    }
}

impl WorkLog {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(&self) -> Option<Own> {
        (self.read.lock().unwrap_or_else(PoisonError::into_inner))()
    }

    /// Replace the memory reading.
    #[cfg(test)]
    pub(crate) fn read_with(&self, read: impl Fn() -> Option<Own> + Send + Sync + 'static) {
        *self.read.lock().unwrap_or_else(PoisonError::into_inner) = Box::new(read);
    }

    /// Note work of the kind `name`, a fixed name with nothing from a
    /// request in it, until the span drops.
    pub(crate) fn span<'a>(
        &'a self,
        clock: &'a dyn Clock,
        name: impl Into<Cow<'static, str>>,
    ) -> Span<'a> {
        self.start(clock, name.into(), false)
    }

    /// [`WorkLog::span`] for a step of the tick.
    pub(crate) fn step<'a>(&'a self, clock: &'a dyn Clock, name: String) -> Span<'a> {
        self.start(clock, name.into(), true)
    }

    fn start<'a>(&'a self, clock: &'a dyn Clock, name: Cow<'static, str>, step: bool) -> Span<'a> {
        let start = self.read();
        let mut state = self.state();
        state.next += 1;
        let id = state.next;
        state.running.insert(
            id,
            Running {
                name,
                start,
                step,
                counted: None,
            },
        );
        Span {
            log: self,
            clock,
            id,
        }
    }

    /// Write what was noted, the work still running included, so a run that
    /// dies with it under way still names it. What cannot be written is kept.
    pub(crate) fn save(
        &self,
        store: &Store,
        clock: &dyn Clock,
        run_started: i64,
    ) -> Result<(), StoreError> {
        let now = self.read();
        let at = clock.now().0;
        let windows: Vec<WorkWindow> = {
            let mut state = self.state();
            let mut running = std::mem::take(&mut state.running);
            for work in running.values_mut() {
                state.note(work, now, at);
            }
            state.running = running;
            if !std::mem::take(&mut state.dirty) {
                return Ok(());
            }
            state
                .windows
                .iter()
                .map(|(window, kinds)| WorkWindow {
                    at: *window,
                    run_started,
                    kinds: kinds.clone(),
                })
                .collect()
        };
        if let Err(error) = store.save_yardd_work(&windows, at) {
            self.state().dirty = true;
            return Err(error);
        }
        // A window that has passed is written for the last time.
        let current = at.div_euclid(WINDOW_MS) * WINDOW_MS;
        self.state().windows.retain(|window, _| *window >= current);
        Ok(())
    }
}
