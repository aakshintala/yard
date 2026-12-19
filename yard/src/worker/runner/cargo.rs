//! The runner's `cargo`: `yard doctor` asks the process that builds to run
//! `cargo --version` in each repo's clone, so its answer is about the user
//! and toolchain a build gets, not the doctor's own (D-1067-1).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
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
        let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return run(None, "cargo: no output pipes".to_string());
        };
        let out = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stdout.read_to_string(&mut text);
            text
        });
        let err = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        });
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if started.elapsed() < CARGO_TIMEOUT => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let text = format!(
            "{}\n{}",
            out.join().unwrap_or_default(),
            err.join().unwrap_or_default()
        );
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
