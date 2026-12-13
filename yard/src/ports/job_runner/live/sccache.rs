//! The shared sccache server, started by yard outside every job's group.
//!
//! sccache's own `--start-server` spawns the server as a plain child: it
//! stays in the group and session of whoever started it. A cargo that finds
//! no server inside a job would start one there, and the job's stop, which
//! kills the job's whole group and session, would kill the server under every
//! other build sharing it (switchyard sy#1909). So before a job whose host
//! builds with sccache, yard starts the server itself, in a session of its
//! own; the job's cargo finds it running and starts none.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::ports::PortError;

use super::{CHECK_ENV, LiveJobRunner, POLL, check_env_values, sccache_wrapper};

/// How long a job's launch waits for `sccache --start-server` to answer.
/// sccache waits for its server to come up and gives up on its own; this is
/// the bound should it hang.
const START_WAIT: Duration = Duration::from_secs(30);

impl LiveJobRunner {
    /// Make sure the shared sccache server is running when a build in `cwd`,
    /// with the host's check environment plus `check_env`, uses sccache:
    /// start it, outside every job's group. Its `TMPDIR` is the parent of
    /// every check run's own, which no run removes. A server already running
    /// refuses to start again, and that is fine. Nothing here fails a job: a
    /// server that does not start leaves the job's cargo to build as before.
    ///
    /// Tests must not reach the real wrapper: a test's `check_tmp` is inside
    /// a temp dir it deletes, so a server started here would break every
    /// later build on the machine. Each test that runs a job puts
    /// `no_rustc_wrapper` at the root of its temp dir.
    pub(super) fn start_sccache(&self, cwd: &Path, check_env: &[String]) -> Result<(), PortError> {
        let names = CHECK_ENV
            .into_iter()
            .chain(check_env.iter().map(String::as_str));
        let env: HashMap<&str, OsString> = check_env_values(names, &self.config.path)
            .into_iter()
            .collect();
        if let Some(wrapper) = sccache_wrapper(cwd, &|name| env.get(name).cloned()) {
            // A test build refuses the machine's own wrapper outright.
            #[cfg(test)]
            super::machine_sccache::refuse(&wrapper, cwd, env.get("PATH"))?;
            start_server(&wrapper, &self.config.check_tmp, &env);
        }
        Ok(())
    }
}

/// Run `wrapper --start-server` with `env` and `TMPDIR` at `tmp`, as the
/// leader of a new session, and wait for it. The server it spawns inherits
/// that session and group, which no job's stop reaches.
fn start_server(wrapper: &str, tmp: &Path, env: &HashMap<&str, OsString>) {
    let _ = fs::create_dir_all(tmp);
    let mut command = Command::new(wrapper);
    command
        .arg("--start-server")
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
    let Ok(mut child) = command.spawn() else {
        return;
    };
    let deadline = Instant::now() + START_WAIT;
    loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            // Still starting at the bound: the job goes on, and the start is
            // reaped whenever it ends.
            Ok(None) => {
                thread::spawn(move || child.wait());
                return;
            }
            _ => return,
        }
    }
}
