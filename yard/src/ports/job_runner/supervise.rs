//! The supervisor: the one process that launches a job and records how it
//! ended. The live runner starts one per job, detached in its own session, so
//! the runner dying at any moment loses nothing. `yard supervise` runs it.
//!
//! In the job dir it writes:
//! - `lock`: `<pid> <start time>`, made atomically before anything else. When
//!   it exists the supervisor exits at once with [`LOCKED`]: one key never
//!   runs two jobs.
//! - `stdout`, `stderr`: the command's output (both in `stdout` with
//!   `--merge-stderr`).
//! - `exit`: how the command ended, `0`, `exit <n>`, `signal` or `timeout`,
//!   written last and with write-then-rename, after the temp dir is gone.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::live::{kill_group, process_start};

/// The exit code when another supervisor already holds the job dir.
pub const LOCKED: i32 = 3;
/// The exit code for bad arguments or a job dir it cannot use.
pub const BROKEN: i32 = 2;

struct Args {
    dir: PathBuf,
    cwd: Option<PathBuf>,
    tmp: Option<PathBuf>,
    timeout: Option<Duration>,
    merge_stderr: bool,
    command: Vec<OsString>,
}

fn parse(args: &[OsString]) -> Result<Args, String> {
    let mut parsed = Args {
        dir: PathBuf::new(),
        cwd: None,
        tmp: None,
        timeout: None,
        merge_stderr: false,
        command: Vec::new(),
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or(format!("{arg:?} needs a value"));
        match arg.to_str() {
            Some("--dir") => parsed.dir = value()?.into(),
            Some("--cwd") => parsed.cwd = Some(value()?.into()),
            Some("--tmp") => parsed.tmp = Some(value()?.into()),
            Some("--timeout-ms") => {
                let ms = value()?;
                let ms = ms.to_str().and_then(|ms| ms.parse().ok());
                parsed.timeout = Some(Duration::from_millis(ms.ok_or("bad --timeout-ms")?));
            }
            Some("--merge-stderr") => parsed.merge_stderr = true,
            Some("--") => {
                parsed.command = args.cloned().collect();
                break;
            }
            _ => return Err(format!("unknown argument {arg:?}")),
        }
    }
    if parsed.dir.as_os_str().is_empty() || parsed.command.is_empty() {
        return Err("usage: yard supervise --dir <job dir> [--cwd <dir>] [--tmp <dir>] [--timeout-ms <ms>] [--merge-stderr] -- <command...>".into());
    }
    Ok(parsed)
}

/// Run `yard supervise <args>` and return its exit code.
pub fn main(args: &[OsString]) -> i32 {
    let args = match parse(args) {
        Ok(args) => args,
        Err(message) => {
            let _ = writeln!(io::stderr(), "yard supervise: {message}");
            return BROKEN;
        }
    };
    match lock(&args.dir) {
        Ok(true) => {}
        Ok(false) => return LOCKED,
        Err(error) => {
            let _ = writeln!(io::stderr(), "yard supervise: lock: {error}");
            return BROKEN;
        }
    }
    let ended = run(&args).unwrap_or_else(|error| {
        let _ = append(&args.dir.join("stderr"), &format!("yard: {error}\n"));
        "exit 127".to_string()
    });
    if let Some(tmp) = &args.tmp
        && let Err(error) = fs::remove_dir_all(tmp)
        && error.kind() != io::ErrorKind::NotFound
    {
        let _ = writeln!(io::stderr(), "yard supervise: {}: {error}", tmp.display());
    }
    match write_atomic(&args.dir.join("exit"), &ended) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(io::stderr(), "yard supervise: exit: {error}");
            BROKEN
        }
    }
}

/// Take the job dir: a full `lock` file appears at once or not at all.
fn lock(dir: &Path) -> io::Result<bool> {
    let pid = std::process::id();
    let start = process_start(pid).unwrap_or_default();
    let mine = dir.join(format!("lock.{pid}"));
    fs::write(&mine, format!("{pid} {start}"))?;
    let taken = fs::hard_link(&mine, dir.join("lock"));
    fs::remove_file(&mine)?;
    match taken {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

fn run(args: &Args) -> io::Result<String> {
    if let Some(tmp) = &args.tmp {
        fs::create_dir_all(tmp)?;
    }
    let stdout = File::create(args.dir.join("stdout"))?;
    let stderr = match args.merge_stderr {
        true => stdout.try_clone()?,
        false => File::create(args.dir.join("stderr"))?,
    };
    let mut command = Command::new(&args.command[0]);
    command
        .args(&args.command[1..])
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        // Its own process group, so a timeout kills everything it started.
        .process_group(0);
    if let Some(cwd) = &args.cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn()?;
    let Some(timeout) = args.timeout else {
        return child.wait().map(ended);
    };
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(ended(status));
        }
        if Instant::now() >= deadline {
            kill_group(child.id(), Some(&mut child));
            let seconds = timeout.as_secs_f64();
            let log = match args.merge_stderr {
                true => "stdout",
                false => "stderr",
            };
            let note = format!("\nyard: the check timed out after {seconds} s\n");
            let _ = append(&args.dir.join(log), &note);
            return Ok("timeout".to_string());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn ended(status: ExitStatus) -> String {
    match status.code() {
        Some(0) => "0".to_string(),
        Some(code) => format!("exit {code}"),
        None => "signal".to_string(),
    }
}

pub(super) fn append(path: &Path, text: &str) -> io::Result<()> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// Write `text` to a temp file beside `path`, then rename it over `path`.
pub(super) fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(".{}.tmp", std::process::id()));
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}

unsafe extern "C" {
    fn setsid() -> i32;
}

/// A command that starts a supervisor through the `yard` binary at `yard`,
/// in a session of its own, so that it outlives the process that started it.
pub(super) fn command(yard: &Path, dir: &Path) -> Command {
    let mut command = Command::new(yard);
    command
        .arg("supervise")
        .arg("--dir")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    // SAFETY: setsid is async-signal-safe and touches no memory of the
    // parent; it runs in the forked child before exec.
    unsafe {
        command.pre_exec(|| match setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    command
}
