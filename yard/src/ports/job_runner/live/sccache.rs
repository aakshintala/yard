//! The shared sccache server, started by yard outside every job's group.
//!
//! sccache's own `--start-server` spawns the server as a plain child: it
//! stays in the group and session of whoever started it. A cargo that finds
//! no server inside a job would start one there, and the job's stop, which
//! kills the job's whole group and session, would kill the server under every
//! other build sharing it (switchyard sy#1909). So before a job whose host
//! builds with sccache, yard starts the server itself, in a session of its
//! own; the job's cargo finds it running and starts none. It outlives every
//! job, so yard also stops it before it stops the machine under it
//! (machines.md section 3).

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::ports::PortError;

use super::{CHECK_ENV, LiveJobRunner, POLL, check_env_values, failed, sccache_wrapper};

/// How long a job's launch waits for `sccache --start-server` to answer.
/// sccache waits for its server to come up and gives up on its own; this is
/// the bound should it hang. A runner's own may differ
/// ([`LiveJobRunner::with_sccache_wait`], tests only).
pub(super) const START_WAIT: Duration = Duration::from_secs(30);

/// The file in the state root naming each wrapper yard has started a server
/// through, one a line, so a runner that restarted can still stop it.
const WRAPPERS: &str = "sccache-wrappers";

/// The wrapper variables a test build's model job does not inherit from its
/// caller, both for the sccache start and for the job itself: the two must
/// agree on the wrapper.
#[cfg(test)]
pub(super) const CALLER_WRAPPER_NAMES: [&str; 2] = ["RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"];

/// The environment a job's cargo runs with, by name.
pub(super) type JobEnv = HashMap<OsString, OsString>;

impl LiveJobRunner {
    /// A check's environment: the host's `CHECK_ENV` names plus `check_env`.
    pub(super) fn check_job_env(&self, check_env: &[String]) -> JobEnv {
        let names = CHECK_ENV
            .into_iter()
            .chain(check_env.iter().map(String::as_str));
        check_env_values(names, &self.config.path)
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect()
    }

    /// A model job's environment as its cargo sees it: the worker's own, its
    /// `PATH` the host's `[jobs] path`, then the order's variables over it.
    pub(super) fn model_job_env(&self, order_env: &[(String, String)]) -> JobEnv {
        let mut env: JobEnv = std::env::vars_os()
            // The server outlives the job: it gets none of yard's own.
            .filter(|(name, _)| !name.to_string_lossy().starts_with("YARD_"))
            .collect();
        // A test's worker is the test process, whose environment is its
        // caller's: `yard slot run` sets the wrapper names empty, and a Mac
        // shell may name the machine's sccache. Either would decide over the
        // test's own cargo config, so a test's model job takes its wrapper
        // from that config or its order alone.
        #[cfg(test)]
        for name in CALLER_WRAPPER_NAMES {
            env.remove(OsStr::new(name));
        }
        env.insert("PATH".into(), self.config.path.clone());
        for (name, value) in order_env {
            env.insert(name.into(), value.into());
        }
        env
    }

    /// Make sure the shared sccache server is running when a build in `cwd`
    /// with the environment `env` uses sccache: start it, outside every job's
    /// group, with that environment, from `cwd`. Its `TMPDIR` is the parent
    /// of every check run's own, which no run removes. A server already
    /// running refuses to start again, and that is fine. Then `--show-stats`
    /// must answer: it connects to the server, or starts one itself, and a
    /// server that does not answer in time, or a wrapper that cannot run,
    /// fails the job's start, since the job's cargo would otherwise reach
    /// sccache first and start the server inside the job's group.
    ///
    /// Tests must not reach the real wrapper: a test's `check_tmp` is inside
    /// a temp dir it deletes, so a server started here would break every
    /// later build on the machine. Each test that runs a job puts
    /// `no_rustc_wrapper` at the root of its temp dir.
    pub(super) fn start_sccache(&self, cwd: &Path, env: &JobEnv) -> Result<(), PortError> {
        let lookup = |name: &str| env.get(OsStr::new(name)).cloned();
        if let Some(wrapper) = sccache_wrapper(cwd, &lookup) {
            // A test build refuses the machine's own wrapper outright.
            #[cfg(test)]
            super::machine_sccache::refuse(&wrapper, cwd, env.get(OsStr::new("PATH")))?;
            // `--start-server` is refused when a server runs, and may fail
            // for other reasons, so its result is not read; `--show-stats`
            // then connects to the server, or starts one itself, and its
            // answer is the proof. Both run detached, so whichever starts
            // the server leaves it outside the job's group.
            let tmp = &self.config.check_tmp;
            let wait = self.sccache_wait;
            self.note_wrapper(&wrapper, cwd);
            let _ = run_detached(&wrapper, "--start-server", cwd, tmp, env, wait);
            run_detached(&wrapper, "--show-stats", cwd, tmp, env, wait).map_err(|why| {
                failed(format!(
                    "the shared sccache server does not answer through {wrapper}: {why}"
                ))
            })?;
        }
        Ok(())
    }

    fn wrappers(&self) -> PathBuf {
        self.config.state.join(WRAPPERS)
    }

    /// Keep `wrapper` for [`LiveJobRunner::stop_sccache`]. One named by a
    /// path relative to `cwd` is kept in full; a plain name stays for `PATH`.
    fn note_wrapper(&self, wrapper: &str, cwd: &Path) {
        let name = match wrapper.contains('/') {
            true => cwd.join(wrapper).to_string_lossy().into_owned(),
            false => wrapper.to_string(),
        };
        let file = self.wrappers();
        let kept = fs::read_to_string(&file).unwrap_or_default();
        if kept.lines().any(|line| line == name) {
            return;
        }
        let noted = fs::create_dir_all(&self.config.state)
            .and_then(|()| fs::OpenOptions::new().create(true).append(true).open(&file))
            .and_then(|mut file| file.write_all(format!("{name}\n").as_bytes()));
        if let Err(error) = noted {
            eprintln!("yard: keeping the sccache wrapper's name: {error}");
        }
    }

    /// Stop each sccache server yard has started here. sccache finishes what
    /// the server is writing first. A wrapper that finds no server says so by
    /// failing, as one that is gone does, so a failure is only logged.
    pub(crate) fn stop_sccache(&self) {
        let env = self.model_job_env(&[]);
        let kept = fs::read_to_string(self.wrappers()).unwrap_or_default();
        for wrapper in kept.lines() {
            let cwd = &self.config.state;
            #[cfg(test)]
            super::machine_sccache::refuse(wrapper, cwd, env.get(OsStr::new("PATH"))).unwrap();
            let tmp = &self.config.check_tmp;
            let wait = self.sccache_wait;
            if let Err(why) = run_detached(wrapper, "--stop-server", cwd, tmp, &env, wait) {
                eprintln!("yard: stopping the sccache server through {wrapper}: {why}");
            }
        }
    }
}

/// Run `wrapper <arg>` from `cwd` with `env` and `TMPDIR` at `tmp`, as the
/// leader of a new session, and wait for it. A server it spawns inherits
/// that session and group, which no job's stop reaches. An error says the
/// command could not run, exited unsuccessfully, or was still running at
/// `wait` and was killed.
fn run_detached(
    wrapper: &str,
    arg: &str,
    cwd: &Path,
    tmp: &Path,
    env: &JobEnv,
    wait: Duration,
) -> Result<(), String> {
    let _ = fs::create_dir_all(tmp);
    let mut command = Command::new(wrapper);
    command
        .arg(arg)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .env("TMPDIR", tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and touches no memory of the
    // parent; it runs in the forked child before exec.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("{arg} could not run: {error}"))?;
    let deadline = Instant::now() + wait;
    loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{arg} took over {} s", wait.as_secs()));
            }
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("{arg} {status}")),
            Err(error) => return Err(format!("{arg} could not be waited on: {error}")),
        }
    }
}
