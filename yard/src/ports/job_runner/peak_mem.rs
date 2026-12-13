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
pub fn group_rss_kb(ps: &str, group: u32) -> Option<u64> {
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

/// Samples a process group every second on a thread of its own until
/// [`Sampler::stop`].
pub struct Sampler {
    stopped: Arc<(Mutex<bool>, Condvar)>,
    thread: JoinHandle<Option<u64>>,
}

impl Sampler {
    /// Start sampling group `group`; the first sample is a second from now.
    pub fn watch(group: u32) -> Sampler {
        let stopped = Arc::new((Mutex::new(false), Condvar::new()));
        let flag = stopped.clone();
        let thread = thread::spawn(move || {
            let (lock, changed) = &*flag;
            let mut peak: Option<u64> = None;
            let mut done = lock.lock().unwrap_or_else(|poison| poison.into_inner());
            loop {
                let (guard, waited) = changed
                    .wait_timeout_while(done, EVERY, |stop| !*stop)
                    .unwrap_or_else(|poison| poison.into_inner());
                done = guard;
                if !waited.timed_out() {
                    return peak;
                }
                drop(done);
                if let Some(kb) = sample(group) {
                    peak = Some(peak.map_or(kb, |peak| peak.max(kb)));
                }
                done = lock.lock().unwrap_or_else(|poison| poison.into_inner());
            }
        });
        Sampler { stopped, thread }
    }

    /// Stop sampling: the peak in MB, rounded up; `None` when no sample
    /// found the group.
    pub fn stop(self) -> Option<u64> {
        let (lock, changed) = &*self.stopped;
        *lock.lock().unwrap_or_else(|poison| poison.into_inner()) = true;
        changed.notify_all();
        self.thread
            .join()
            .ok()
            .flatten()
            .map(|kb| kb.div_ceil(1024))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_group_sum_counts_only_that_groups_processes() {
        let ps = "  100  2048\n  100  1024\n  200 999999\n garbage\n  100 x\n";
        assert_eq!(group_rss_kb(ps, 100), Some(3072));
        assert_eq!(group_rss_kb(ps, 300), None);
    }

    #[test]
    fn a_build_ending_before_its_first_sample_records_no_figure() {
        let child = Command::new("sleep")
            .arg("5")
            .process_group(0)
            .spawn()
            .unwrap();
        let sampler = Sampler::watch(child.id());
        assert_eq!(sampler.stop(), None);
        stop(child);
    }

    #[test]
    fn a_running_group_is_sampled_every_second() {
        let child = Command::new("sleep")
            .arg("5")
            .process_group(0)
            .spawn()
            .unwrap();
        let sampler = Sampler::watch(child.id());
        thread::sleep(Duration::from_millis(1500));
        let peak = sampler.stop();
        stop(child);
        assert!(peak.is_some_and(|mb| mb > 0), "{peak:?}");
    }

    fn stop(mut child: std::process::Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    use std::os::unix::process::CommandExt;
}
