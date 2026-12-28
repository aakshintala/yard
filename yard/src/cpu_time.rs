//! This process's own processor time, and the limit `yardd`'s share of a core
//! is held to (t-1747).
//!
//! Holds: The reading of the processor time this process has used since it
//! started, and the limit.
//!
//! Edit it for: How `yardd`'s processor time is read or limited.

use std::time::Duration;

/// The percent of one core `yardd` is held to. On 2026-12-24 `yardd` used 58%
/// to 92% of one core per 10 minutes on the box, from 19:20Z to 20:40Z, with
/// the fault t-1748 is to fix, whose target is a small share of a core: an
/// alert before that fix is correct. The yard role revisits the number after
/// it.
pub(crate) const CPU_LIMIT_PERCENT: u64 = 50;

/// The processor time this process has used, user and system, or `None` where
/// the system does not say.
#[cfg(target_os = "linux")]
pub(crate) fn own() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // SAFETY: `sysconf` takes one integer and only reads.
    let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let per_second = u64::try_from(per_second).ok().filter(|ticks| *ticks > 0)?;
    // The command's name, in parentheses, may hold spaces; `utime` and
    // `stime` are the 12th and 13th fields after it.
    let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace().skip(11);
    let user: u64 = fields.next()?.parse().ok()?;
    let system: u64 = fields.next()?.parse().ok()?;
    Some(Duration::from_millis((user + system) * 1000 / per_second))
}

/// The processor time this process has used, user and system, or `None` where
/// the system does not say.
#[cfg(target_os = "macos")]
pub(crate) fn own() -> Option<Duration> {
    // SAFETY: the struct is plain integers, for which zero is a value.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `usage` is a `rusage`, which the call fills.
    let code = unsafe { libc::getrusage(libc::RUSAGE_SELF, &raw mut usage) };
    let spent = |time: libc::timeval| {
        Some(
            Duration::from_secs(u64::try_from(time.tv_sec).ok()?)
                + Duration::from_micros(u64::try_from(time.tv_usec).ok()?),
        )
    };
    if code != 0 {
        return None;
    }
    Some(spent(usage.ru_utime)? + spent(usage.ru_stime)?)
}

/// The processor time this process has used, or `None` where the system does
/// not say.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn own() -> Option<Duration> {
    None
}

/// Processor time used by the calling thread, user and system.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn thread() -> Option<Duration> {
    let mut spec = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the system fills the valid timespec pointer.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut spec) } != 0 {
        return None;
    }
    let secs = u64::try_from(spec.tv_sec).ok()?;
    let nanos = u32::try_from(spec.tv_nsec)
        .ok()
        .filter(|n| *n < 1_000_000_000)?;
    Some(Duration::new(secs, nanos))
}

/// No thread clock is available on other systems.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn thread() -> Option<Duration> {
    None
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    #[test]
    fn a_process_reads_processor_time_that_grows_as_it_works() {
        let before = super::own().expect("the system says");
        let started = std::time::Instant::now();
        let mut sum = 0_u64;
        while super::own().expect("the system says") <= before {
            sum = std::hint::black_box(sum.wrapping_add(1));
            assert!(started.elapsed().as_secs() < 10, "no time counted");
        }
    }
}
