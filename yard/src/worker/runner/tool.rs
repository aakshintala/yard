//! Whether a harness's program is there and signed in, as the user this
//! process runs as: a role's runner answers `yard doctor` with it, and the
//! doctor runs it itself for a role with no runner. Edited for what that
//! probe looks at.

use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::worker::protocol::ToolReport;

/// How long a login status command may take.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

/// Whether `program` is found on `path` (itself when it has a `/`), and
/// whether `harness`'s own status command says it is signed in. It starts no
/// model, and nothing the command prints is read. `signed_in` is `None` when
/// the tool has no way to ask, or the command did not finish.
pub(crate) fn probe(harness: &str, program: &str, path: &str) -> ToolReport {
    let Some(file) = find(program, path) else {
        return ToolReport {
            found: false,
            signed_in: None,
        };
    };
    let signed_in = harness::Driver::named(harness)
        .and_then(harness::Driver::login_status_args)
        .and_then(|args| succeeds(&file, args, path));
    ToolReport {
        found: true,
        signed_in,
    }
}

fn find(program: &str, path: &str) -> Option<PathBuf> {
    let runs = |file: &Path| {
        let Ok(c_path) = std::ffi::CString::new(file.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c_path` is a NUL-terminated string that outlives the call.
        let allowed = unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0;
        allowed && file.is_file()
    };
    if program.contains('/') {
        return Some(PathBuf::from(program)).filter(|file| runs(file));
    }
    std::env::split_paths(path)
        .map(|dir| dir.join(program))
        .find(|file| runs(file))
}

fn succeeds(program: &Path, args: &[&str], path: &str) -> Option<bool> {
    let mut child = Command::new(program)
        .args(args)
        .env("PATH", path)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        // Its own process group, so a timeout reaches what it started.
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) if started.elapsed() < LOGIN_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                // SAFETY: kill on our own child's process group.
                unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
                let _ = child.wait();
                return None;
            }
        }
    }
}
