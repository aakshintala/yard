//! A job's waits for build slots, which its timeout does not count
//! (`docs/design/worker.md`, section 2).
//!
//! `yard slot run` keeps one file per wait under [`DIR`] in the job's
//! directory, and both of the job's clocks, the supervisor's and the
//! runner's, read them through [`total`] and [`allowed`]. A wait's file
//! holds its start, in milliseconds since the epoch, and once it is over its
//! end. While it is open its writer holds a lock on it and moves its
//! modification time on: a wait whose writer died ends there.

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The directory of a job's wait records, in its job directory.
pub const DIR: &str = "slot-waits";

/// The environment name that gives a job's `yard slot run` that directory.
pub const ENV: &str = "YARD_SLOT_WAITS";

/// How often an open wait's modification time is moved on.
const BEAT: Duration = Duration::from_secs(1);

/// How long a job may run that has waited `waited` for slots: its `limit`
/// and the wait, at most twice the limit (D-2137-1).
pub fn allowed(limit: Duration, waited: Duration) -> Duration {
    limit.saturating_add(waited.min(limit))
}

/// An open wait, over when dropped.
pub struct Wait {
    beat: Option<(mpsc::Sender<()>, JoinHandle<()>)>,
    file: File,
}

impl Wait {
    /// Start recording a wait under `dir`, the directory [`ENV`] names. With
    /// no name there is nothing to record; a record that cannot be made is
    /// said and left, and the wait then counts toward the job's timeout.
    pub fn start(dir: Option<&Path>) -> Option<Wait> {
        match Wait::open(dir?) {
            Ok(wait) => Some(wait),
            Err(error) => {
                eprintln!("yard: could not record the slot wait for the job's timeout: {error}");
                None
            }
        }
    }

    fn open(dir: &Path) -> io::Result<Wait> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        // Not its parents: a job directory that is gone is not made again.
        match fs::create_dir(dir) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        let start = millis(SystemTime::now());
        let name = format!(
            "{}-{start}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        );
        let mut file = File::options()
            .append(true)
            .create_new(true)
            .open(dir.join(name))?;
        // SAFETY: flock takes a descriptor this file holds open.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(io::Error::last_os_error());
        }
        file.write_all(format!("{start}\n").as_bytes())?;
        let beating = file.try_clone()?;
        let (stop, stopped) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            while stopped.recv_timeout(BEAT) == Err(mpsc::RecvTimeoutError::Timeout) {
                let _ = beating.set_modified(SystemTime::now());
            }
        });
        Ok(Wait {
            beat: Some((stop, thread)),
            file,
        })
    }
}

impl Drop for Wait {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.beat.take() {
            drop(stop);
            let _ = thread.join();
        }
        let end = format!("{}\n", millis(SystemTime::now()));
        if let Err(error) = self.file.write_all(end.as_bytes()) {
            eprintln!("yard: could not record the end of the slot wait: {error}");
        }
    }
}

/// How long the waits recorded under `dir` cover, up to now: waits that
/// overlap count once. A record that cannot be read counts for nothing.
pub fn total(dir: &Path) -> Duration {
    let Ok(entries) = fs::read_dir(dir) else {
        return Duration::ZERO;
    };
    let now = millis(SystemTime::now());
    let mut waits: Vec<(u64, u64)> = entries
        .filter_map(|entry| read(&entry.ok()?.path(), now))
        .collect();
    waits.sort_unstable();
    let (mut sum, mut covered) = (0u64, 0u64);
    for (start, end) in waits {
        sum = sum.saturating_add(end.saturating_sub(start.max(covered)));
        covered = covered.max(end);
    }
    Duration::from_millis(sum)
}

/// The start and end of the wait recorded at `path`: `now` for one still
/// open.
fn read(path: &Path, now: u64) -> Option<(u64, u64)> {
    let text = fs::read_to_string(path).ok()?;
    // A line still being written has no newline yet.
    let mut lines = text
        .split_inclusive('\n')
        .map_while(|line| line.strip_suffix('\n')?.parse::<u64>().ok());
    let start = lines.next()?;
    if let Some(end) = lines.next() {
        return Some((start, end));
    }
    let file = File::open(path).ok()?;
    // SAFETY: flock takes a descriptor this file holds open. The lock, when
    // got, goes with the file at the return.
    let held = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0;
    let end = match held {
        true => now,
        false => millis(file.metadata().ok()?.modified().ok()?),
    };
    Some((start, end))
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn overlapping_waits_count_once() {
        let dir = TempDir::new("waits", "overlap");
        let waits = dir.join(DIR);
        fs::create_dir(&waits).unwrap();
        for (name, text) in [
            ("a", "1000\n5000\n"),
            ("b", "3000\n8000\n"),
            ("c", "4000\n5000\n"),
            ("d", "10000\n11000\n"),
            ("unwritten", ""),
        ] {
            fs::write(waits.join(name), text).unwrap();
        }
        assert_eq!(total(&waits), secs(8));
    }

    #[test]
    fn an_open_wait_counts_up_to_now_until_it_ends() {
        let dir = TempDir::new("waits", "open");
        let waits = dir.join(DIR);
        assert_eq!(total(&waits), Duration::ZERO);
        let wait = Wait::start(Some(&waits)).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let open = total(&waits);
        assert!(open >= Duration::from_millis(30), "{open:?}");
        drop(wait);
        let over = total(&waits);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(total(&waits), over);
    }

    /// A record with no end and no lock is one whose writer died.
    #[test]
    fn a_dead_writers_wait_stops_at_its_last_beat() {
        let dir = TempDir::new("waits", "dead");
        let waits = dir.join(DIR);
        fs::create_dir(&waits).unwrap();
        let path = waits.join("dead");
        fs::write(&path, "1000\n").unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(UNIX_EPOCH + secs(7)).unwrap();
        assert_eq!(total(&waits), secs(6));
    }

    #[test]
    fn the_extra_time_is_at_most_the_limit() {
        assert_eq!(allowed(secs(100), secs(0)), secs(100));
        assert_eq!(allowed(secs(100), secs(70)), secs(170));
        assert_eq!(allowed(secs(100), secs(500)), secs(200));
    }
}
