//! A build's peak memory (repos.md section 6, D-181-1): the summed resident
//! memory of every process in the build's process group, sampled every
//! second, and the most that sum reached. `ps` gives each process's group
//! and resident size the same way on Linux and macOS. Shared pages count
//! once per process, so the figure errs high, which is safe for a cap.

use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How often the group is sampled.
const EVERY: Duration = Duration::from_secs(1);

/// The summed resident memory, in KB, of the processes of group `group` in
/// `ps -A -o pgid=,rss=` output; `None` when none is in it.
pub(crate) fn group_rss_kb(ps: &str, group: u32) -> Option<u64> {
    let mut found = false;
    let mut sum = 0u64;
    for line in ps.lines() {
        let mut fields = line.split_whitespace();
        let (Some(pgid), Some(rss)) = (fields.next(), fields.next()) else {
            continue;
        };
        if pgid.parse::<u32>().ok() != Some(group) {
            continue;
        }
        if let Ok(rss) = rss.parse::<u64>() {
            found = true;
            sum = sum.saturating_add(rss);
        }
    }
    found.then_some(sum)
}

/// One sample of group `group`; `None` when `ps` fails or the group is gone.
fn sample(group: u32) -> Option<u64> {
    let out = Command::new("ps")
        .args(["-A", "-o", "pgid=,rss="])
        .output()
        .ok()?;
    group_rss_kb(&String::from_utf8_lossy(&out.stdout), group)
}

/// The size of every file under `dir`, in KB, symlinks not followed.
pub(crate) fn dir_kb(dir: &std::path::Path) -> u64 {
    fn bytes(dir: &std::path::Path) -> u64 {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut total = 0u64;
        for entry in entries.flatten() {
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            total = total.saturating_add(if meta.is_dir() {
                bytes(&entry.path())
            } else if meta.is_file() {
                meta.len()
            } else {
                0
            });
        }
        total
    }
    bytes(dir) / 1024
}

/// Samples a process group every second on a thread of its own until
/// [`Sampler::stop`].
pub(crate) struct Sampler {
    stopped: Arc<(Mutex<bool>, Condvar)>,
    thread: JoinHandle<Option<u64>>,
}

/// How often each directory's size was read by a [`Sampler`], for tests that
/// must remove what a sample is to see only after it has seen it.
#[cfg(test)]
pub(crate) mod probed {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex, PoisonError};

    static READS: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Mutex::default);

    pub(super) fn note(dir: &Path) {
        let mut reads = READS.lock().unwrap_or_else(PoisonError::into_inner);
        *reads.entry(dir.to_path_buf()).or_default() += 1;
    }

    /// How many reads of `dir` have finished.
    pub(crate) fn reads(dir: &Path) -> usize {
        let reads = READS.lock().unwrap_or_else(PoisonError::into_inner);
        reads.get(dir).copied().unwrap_or(0)
    }
}

impl Sampler {
    /// Start sampling group `group`; the first sample is a second from now.
    pub(crate) fn watch(group: u32) -> Sampler {
        Sampler::watch_every(group, EVERY)
    }

    /// [`Sampler::watch`] sampling every `every` instead of every second,
    /// as a supervisor given `--sample-every-ms` does (tests shorten it).
    pub(crate) fn watch_every(group: u32, every: Duration) -> Sampler {
        Sampler::with(every, move || sample(group))
    }

    /// Sample the bytes under `dir` every `every`: the checkout of a test
    /// slot, whose peak size [`Sampler::stop`] gives in MB.
    pub(crate) fn watch_dir_every(dir: std::path::PathBuf, every: Duration) -> Sampler {
        Sampler::with(every, move || {
            let kb = dir_kb(&dir);
            #[cfg(test)]
            probed::note(&dir);
            Some(kb)
        })
    }

    /// Start calling `probe` every `every`, for the KB it reads; the first
    /// call is `every` from now. [`Sampler::watch`] probes a process group.
    fn with(every: Duration, mut probe: impl FnMut() -> Option<u64> + Send + 'static) -> Sampler {
        let stopped = Arc::new((Mutex::new(false), Condvar::new()));
        let flag = stopped.clone();
        let thread = thread::spawn(move || {
            let (lock, changed) = &*flag;
            let mut peak: Option<u64> = None;
            let mut done = lock.lock().unwrap_or_else(|poison| poison.into_inner());
            loop {
                let (guard, waited) = changed
                    .wait_timeout_while(done, every, |stop| !*stop)
                    .unwrap_or_else(|poison| poison.into_inner());
                done = guard;
                if !waited.timed_out() {
                    return peak;
                }
                drop(done);
                if let Some(kb) = probe() {
                    peak = Some(peak.map_or(kb, |peak| peak.max(kb)));
                }
                done = lock.lock().unwrap_or_else(|poison| poison.into_inner());
            }
        });
        Sampler { stopped, thread }
    }

    /// Stop sampling: the peak in MB, rounded up; `None` when no sample
    /// found the group.
    pub(crate) fn stop(self) -> Option<u32> {
        let (lock, changed) = &*self.stopped;
        *lock.lock().unwrap_or_else(|poison| poison.into_inner()) = true;
        changed.notify_all();
        self.thread
            .join()
            .ok()
            .flatten()
            .map(|kb| u32::try_from(kb.div_ceil(1024)).unwrap_or(u32::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    #[test]
    fn the_group_sum_counts_only_that_groups_processes() {
        let ps = "  100  2048\n  100  1024\n  200 999999\n garbage\n  100 x\n";
        assert_eq!(group_rss_kb(ps, 100), Some(3072));
        assert_eq!(group_rss_kb(ps, 300), None);
    }

    /// `ps` finds a running group's resident memory, and no group once it is
    /// gone.
    #[test]
    fn ps_reads_a_running_group_and_none_once_it_is_gone() {
        let mut child = crate::testing::command("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = child.id();
        let running = sample(group);
        let _ = child.kill();
        let _ = child.wait();
        assert!(running.is_some_and(|kb| kb > 0), "{running:?}");
        assert_eq!(sample(group), None);
    }

    #[test]
    fn a_build_ending_before_its_first_sample_records_no_figure() {
        let probed = Arc::new(AtomicBool::new(false));
        let seen = probed.clone();
        let sampler = Sampler::with(Duration::from_secs(3600), move || {
            seen.store(true, Ordering::SeqCst);
            Some(1)
        });
        assert_eq!(sampler.stop(), None);
        assert!(!probed.load(Ordering::SeqCst));
    }

    /// Every sample is read, and the figure is the most of them in MB,
    /// rounded up. The test waits for each sample to be read, not for time.
    #[test]
    fn the_peak_is_the_most_of_the_samples_each_read() {
        let (read, reads) = mpsc::channel();
        let mut kb = vec![3072, 5121, 4096].into_iter();
        let sampler = Sampler::with(Duration::from_millis(1), move || {
            let next = kb.next();
            let _ = read.send(next);
            next
        });
        for _ in 0..3 {
            assert!(reads.recv().unwrap().is_some());
        }
        assert_eq!(sampler.stop(), Some(6));
    }
}
