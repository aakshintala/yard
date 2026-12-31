//! `yardd`'s own memory and processor use, sampled every 5 minutes, and at
//! the same time the request tallies and daily speed figures written
//! (contracts.md, Service).
//!
//! Holds: When the next sample and save are due, the reading, and the CPU share between
//! two readings of one run.
//!
//! Edit it for: How often `yardd` samples itself and saves, or what it reads.

use std::time::Duration;

use super::Dispatcher;
use crate::memory::Own;
use crate::store::YarddSample;
use crate::types::Timestamp;

/// The time between two samples.
const EVERY: Duration = Duration::from_secs(300);

/// What one reading gives: each `None` where the system does not say.
#[derive(Debug, Clone, Copy)]
pub(super) struct Usage {
    pub(crate) memory: Option<Own>,
    /// The processor time used since the process started.
    pub(crate) cpu: Option<Duration>,
}

fn read_usage() -> Usage {
    Usage {
        memory: crate::memory::own(),
        cpu: crate::cpu_time::own(),
    }
}

/// This run's sampling: a new run of `yardd` starts with none.
pub(super) struct Sampler {
    pub(crate) read: Box<dyn Fn() -> Usage + Send>,
    /// When the last sample was taken, on the monotonic clock.
    last: Option<Duration>,
    /// The last processor time read, and when.
    cpu: Option<(Duration, Duration)>,
}

impl Default for Sampler {
    fn default() -> Sampler {
        Sampler {
            read: Box::new(read_usage),
            last: None,
            cpu: None,
        }
    }
}

impl Dispatcher {
    /// Keep a sample when one is due.
    pub(super) fn sample_own(&mut self) {
        let now = self.clock.monotonic();
        if self
            .own
            .last
            .is_some_and(|last| now.saturating_sub(last) < EVERY)
        {
            return;
        }
        self.own.last = Some(now);
        let usage = (self.own.read)();
        let cpu_percent = usage.cpu.and_then(|cpu| {
            let (then, before) = self.own.cpu.replace((now, cpu))?;
            let elapsed = now.saturating_sub(then).as_secs_f64();
            let share = cpu.saturating_sub(before).as_secs_f64() / elapsed * 100.0;
            // Unrounded: the limit is judged on what was used.
            (elapsed > 0.0).then_some(share)
        });
        let sample = YarddSample {
            at: self.clock.now(),
            run_started: Timestamp(self.started_at),
            now_bytes: usage.memory.map(|own| own.now_bytes),
            peak_bytes: usage.memory.map(|own| own.peak_bytes),
            cpu_percent,
            allocator: crate::memory::allocator(),
        };
        if let Err(error) = self.store.note_yardd_sample(&sample) {
            eprintln!("yardd: keeping its own sample: {error}");
        }
        if let Err(error) = self.shared.save_request_tallies(&self.store) {
            eprintln!("yardd: keeping its request tallies: {error}");
        }
        if let Err(error) = self.store.save_speed_figures() {
            eprintln!("yardd: saving the daily speed figures: {error}");
        }
    }
}
