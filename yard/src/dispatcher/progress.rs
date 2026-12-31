//! How long the tick running now has run and what it is doing, and when the
//! last one ended, in memory shared with `yard status` and the console
//! (pipeline.md, "Tick cadence"), so a dispatcher stuck in one step, or
//! stopped, is seen without it writing anything. A tick
//! that runs over [`SLOW`] also logs one line when it ends, with the wall
//! and processor time of its steps (`docs/design/pipeline.md`, section 7).
//!
//! Holds: The running tick's start, step and the time each step took, the
//! line a slow tick logs, the counts that line ends with ([`counts`]), when
//! a tick counts as long, and when the dispatcher counts as stalled.
//!
//! Edit it for: How a tick's progress is noted, read or logged.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::ports::clock::Clock;
use crate::service::work_log::{Span, WorkLog};
use crate::types::Timestamp;

/// Minutes a tick runs before `yard status` says so: ten times the default
/// `[service] tick_secs` (D-1694-1).
pub(crate) const LONG_TICK_MINUTES: u64 = 5;

/// Separately measured parts of the launch scan.
pub(super) const FITTING: &str = "fitting tickets to hosts";
pub(super) const QUOTA: &str = "checking quota";
pub(super) const ADMISSION: &str = "admitting tickets";
pub(super) const WAIT_ROWS: &str = "recording why tickets wait";

/// A tick that runs longer than this logs one line when it ends. A constant,
/// not a config key.
pub(crate) const SLOW: Duration = Duration::from_secs(1);

/// A step whose total over the tick is less than this is summed into the
/// line's last part, not named.
pub(crate) const NAMED: Duration = Duration::from_millis(50);

/// A tick that has run [`LONG_TICK_MINUTES`] or more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LongTick {
    /// How long it has run.
    pub(crate) ran: Duration,
    /// The step it is in, in plain words: "reading main's CI".
    pub(crate) step: &'static str,
}

/// No tick has finished within the limit ([`TickProgress::stalled`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stalled {
    /// When the last tick ended, or `yardd` started.
    pub(crate) since: Timestamp,
    /// The step of the long tick running now, `None` when no tick runs.
    pub(crate) step: Option<&'static str>,
}

/// What a slow tick's line counts, on the thread that did it: a tick's
/// figures are the dispatcher thread's alone.
pub(crate) mod counts {
    use std::cell::Cell;

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) struct Counts {
        pub(crate) picks: u64,
        pub(crate) stores_opened: u64,
        pub(crate) configs_built: u64,
    }

    thread_local! {
        static COUNTS: Cell<Counts> = Cell::default();
    }

    fn add(one: impl FnOnce(&mut Counts)) {
        COUNTS.with(|cell| {
            let mut counts = cell.get();
            one(&mut counts);
            cell.set(counts);
        });
    }

    /// A model pick was made.
    pub(crate) fn picked() {
        add(|counts| counts.picks += 1);
    }

    /// Explicit test support for simulating opened connections.
    #[cfg(test)]
    pub(crate) use crate::store::connection_counts::opened as store_opened;

    /// The merged config was built from the file and the stored values.
    pub(crate) fn config_built() {
        add(|counts| counts.configs_built += 1);
    }

    /// This thread's totals so far.
    pub(crate) fn now() -> Counts {
        let mut counts = COUNTS.with(Cell::get);
        counts.stores_opened = crate::store::connection_counts::now();
        counts
    }
}

/// Where a tick's line goes.
type Sink = Box<dyn Fn(&str) + Send>;

/// The tick running now, `None` between ticks.
pub(crate) struct TickProgress {
    running: Mutex<Option<Running>>,
    /// The last tick's end, or `yardd`'s start before the first: the
    /// monotonic reading and the wall clock. Locked after `running`.
    ended: Mutex<Option<(Duration, Timestamp)>>,
    /// Where a slow tick's line goes: stderr unless a test asks otherwise.
    sink: Mutex<Sink>,
}

impl Default for TickProgress {
    fn default() -> Self {
        TickProgress {
            running: Mutex::new(None),
            ended: Mutex::new(None),
            sink: Mutex::new(Box::new(|line| eprintln!("yardd: {line}"))),
        }
    }
}

struct Running {
    /// The clock's monotonic reading as the tick began.
    started: Duration,
    /// The thread's processor time as the tick began.
    cpu_started: Duration,
    /// The thread's [`counts`] as the tick began.
    counted: counts::Counts,
    /// The step the tick is in, and when and at what processor time it began.
    step: &'static str,
    step_started: Duration,
    step_cpu: Duration,
    /// The steps that have ended, one entry per step name.
    done: Vec<Part>,
}

/// One step's time over a tick: every run of it, summed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Part {
    name: &'static str,
    wall: Duration,
    cpu: Duration,
    count: u32,
}

impl TickProgress {
    /// Note that no tick has ended before now: `yardd` starts, or a tick
    /// ends.
    pub(crate) fn mark_ended(&self, clock: &dyn Clock) {
        *self.ended.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((clock.monotonic(), clock.now()));
    }

    /// Note that a tick began, on `clock`'s monotonic reading. It ends when
    /// the returned guard drops, so also on an error or a panic.
    pub(crate) fn begin(&self, clock: Arc<dyn Clock>) -> TickRunning<'_> {
        let now = clock.monotonic();
        let cpu = thread_cpu();
        *self.running() = Some(Running {
            started: now,
            cpu_started: cpu,
            counted: counts::now(),
            step: "starting",
            step_started: now,
            step_cpu: cpu,
            done: Vec::new(),
        });
        TickRunning {
            progress: self,
            clock,
            noting: None,
            span: Default::default(),
        }
    }

    /// Send a slow tick's line to `sink` instead of stderr.
    #[cfg(test)]
    pub(crate) fn log_to(&self, sink: impl Fn(&str) + Send + 'static) {
        *self.sink.lock().unwrap_or_else(PoisonError::into_inner) = Box::new(sink);
    }

    /// The tick running at `now`, a monotonic reading, once it is long.
    pub(crate) fn long(&self, now: Duration) -> Option<LongTick> {
        self.running().as_ref()?.long(now)
    }

    /// The stall at `now`, a monotonic reading: with a tick running, once
    /// it is long; with none, once the last ended 5 minutes ago, or twice
    /// `tick_secs` when that is longer. The caller leaves out a paused yard.
    pub(crate) fn stalled(&self, now: Duration, tick_secs: u64) -> Option<Stalled> {
        // Held to the end, so the tick judged long is the one `since` is for.
        let running = self.running();
        let (ended, since) = (*self.ended.lock().unwrap_or_else(PoisonError::into_inner))?;
        let step = match running.as_ref() {
            Some(running) => Some(running.long(now)?.step),
            None => {
                let limit = (LONG_TICK_MINUTES * 60).max(tick_secs.saturating_mul(2));
                if now.saturating_sub(ended) < Duration::from_secs(limit) {
                    return None;
                }
                None
            }
        };
        Some(Stalled { since, step })
    }

    fn running(&self) -> MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A tick under way, over when this drops.
pub(crate) struct TickRunning<'a> {
    progress: &'a TickProgress,
    clock: Arc<dyn Clock>,
    /// Where each step's memory is noted, and the clock it is noted by.
    noting: Option<(&'a WorkLog, &'a dyn Clock)>,
    span: RefCell<Option<Span<'a>>>,
}

impl<'a> TickRunning<'a> {
    /// Note each step from here in `work`.
    pub(crate) fn note_in(&mut self, work: &'a WorkLog, clock: &'a dyn Clock) {
        self.noting = Some((work, clock));
    }

    /// The tick goes on to `step`, said in plain words. A step that runs
    /// again later in the tick adds to its entry, and counts once more.
    pub(crate) fn step(&self, step: &'static str) {
        let now = self.clock.monotonic();
        let cpu = thread_cpu();
        if let Some((work, clock)) = self.noting {
            // The step before ends before this one starts.
            self.span.take();
            self.span
                .replace(Some(work.step(clock, format!("tick: {step}"))));
        }
        if let Some(running) = self.progress.running().as_mut() {
            running.close(now, cpu);
            running.step = step;
            running.step_started = now;
            running.step_cpu = cpu;
        }
    }
}

impl Drop for TickRunning<'_> {
    fn drop(&mut self) {
        self.span.take();
        let now = self.clock.monotonic();
        let cpu = thread_cpu();
        // The end is marked under the `running` lock, so no reader sees the
        // tick gone and the end before it.
        let ended = {
            let mut running = self.progress.running();
            self.progress.mark_ended(self.clock.as_ref());
            running.take()
        };
        let line = ended.and_then(|mut running| {
            running.close(now, cpu);
            let wall = now.saturating_sub(running.started);
            let cpu_all = cpu.saturating_sub(running.cpu_started);
            let (was, is) = (running.counted, counts::now());
            timing_line(wall, cpu_all, &running.done).map(|line| {
                format!(
                    "{line}; picks {}, stores opened {}, merged configs built {}",
                    is.picks - was.picks,
                    is.stores_opened - was.stores_opened,
                    is.configs_built - was.configs_built,
                )
            })
        });
        if let Some(line) = line {
            (self
                .progress
                .sink
                .lock()
                .unwrap_or_else(PoisonError::into_inner))(&line);
        }
    }
}

impl Running {
    /// This tick at `now`, once it is long.
    fn long(&self, now: Duration) -> Option<LongTick> {
        let ran = now.saturating_sub(self.started);
        (ran >= Duration::from_secs(LONG_TICK_MINUTES * 60)).then_some(LongTick {
            ran,
            step: self.step,
        })
    }

    /// The current step ended at `now`, at processor time `cpu`.
    fn close(&mut self, now: Duration, cpu: Duration) {
        let wall = now.saturating_sub(self.step_started);
        let cpu = cpu.saturating_sub(self.step_cpu);
        match self.done.iter_mut().find(|part| part.name == self.step) {
            Some(part) => {
                part.wall += wall;
                part.cpu += cpu;
                part.count += 1;
            }
            None => self.done.push(Part {
                name: self.step,
                wall,
                cpu,
                count: 1,
            }),
        }
    }
}

/// The line a tick over [`SLOW`] logs, `None` for one that is not:
/// `tick took 2.41 s (cpu 0.10 s): reading main's CI 2.00 s (cpu 0.01 s),
/// launching tickets 0.20 s (cpu 0.05 s, 3 times), 40 short steps 0.21 s
/// (cpu 0.02 s)`. Steps come longest first; the short ones are one sum.
fn timing_line(wall: Duration, cpu: Duration, parts: &[Part]) -> Option<String> {
    if wall <= SLOW {
        return None;
    }
    let mut named: Vec<&Part> = parts.iter().filter(|part| part.wall >= NAMED).collect();
    named.sort_by_key(|part| std::cmp::Reverse(part.wall));
    let mut texts: Vec<String> = named
        .iter()
        .map(|part| {
            let times = match part.count {
                1 => String::new(),
                count => format!(", {count} times"),
            };
            format!(
                "{} {} (cpu {}{times})",
                part.name,
                secs(part.wall),
                secs(part.cpu)
            )
        })
        .collect();
    let short: Vec<&Part> = parts.iter().filter(|part| part.wall < NAMED).collect();
    if !short.is_empty() {
        let (wall, cpu) = short
            .iter()
            .fold((Duration::ZERO, Duration::ZERO), |sum, part| {
                (sum.0 + part.wall, sum.1 + part.cpu)
            });
        let noun = if short.len() == 1 {
            "short step"
        } else {
            "short steps"
        };
        texts.push(format!(
            "{} {noun} {} (cpu {})",
            short.len(),
            secs(wall),
            secs(cpu)
        ));
    }
    Some(format!(
        "tick took {} (cpu {}): {}",
        secs(wall),
        secs(cpu),
        texts.join(", ")
    ))
}

fn secs(time: Duration) -> String {
    format!("{:.2} s", time.as_secs_f64())
}

/// The processor time this thread has used, or zero where the system does
/// not say. A wait on the network is not processor time.
#[cfg(unix)]
fn thread_cpu() -> Duration {
    let mut spec = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `spec` is a `timespec`, which the call fills.
    let code = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut spec) };
    if code != 0 {
        return Duration::ZERO;
    }
    let secs = u64::try_from(spec.tv_sec).unwrap_or(0);
    let nanos = u32::try_from(spec.tv_nsec).unwrap_or(0);
    Duration::new(secs, nanos)
}

#[cfg(not(unix))]
fn thread_cpu() -> Duration {
    Duration::ZERO
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::clock::fake::FakeClock;
    use crate::types::Timestamp;

    fn logged(progress: &TickProgress) -> Arc<Mutex<Vec<String>>> {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        progress.log_to(move |line| sink.lock().unwrap().push(line.to_string()));
        lines
    }

    fn clock() -> (Arc<FakeClock>, Arc<dyn Clock>) {
        let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        (fake, clock)
    }

    #[test]
    fn a_slow_tick_logs_its_steps_longest_first_and_a_repeated_step_once() {
        let (fake, clock) = clock();
        let progress = TickProgress::default();
        let lines = logged(&progress);
        {
            let tick = progress.begin(clock);
            fake.advance(Duration::from_millis(10)); // "starting"
            tick.step("launching tickets");
            fake.advance(Duration::from_millis(400));
            tick.step("reading main's CI");
            fake.advance(Duration::from_millis(600));
            tick.step("launching tickets");
            fake.advance(Duration::from_millis(300));
            tick.step("reading the hosts");
            fake.advance(Duration::from_millis(20));
            tick.step("reading the free lanes");
            fake.advance(Duration::from_millis(20));
        }
        let lines = lines.lock().unwrap();
        let [line] = &lines[..] else {
            panic!("{lines:?}")
        };
        // The processor time is the real thread's, so only the wall figures
        // and the order are checked.
        assert!(line.starts_with("tick took 1.35 s (cpu "), "{line}");
        let launching = line.find("launching tickets 0.70 s (cpu ");
        let main_ci = line.find(", 2 times), reading main's CI 0.60 s (cpu ");
        assert!(launching.is_some() && main_ci > launching, "{line}");
        assert!(line.contains(", 3 short steps 0.05 s (cpu "), "{line}");
    }

    #[test]
    fn a_slow_tick_names_each_part_of_the_launch_scan() {
        let (fake, clock) = clock();
        let progress = TickProgress::default();
        let lines = logged(&progress);
        {
            let tick = progress.begin(clock);
            for step in [FITTING, QUOTA, ADMISSION, FITTING, WAIT_ROWS] {
                tick.step(step);
                fake.advance(Duration::from_millis(300));
            }
        }
        let lines = lines.lock().unwrap();
        let line = &lines[0];
        for name in [
            "fitting tickets to hosts 0.60 s",
            "checking quota 0.30 s",
            "admitting tickets 0.30 s",
            "recording why tickets wait 0.30 s",
        ] {
            assert!(line.contains(name), "{line}");
        }
        assert_eq!(line.matches("fitting tickets to hosts").count(), 1);
        assert!(line.contains(", 2 times)"), "{line}");
    }

    #[test]
    fn a_slow_ticks_line_ends_with_the_ticks_own_three_counts() {
        let (fake, clock) = clock();
        let progress = TickProgress::default();
        let lines = logged(&progress);
        counts::picked(); // Before the tick: not its own.
        {
            let _tick = progress.begin(clock);
            for _ in 0..3 {
                counts::picked();
            }
            counts::store_opened();
            counts::store_opened();
            counts::config_built();
            std::thread::spawn(counts::picked).join().unwrap();
            fake.advance(Duration::from_secs(2));
        }
        let lines = lines.lock().unwrap();
        assert!(
            lines[0].ends_with("; picks 3, stores opened 2, merged configs built 1"),
            "{lines:?}"
        );
    }

    #[test]
    fn a_quick_tick_logs_nothing() {
        let (fake, clock) = clock();
        let progress = TickProgress::default();
        let lines = logged(&progress);
        {
            let tick = progress.begin(clock);
            tick.step("launching tickets");
            fake.advance(Duration::from_secs(1));
        }
        assert!(lines.lock().unwrap().is_empty());
    }

    #[test]
    fn a_tick_that_ends_in_an_error_still_logs_its_line() {
        let (fake, clock) = clock();
        let progress = TickProgress::default();
        let lines = logged(&progress);
        let ended: Result<(), &str> = (|| {
            let tick = progress.begin(clock);
            tick.step("reading main's CI");
            fake.advance(Duration::from_secs(2));
            Err("no space left")?;
            Ok(())
        })();
        assert!(ended.is_err());
        let lines = lines.lock().unwrap();
        assert!(
            lines[0].starts_with("tick took 2.00 s (cpu ")
                && lines[0].contains("reading main's CI 2.00 s"),
            "{lines:?}"
        );
        assert!(progress.long(Duration::ZERO).is_none());
    }

    #[test]
    fn a_step_is_named_only_from_its_limit_and_the_rest_is_one_sum() {
        let ms = Duration::from_millis;
        let parts = [
            Part {
                name: "a",
                wall: ms(49),
                cpu: ms(1),
                count: 1,
            },
            Part {
                name: "b",
                wall: ms(50),
                cpu: ms(2),
                count: 1,
            },
        ];
        let line = timing_line(ms(1_500), ms(3), &parts).unwrap();
        assert_eq!(
            line,
            "tick took 1.50 s (cpu 0.00 s): b 0.05 s (cpu 0.00 s), 1 short step 0.05 s (cpu 0.00 s)"
        );
        assert_eq!(timing_line(ms(1_000), ms(3), &parts), None);
    }
}
