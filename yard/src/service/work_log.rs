//! What `yardd` was doing while its memory moved: the dispatcher's tick and
//! its passes, and requests by kind, with its own memory read as each starts
//! and ends, and the CPU its work outside console requests has used since it
//! started (`docs/contracts.md`, Service).
//!
//! Holds: The work running now and what is noted of each five-minute window
//! until the dispatcher's tick writes it, and the CPU totals by kind, which
//! are never written.
//!
//! Edit it for: What is noted of a piece of work.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::marker::PhantomData;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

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
    /// Never locked while holding `state`.
    cpu: Mutex<Cpu>,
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

#[derive(Clone, Default)]
struct CpuTotal {
    count: u64,
    cpu: Option<Duration>,
    max: Option<Duration>,
}

impl CpuTotal {
    fn add(&mut self, elapsed: Option<Duration>) {
        self.count += 1;
        if self.count == 1 {
            self.cpu = elapsed;
            self.max = elapsed;
        } else {
            self.cpu = self.cpu.zip(elapsed).map(|(a, b)| a.saturating_add(b));
            self.max = self.max.zip(elapsed).map(|(a, b)| a.max(b));
        }
    }
}

/// Thread CPU of completed work, apart from the five-minute memory windows.
#[derive(Clone)]
struct Cpu {
    kinds: BTreeMap<String, CpuTotal>,
    /// What the remainder leaves out: the outermost spans, console requests
    /// included. `None` once the thread clock could not be read for one.
    covered: Option<Duration>,
}

impl Default for Cpu {
    fn default() -> Self {
        Cpu {
            kinds: BTreeMap::new(),
            covered: Some(Duration::ZERO),
        }
    }
}

thread_local! {
    /// The CPU spans open on this thread.
    static OPEN: Cell<usize> = const { Cell::new(0) };
}

/// Counts this thread's CPU from its start until it drops. One opened while
/// another is open on the thread counts under its own kind only: the outer
/// one already takes its CPU out of the remainder.
pub(crate) struct CpuSpan<'a> {
    log: &'a WorkLog,
    /// `None` for a console request, whose totals `Requests` keeps.
    kind: Option<Cow<'static, str>>,
    start: Option<Duration>,
    outermost: bool,
    /// It reads its own thread's clock, so it stays on that thread.
    _thread: PhantomData<*const ()>,
}

impl Drop for CpuSpan<'_> {
    fn drop(&mut self) {
        let elapsed = self
            .start
            .zip(crate::cpu_time::thread())
            .and_then(|(start, end)| end.checked_sub(start));
        OPEN.set(OPEN.get().saturating_sub(1));
        let mut cpu = self.log.cpu();
        if let Some(kind) = self.kind.take() {
            cpu.kinds.entry(kind.into_owned()).or_default().add(elapsed);
        }
        if self.outermost {
            cpu.covered = cpu
                .covered
                .zip(elapsed)
                .map(|(sum, more)| sum.saturating_add(more));
        }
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
            cpu: Mutex::default(),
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
    /// A tick's step, which is counted as it is noted.
    _cpu: Option<CpuSpan<'a>>,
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

    fn cpu(&self) -> MutexGuard<'_, Cpu> {
        self.cpu.lock().unwrap_or_else(PoisonError::into_inner)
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
        let cpu = step.then(|| self.open_cpu(Some(name.clone())));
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
            _cpu: cpu,
        }
    }

    /// Count this thread's CPU as one run of `kind`, a fixed name with
    /// nothing of a ticket, path or request in it, until the span drops.
    pub(crate) fn cpu_span(&self, kind: &'static str) -> CpuSpan<'_> {
        self.open_cpu(Some(kind.into()))
    }

    /// Take a console request's CPU out of the remainder.
    pub(crate) fn request_cpu(&self) -> CpuSpan<'_> {
        self.open_cpu(None)
    }

    fn open_cpu(&self, kind: Option<Cow<'static, str>>) -> CpuSpan<'_> {
        let open = OPEN.replace(OPEN.get() + 1);
        CpuSpan {
            log: self,
            kind,
            start: crate::cpu_time::thread(),
            outermost: open == 0,
            _thread: PhantomData,
        }
    }

    /// The CPU of completed work by kind, and the process CPU left over.
    /// `process` is called after the totals are read: work that ends in
    /// between stays in the remainder, as running work does.
    pub(crate) fn cpu_snapshot(
        &self,
        process: impl FnOnce() -> Option<Duration>,
    ) -> (serde_json::Value, String) {
        let Cpu {
            kinds: totals,
            covered,
        } = self.cpu().clone();
        let remainder = process()
            .zip(covered)
            .map(|(all, covered)| all.saturating_sub(covered));
        let ms = |d: Option<Duration>| d.map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let mut rows: Vec<_> = totals.iter().collect();
        rows.sort_by(|a, b| b.1.cpu.cmp(&a.1.cpu).then_with(|| a.0.cmp(b.0)));
        let kinds: Vec<_> = rows.iter().map(|(kind, total)| serde_json::json!({
            "kind": kind, "count": total.count, "cpu_ms": ms(total.cpu), "max_cpu_ms": ms(total.max)
        })).collect();
        let mut text = String::from(
            "other work CPU (running work is not included and remains in the remainder)",
        );
        for (kind, total) in rows {
            let cpu = ms(total.cpu).map_or("-".into(), |n| n.to_string());
            let max = ms(total.max).map_or("-".into(), |n| n.to_string());
            text.push_str(&format!(
                "\n{kind}: {} runs, {cpu} ms CPU, {max} ms max",
                total.count
            ));
        }
        let remaining = ms(remainder).map_or("-".into(), |n| n.to_string());
        text.push_str(&format!("\nremainder: {remaining} ms CPU"));
        (
            serde_json::json!({"kinds": kinds, "remainder_cpu_ms": ms(remainder)}),
            text,
        )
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

    /// Spend CPU until this thread's clock has moved.
    fn work() {
        let start = crate::cpu_time::thread().unwrap();
        while crate::cpu_time::thread().unwrap() == start {}
    }

    #[test]
    fn nested_work_leaves_the_remainder_once() {
        let log = WorkLog::default();
        let outer = log.cpu_span("dispatcher tick");
        {
            let _step = log.cpu_span("tick: a step");
            work();
        }
        drop(outer);
        {
            // A console request: it leaves the remainder, under no kind here.
            let _request = log.request_cpu();
            let _nested = log.cpu_span("main CI read");
            work();
        }
        let cpu = log.cpu().clone();
        let of = |kind: &str| cpu.kinds[kind].cpu.unwrap();
        assert_eq!(cpu.kinds.len(), 3);
        assert!(of("tick: a step") > Duration::ZERO);
        let request = cpu.covered.unwrap() - of("dispatcher tick");
        assert!(request >= of("main CI read"));
        let (value, text) = log.cpu_snapshot(|| cpu.covered.map(|c| c + Duration::from_millis(30)));
        assert_eq!(value["remainder_cpu_ms"], 30);
        assert!(text.contains("remainder: 30 ms CPU"));
        assert!(text.contains("running work is not included"));
    }

    #[test]
    fn an_unreadable_clock_leaves_the_time_null() {
        let log = WorkLog::default();
        drop(log.cpu_span("backup"));
        let unread = log.cpu_snapshot(|| None).0;
        assert_eq!(unread["remainder_cpu_ms"], serde_json::Value::Null);
        assert!(unread["kinds"][0]["cpu_ms"].is_number());

        log.cpu_span("backup").start = None;
        let (value, text) = log.cpu_snapshot(|| Some(Duration::from_secs(1)));
        assert_eq!(
            value["kinds"],
            serde_json::json!([
                {"kind": "backup", "count": 2, "cpu_ms": null, "max_cpu_ms": null}
            ])
        );
        assert_eq!(value["remainder_cpu_ms"], serde_json::Value::Null);
        assert!(text.contains("backup: 2 runs, - ms CPU, - ms max"));
    }

    #[test]
    fn work_ending_as_the_process_is_read_stays_in_the_remainder() {
        let log = WorkLog::default();
        let span = log.cpu_span("backup");
        let (value, _) = log.cpu_snapshot(|| {
            work();
            drop(span);
            Some(Duration::from_millis(50))
        });
        assert_eq!(value["kinds"], serde_json::json!([]));
        assert_eq!(value["remainder_cpu_ms"], 50);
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
