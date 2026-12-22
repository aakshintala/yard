//! Test-owned slot callers and their detached freers. Never signal a process
//! by name: the guard file and the PID file belong to this one caller.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

/// A slot caller and the files through which its guard reports descendants.
pub struct GuardedChild {
    pub child: Child,
    pub freer_file: PathBuf,
    guards: PathBuf,
    prefix: String,
    guard: Cell<Option<i32>>,
}

impl GuardedChild {
    pub fn new(child: Child, freer_file: PathBuf, guards: PathBuf, job: &str) -> Self {
        Self {
            child,
            freer_file,
            guards,
            prefix: format!("{job}.slot."),
            guard: Cell::new(None),
        }
    }

    /// Read the guard's pid while its file still exists.
    pub fn observe_guard(&self) {
        if self.guard.get().is_some() {
            return;
        }
        if let Ok(entries) = std::fs::read_dir(&self.guards) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&self.prefix)
                    && let Ok(text) = std::fs::read_to_string(entry.path())
                    && let Some(pid) = text
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().next())
                        .and_then(|pid| pid.parse::<i32>().ok())
                    && pid > 1
                {
                    self.guard.set(Some(pid));
                    return;
                }
            }
        }
    }

    pub fn freer_pids(&self) -> Vec<i32> {
        pids(&self.freer_file)
    }
}

pub fn pids(path: &Path) -> Vec<i32> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|s| s.parse::<i32>().ok())
        .filter(|pid| *pid > 1)
        .collect()
}

pub fn alive(pid: i32) -> bool {
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        && let Some((_, rest)) = stat.rsplit_once(')')
        && rest.split_whitespace().next() == Some("Z")
    {
        return false;
    }
    // SAFETY: signal zero only checks this explicitly recorded pid.
    unsafe { libc::kill(pid, 0) == 0 }
}

impl std::ops::Deref for GuardedChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}
impl std::ops::DerefMut for GuardedChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

impl Drop for GuardedChild {
    fn drop(&mut self) {
        self.observe_guard();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(pid) = self.guard.get() {
            let deadline = Instant::now() + Duration::from_secs(15);
            while alive(pid) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            // A guard that is still running after the bound is not one of
            // the recorded freer pids, so this helper never signals it.
        }
        for pid in self.freer_pids() {
            // SAFETY: only pids written by this caller's guard are signalled.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}
