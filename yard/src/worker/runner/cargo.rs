//! The runner's `cargo`: `yard doctor` asks the process that builds to run
//! `cargo --version` in each repo's clone, so its answer is about the user
//! and toolchain a build gets, not the doctor's own (D-1067-1).

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use super::{Answer, Runner};
use crate::ports::PortError;
use crate::ports::git::live::repo_path;
use crate::ports::job_runner::live::{CHECK_ENV, check_env_values};
use crate::worker::failed;
use crate::worker::protocol::{CargoReport, CargoRun};

/// How long one `cargo --version` may take: rustup may first install the
/// toolchain a repo pins.
const CARGO_TIMEOUT: Duration = Duration::from_secs(300);

/// How long to wait for cargo's output once it has ended.
#[cfg(not(test))]
const READ_GRACE: Duration = Duration::from_secs(5);
#[cfg(test)]
const READ_GRACE: Duration = Duration::from_millis(500);

impl Runner {
    /// `cargo --version` in the clone of each of `repos`, with the
    /// environment a check gets, and the user this runner runs as.
    pub(crate) fn cargo(&self, repos: &[String]) -> Result<Answer, PortError> {
        // SAFETY: geteuid cannot fail.
        let uid = unsafe { libc::geteuid() };
        let user = crate::accounts::user_name(uid).unwrap_or_else(|| uid.to_string());
        let repos = repos
            .iter()
            .map(|repo| match repo_path(repo) {
                Ok(relative) => self.cargo_in(repo, &self.config.clones.join(relative)),
                Err(error) => CargoRun {
                    repo: repo.clone(),
                    status: None,
                    output: error.to_string(),
                },
            })
            .collect();
        serde_json::to_value(CargoReport { uid, user, repos })
            .map(Answer::Value)
            .map_err(|e| failed(e.to_string()))
    }

    fn cargo_in(&self, repo: &str, clone: &Path) -> CargoRun {
        let run = |status, output: String| CargoRun {
            repo: repo.to_string(),
            status,
            output: output.trim().to_string(),
        };
        if !clone.is_dir() {
            return run(None, format!("no clone at {}", clone.display()));
        }
        let mut command = Command::new("cargo");
        command
            .arg("--version")
            .current_dir(clone)
            .env_clear()
            // Its own process group, so a timeout reaches what cargo started.
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let path = std::ffi::OsString::from(&self.config.path);
        let names = CHECK_ENV
            .into_iter()
            .chain(self.config.check_env.iter().map(String::as_str));
        for (name, value) in check_env_values(names, &path) {
            command.env(name, value);
        }
        // `Command` looks a bare program up on the child's `PATH`.
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return run(None, format!("cargo on PATH {}: {error}", self.config.path));
            }
        };
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return run(None, "cargo: no output pipes".to_string());
        };
        let pgid = child.id() as libc::pid_t;
        // Read as it comes, so what cargo wrote before a descendant took
        // the pipe survives the wait for EOF being given up.
        let (out, err) = (Buffer::default(), Buffer::default());
        let (send, receive) = std::sync::mpsc::channel::<()>();
        for (buffer, mut pipe) in [
            (out.clone(), Box::new(stdout) as Box<dyn Read + Send>),
            (err.clone(), Box::new(stderr) as Box<dyn Read + Send>),
        ] {
            let send = send.clone();
            std::thread::spawn(move || {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = pipe.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    buffer
                        .0
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .extend_from_slice(&chunk[..n]);
                }
                let _ = send.send(());
            });
        }
        drop(send);
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if started.elapsed() < CARGO_TIMEOUT => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => {
                    // SAFETY: kill on our own child's process group.
                    unsafe { libc::kill(-pgid, libc::SIGKILL) };
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        // A descendant may hold a pipe open: wait a bounded time for the
        // output, then kill the group and leave the readers behind.
        let until = Instant::now() + READ_GRACE;
        for _ in 0..2 {
            let left = until.saturating_duration_since(Instant::now());
            if receive.recv_timeout(left).is_err() {
                break;
            }
        }
        // SAFETY: as above; nothing is left of the group but strays.
        unsafe { libc::kill(-pgid, libc::SIGKILL) };
        let text = format!("{}\n{}", out.text(), err.text());
        match status {
            Some(status) => run(status.code(), text),
            None => run(
                None,
                format!(
                    "cargo --version did not finish in {} s: {text}",
                    CARGO_TIMEOUT.as_secs()
                ),
            ),
        }
    }
}

/// Output a reader thread fills while the runner waits.
#[derive(Clone, Default)]
struct Buffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl Buffer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }
}
