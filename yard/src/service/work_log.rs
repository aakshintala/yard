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
    /// What noting itself took, for the measurement test.
    #[cfg(test)]
    pub(crate) cost: Cost,
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct Cost {
    pub(crate) nanos: std::sync::atomic::AtomicU64,
    pub(crate) spans: std::sync::atomic::AtomicU64,
}

/// Adds the time until it drops to [`Cost::nanos`].
#[cfg(test)]
struct Timed<'a>(&'a Cost, std::time::Instant);

#[cfg(test)]
impl Drop for Timed<'_> {
    fn drop(&mut self) {
        let nanos = self.1.elapsed().as_nanos() as u64;
        let order = std::sync::atomic::Ordering::Relaxed;
        self.0.nanos.fetch_add(nanos, order);
    }
}

#[derive(Default)]
struct State {
    next: u64,
    running: HashMap<u64, Running>,
    /// What was noted and not yet written, by each window's start.
    windows: BTreeMap<i64, BTreeMap<String, WorkKind>>,
}

struct Running {
    name: Cow<'static, str>,
    /// When it started.
    at: i64,
    start: Option<Own>,
    /// Listed only when memory rose over it.
    step: bool,
    /// Its name may still change, so no save writes it while it runs: a
    /// kept row could not be renamed.
    provisional: bool,
    /// The last window that counted this run.
    counted: Option<i64>,
}

impl Default for WorkLog {
    fn default() -> Self {
        WorkLog {
            read: Mutex::new(Box::new(crate::memory::own)),
            state: Mutex::default(),
            #[cfg(test)]
            cost: Cost::default(),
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
    /// Give the work the name it is kept under.
    pub(crate) fn rename(&self, name: String) {
        self.set_name(name, false);
    }

    /// Name the work for now: a later [`Span::rename`] may replace it.
    pub(crate) fn rename_for_now(&self, name: String) {
        self.set_name(name, true);
    }

    fn set_name(&self, name: String, provisional: bool) {
        if let Some(running) = self.log.state().running.get_mut(&self.id) {
            running.name = name.into();
            running.provisional = provisional;
        }
    }
}

impl Drop for Span<'_> {
    fn drop(&mut self) {
        #[cfg(test)]
        let _timed = Timed(&self.log.cost, std::time::Instant::now());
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
        // Every window it overlaps, from the last one that listed it.
        let last = window_of(at);
        let first = running.counted.unwrap_or(window_of(running.at)).min(last);
        for window in (first..=last).step_by(WINDOW_MS as usize) {
            let kind = self
                .windows
                .entry(window)
                .or_default()
                .entry(running.name.to_string())
                .or_default();
            kind.add(WorkKind {
                runs: u64::from(running.counted != Some(window)),
                rise_bytes: rise,
                peak_rise_bytes: peak_rise,
                high_bytes: high,
            });
        }
        running.counted = Some(last);
    }
}

fn window_of(at: i64) -> i64 {
    at.div_euclid(WINDOW_MS) * WINDOW_MS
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
        self.start(clock, name.into(), false, false)
    }

    /// [`WorkLog::span`] for work not yet named: it is kept under `name`
    /// only if it ends without a [`Span::rename`].
    pub(crate) fn unnamed<'a>(&'a self, clock: &'a dyn Clock, name: &'static str) -> Span<'a> {
        self.start(clock, name.into(), false, true)
    }

    /// [`WorkLog::span`] for a step of the tick.
    pub(crate) fn step<'a>(&'a self, clock: &'a dyn Clock, name: String) -> Span<'a> {
        self.start(clock, name.into(), true, false)
    }

    fn start<'a>(
        &'a self,
        clock: &'a dyn Clock,
        name: Cow<'static, str>,
        step: bool,
        provisional: bool,
    ) -> Span<'a> {
        #[cfg(test)]
        let _timed = Timed(&self.cost, std::time::Instant::now());
        #[cfg(test)]
        self.cost
            .spans
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let start = self.read();
        let at = clock.now().0;
        let mut state = self.state();
        state.next += 1;
        let id = state.next;
        state.running.insert(
            id,
            Running {
                name,
                at,
                start,
                step,
                provisional,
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
        #[cfg(test)]
        let _timed = Timed(&self.cost, std::time::Instant::now());
        self.save_through(clock, run_started, |windows, at| {
            store.save_yardd_work(windows, at)
        })
    }

    /// [`WorkLog::save`] with the write given. Work may end while it runs:
    /// what that notes waits for the next save.
    fn save_through(
        &self,
        clock: &dyn Clock,
        run_started: i64,
        write: impl FnOnce(&[WorkWindow], i64) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let now = self.read();
        let at = clock.now().0;
        let windows: Vec<WorkWindow> = {
            let mut state = self.state();
            let mut running = std::mem::take(&mut state.running);
            for work in running.values_mut().filter(|work| !work.provisional) {
                state.note(work, now, at);
            }
            state.running = running;
            std::mem::take(&mut state.windows)
                .into_iter()
                .map(|(at, kinds)| WorkWindow {
                    at,
                    run_started,
                    kinds,
                })
                .collect()
        };
        if windows.is_empty() {
            return Ok(());
        }
        write(&windows, at).inspect_err(|_| {
            let mut state = self.state();
            for window in windows {
                let kept = state.windows.entry(window.at).or_default();
                for (name, kind) in window.kinds {
                    kept.entry(name).or_default().add(kind);
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use crate::types::Timestamp;
    use crate::values::clock::fake::FakeClock;
    use std::sync::Arc;

    fn rows(store: &Store) -> Vec<(i64, Vec<String>)> {
        let windows = store.yardd_work(Timestamp(0)).unwrap();
        windows
            .into_iter()
            .map(|w| (w.at, w.kinds.into_keys().collect()))
            .collect()
    }

    fn store(name: &str) -> (Store, TempDir) {
        let dir = TempDir::new("work-log", name);
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(0)));
        let store = Store::open(&dir.path().join("yard.db"), clock).unwrap();
        (store, dir)
    }

    #[test]
    fn work_is_listed_in_every_window_it_overlaps() {
        let (store, _dir) = store("overlap");
        let log = WorkLog::default();
        let clock = FakeClock::new(Timestamp(WINDOW_MS - 1));
        let span = log.span(&clock, "GET /api/tickets");
        clock.advance(std::time::Duration::from_millis(2));
        drop(span);
        log.save(&store, &clock, 1).unwrap();
        let name = vec!["GET /api/tickets".to_string()];
        assert_eq!(rows(&store), [(0, name.clone()), (WINDOW_MS, name)]);
    }

    #[test]
    fn work_ending_in_an_old_window_during_a_write_is_not_lost() {
        let (store, _dir) = store("during-write");
        let log = WorkLog::default();
        let early = FakeClock::new(Timestamp(1));
        let late = FakeClock::new(Timestamp(WINDOW_MS));
        drop(log.span(&early, "dispatcher pass"));
        // A request ends between the save's snapshot and its write, its
        // time read before the window turned.
        log.save_through(&late, 1, |windows, at| {
            drop(log.span(&early, "GET /api/tickets"));
            store.save_yardd_work(windows, at)
        })
        .unwrap();
        log.save(&store, &late, 1).unwrap();
        assert_eq!(rows(&store)[0].0, 0);
        assert_eq!(rows(&store)[0].1, ["GET /api/tickets", "dispatcher pass"]);
    }
}
