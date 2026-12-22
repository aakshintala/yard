//! Opt-in daemon replacement for Mac launchd. Probe a changed binary before
//! draining admitted RPCs; model supervisors are deliberately not waited on.

use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use super::Runner;
use crate::worker::protocol::BUILD;

#[derive(Default)]
pub(super) struct Calls {
    draining: bool,
    active: usize,
}

pub(super) struct Call(Arc<Runner>);

impl Drop for Call {
    fn drop(&mut self) {
        let mut calls = self
            .0
            .calls
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        calls.active -= 1;
        self.0.calls.1.notify_all();
    }
}

impl Runner {
    pub(super) fn admit_call(self: &Arc<Self>) -> Option<Call> {
        let mut calls = self.calls.0.lock().unwrap_or_else(PoisonError::into_inner);
        if calls.draining {
            return None;
        }
        calls.active += 1;
        Some(Call(self.clone()))
    }

    fn drain(&self) {
        let mut calls = self.calls.0.lock().unwrap_or_else(PoisonError::into_inner);
        calls.draining = true;
        while calls.active != 0 {
            calls = self
                .calls
                .1
                .wait(calls)
                .unwrap_or_else(PoisonError::into_inner);
        }
        self.stop();
    }

    pub(super) fn watch_binary(self: &Arc<Self>, path: PathBuf) {
        let runner = self.clone();
        std::thread::spawn(move || {
            let mut previous = None;
            while !runner.stopping.load(Ordering::SeqCst) {
                let stamp = stamp(&path);
                if previous.as_ref() != Some(&stamp) {
                    previous = Some(stamp.clone());
                    match probe(&path) {
                        Ok(build) if build != BUILD => {
                            // A second rename during the probe must be probed in turn.
                            if stamp == self::stamp(&path) {
                                eprintln!(
                                    "yard runner: new build {build} at {}; draining calls",
                                    path.display()
                                );
                                runner.drain();
                                return;
                            }
                        }
                        Ok(_) => {}
                        Err(error) => eprintln!(
                            "yard runner: keeping current build: {} --version: {error}",
                            path.display()
                        ),
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    }
}

/// Inode identity plus changes made in place, including chmod. Missing paths
/// have a stable stamp too, so a failed candidate is logged just once.
fn stamp(path: &Path) -> Result<[u64; 7], std::io::ErrorKind> {
    fs::metadata(path)
        .map(|m| {
            [
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime() as u64,
                m.mtime_nsec() as u64,
                m.ctime() as u64,
                m.ctime_nsec() as u64,
            ]
        })
        .map_err(|e| e.kind())
}

/// No inherited harness secrets, no stdin, bounded time and output. A child
/// holding stdout open cannot hold the runner's update thread indefinitely.
fn probe(path: &Path) -> Result<String, String> {
    let mut child = Command::new(path)
        .arg("--version")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| e.to_string())?;
    let pgid = child.id() as libc::pid_t;
    let until = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => break Err("timed out after 5 seconds".to_string()),
            Err(e) => break Err(e.to_string()),
        }
    };
    // SAFETY: our own child's process group, also on success to close strays.
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
    let _ = child.wait();
    let status = status?;
    if !status.success() {
        return Err(format!("exited {status}"));
    }
    let mut pipe = child.stdout.take().ok_or("no version output")?;
    use std::os::fd::AsRawFd;
    // SAFETY: the pipe is live. Nonblocking also covers descendants that
    // escaped the child's group while keeping its stdout open.
    if unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut bytes = [0; 4097];
    let n = pipe.read(&mut bytes).map_err(|e| e.to_string())?;
    if n > 4096 {
        return Err("version output too long".to_string());
    }
    let text = std::str::from_utf8(&bytes[..n]).map_err(|e| e.to_string())?;
    let version = text
        .trim()
        .strip_prefix("yard ")
        .ok_or("not a yard version")?;
    let (package, build) = version.split_once('+').ok_or("no build stamp")?;
    if package.is_empty()
        || !package
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        || build.is_empty()
        || !build
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err("unrecognized yard version or build stamp".to_string());
    }
    Ok(build.to_string())
}
