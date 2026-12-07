//! The supervisor: the one process that launches a job and records how it
//! ended. The live runner starts one per job, detached in its own session, so
//! the runner dying at any moment loses nothing. `yard supervise` runs it.
//!
//! It refuses to start, exiting with [`BROKEN`], unless the job dir already
//! holds the job's inputs: `kind` and `findings`, and `prompt.md` for any
//! kind but `check`.
//!
//! The supervisor leads its own session, so its session id is its pid. The
//! command leads its own process group, so a timeout can kill the group
//! without killing the supervisor, but stays in the session. A runner that
//! finds the supervisor dead stops everything it started by that session id
//! alone, so nothing written after the spawn matters to it.
//!
//! In the job dir it writes:
//! - `lock`: `<pid> <start time>`, made atomically before anything else but
//!   taking the session, so the pid in it is the session id. When it exists
//!   the supervisor exits at once with [`LOCKED`]: one key never runs two
//!   jobs. A runner that stops a job no supervisor has locked takes the lock
//!   itself, with [`STOPPED`] in it, so a supervisor that arrives later never
//!   runs it.
//! - `stdout`, `stderr`: the command's output (both in `stdout` with
//!   `--merge-stderr`).
//! - `exit`: how the command ended, `0`, `exit <n>`, `signal` or `timeout`,
//!   or `cleanup` when the temp dir could not be removed, written last and
//!   with write-then-rename, after the temp dir is gone.
//! - `timeout`: with `--job-timeout-ms`, for a model job. Once `delegate run`
//!   ended well, the supervisor watches the `delegate` job whose id it
//!   printed until the limit, counted from the lock's time. When the job
//!   still runs then, it writes this file, the note the job's log ends with,
//!   and cancels the job. It is written after `exit`, so the runner reads the
//!   job's end as before; the runner confirms the cancel.
//!
//! With `--lease <file>`, as a worker starts it, the supervisor holds the job
//! to the host's lease: the file holds the time, in ms since the epoch, after
//! which nothing may run (`docs/design/worker.md` section 5). It reads the
//! file before it starts the command and every [`LEASE_CHECK`] after; once
//! the time is past, or the file is gone, it stops the command and records
//! `exit` as `lost`. A model job's `delegate` job is held the same way after
//! `delegate run` ends, and cancelled once the lease is past.
//!
//! With `--builtin` and no command, it runs a model job on a `builtin`
//! harness itself, as [`super::builtin`] describes, and applies the job's
//! limit, the lease and the harness's idle windows while it runs.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::live::{kill_group, process_start};

/// Test builds only: when set, the supervisor kills itself with SIGKILL right
/// after it spawns the command.
#[cfg(debug_assertions)]
pub const DIE_AFTER_SPAWN: &str = "YARD_TEST_DIE_AFTER_SPAWN";

/// The exit code when another supervisor already holds the job dir.
pub const LOCKED: i32 = 3;
/// What `lock` holds when a stop took it before any supervisor: no pid.
pub const STOPPED: &str = "stopped";
/// The exit code for bad arguments or a job dir it cannot use.
pub const BROKEN: i32 = 2;
/// The file a model job's dir holds once it ran past its limit.
pub const TIMED_OUT: &str = "timeout";
/// How often a supervisor with `--lease` reads the lease.
pub const LEASE_CHECK: Duration = Duration::from_secs(10);
/// How long a supervisor holding a model job to its lease alone waits after
/// a `delegate watch` that failed.
const WATCH_RETRY: Duration = Duration::from_secs(1);
/// How a job stopped at the end of its host's lease ended.
pub const LOST: &str = "lost";

/// Whether the lease in `path` has ended: the time it holds, in ms since
/// the epoch, is past, or the file cannot be read. A worker writes it before
/// any job starts, so a missing file is a lease nobody renewed.
pub fn lease_past(path: &Path) -> bool {
    let until = fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse::<u128>().ok());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    until.is_none_or(|until| now >= until)
}

/// The note a job stopped at the end of its host's lease ends with.
fn lease_note() -> &'static str {
    "\nyard: the host's lease with yardd ended, so the job was stopped\n"
}

/// What a timed-out model job's last log line begins with.
pub const TIMEOUT_NOTE_START: &str = "yard: the job ran past its timeout of ";

/// The note a timed-out model job's log ends with.
pub(super) fn timeout_note(limit: Duration) -> String {
    format!(
        "{TIMEOUT_NOTE_START}{} s and was cancelled\n",
        limit.as_secs()
    )
}

/// Whether `log` ends with the note of a job the supervisor cancelled at its
/// timeout.
pub fn ends_timed_out(log: &str) -> bool {
    log.trim_end()
        .lines()
        .next_back()
        .is_some_and(|line| line.starts_with(TIMEOUT_NOTE_START))
}

struct Args {
    dir: PathBuf,
    cwd: Option<PathBuf>,
    tmp: Option<PathBuf>,
    timeout: Option<Duration>,
    job_timeout: Option<Duration>,
    lease: Option<PathBuf>,
    /// The `delegate` that watches and cancels a model job's `delegate` job,
    /// when it is not the command's own: a pinned job's command is its
    /// version's `delegate`, which must not decide when the job stops.
    control: Option<OsString>,
    merge_stderr: bool,
    builtin: bool,
    /// A builtin job's `ctl` takes a `send` from the supervisor's own user
    /// too: the worker and the jobs are one user on this host.
    own_uid_sends: bool,
    /// A builtin job's supervisor listens here too, for a worker that
    /// cannot enter the job's directory.
    send_socket: Option<PathBuf>,
    command: Vec<OsString>,
}

fn parse(args: &[OsString]) -> Result<Args, String> {
    let mut parsed = Args {
        dir: PathBuf::new(),
        cwd: None,
        tmp: None,
        timeout: None,
        job_timeout: None,
        lease: None,
        control: None,
        merge_stderr: false,
        builtin: false,
        own_uid_sends: false,
        send_socket: None,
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
            Some("--job-timeout-ms") => {
                let ms = value()?;
                let ms = ms.to_str().and_then(|ms| ms.parse().ok());
                let ms = ms.ok_or("bad --job-timeout-ms")?;
                parsed.job_timeout = Some(Duration::from_millis(ms));
            }
            Some("--lease") => parsed.lease = Some(value()?.into()),
            Some("--control") => parsed.control = Some(value()?),
            Some("--merge-stderr") => parsed.merge_stderr = true,
            Some("--builtin") => parsed.builtin = true,
            Some("--own-uid-sends") => parsed.own_uid_sends = true,
            Some("--send-socket") => parsed.send_socket = Some(value()?.into()),
            Some("--") => {
                parsed.command = args.cloned().collect();
                break;
            }
            _ => return Err(format!("unknown argument {arg:?}")),
        }
    }
    if parsed.dir.as_os_str().is_empty() || parsed.command.is_empty() != parsed.builtin {
        return Err("usage: yard supervise --dir <job dir> [--cwd <dir>] [--tmp <dir>] [--timeout-ms <ms>] [--job-timeout-ms <ms>] [--lease <file>] [--control <delegate>] [--merge-stderr] (-- <command...> | --builtin [--own-uid-sends] [--send-socket <path>])".into());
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
    let check = match inputs(&args.dir) {
        Ok(check) => check,
        Err(message) => {
            let _ = writeln!(io::stderr(), "yard supervise: {message}");
            return BROKEN;
        }
    };
    if let Err(error) = lead_session() {
        let _ = writeln!(io::stderr(), "yard supervise: session: {error}");
        return BROKEN;
    }
    match lock(&args.dir) {
        Ok(true) => {}
        Ok(false) => return LOCKED,
        Err(error) => {
            let _ = writeln!(io::stderr(), "yard supervise: lock: {error}");
            return BROKEN;
        }
    }
    let log = match args.merge_stderr {
        true => "stdout",
        false => "stderr",
    };
    if args.lease.as_deref().is_some_and(lease_past) {
        let _ = append(&args.dir.join(log), lease_note());
        if let Err(error) = write_atomic(&args.dir.join("exit"), LOST) {
            let _ = writeln!(io::stderr(), "yard supervise: exit: {error}");
            return BROKEN;
        }
        return 0;
    }
    let ran = match args.builtin {
        true => super::builtin::run(
            &args.dir,
            args.lease.as_deref(),
            args.job_timeout,
            args.own_uid_sends,
            args.send_socket.as_deref(),
        ),
        false => run(&args),
    };
    let mut ended = ran.unwrap_or_else(|error| {
        let _ = append(&args.dir.join("stderr"), &format!("yard: {error}\n"));
        "exit 127".to_string()
    });
    if let Some(tmp) = &args.tmp
        && let Err(error) = remove_tree(tmp)
    {
        let note = format!("\nyard: could not remove {}: {error}\n", tmp.display());
        let _ = append(&args.dir.join(log), &note);
        ended = "cleanup".to_string();
    }
    if let Err(error) = write_atomic(&args.dir.join("exit"), &ended) {
        let _ = writeln!(io::stderr(), "yard supervise: exit: {error}");
        return BROKEN;
    }
    // Only a model job's command is `delegate run`, whose job is held; a
    // check's command is the check itself, and a builtin job has no
    // `delegate` job to hold.
    if !check
        && !args.builtin
        && ended == "0"
        && (args.job_timeout.is_some() || args.lease.is_some())
    {
        hold_to(
            &args.dir,
            args.control.as_ref().unwrap_or(&args.command[0]),
            args.job_timeout,
            args.lease.as_deref(),
        );
    }
    0
}

/// Hold the `delegate` job `delegate run` printed the id of to `limit`,
/// counted from the time of the job dir's `lock`, and to the lease in
/// `lease`: watch it until then, and when it still runs, cancel it. Past the
/// limit it writes [`TIMED_OUT`] first; past the lease it rewrites `exit` as
/// [`LOST`] after. The lock's time is read on every turn, so a test can move
/// it. A watch that fails other than by timing out is tried again after a
/// pause, so the limit and the lease still hold the job.
fn hold_to(dir: &Path, delegate: &OsString, limit: Option<Duration>, lease: Option<&Path>) {
    let stdout = fs::read_to_string(dir.join("stdout")).unwrap_or_default();
    let Some(id) = stdout
        .lines()
        .next()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return;
    };
    let delegate = |args: &[&str]| {
        Command::new(delegate)
            .args(args)
            // Under Claude Code `delegate watch` ignores `--timeout`.
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    };
    let lost = loop {
        if lease.is_some_and(lease_past) {
            break true;
        }
        let mut left = match limit {
            Some(limit) => {
                let started = fs::metadata(dir.join("lock")).and_then(|meta| meta.modified());
                let Ok(started) = started else { return };
                let left = limit.saturating_sub(started.elapsed().unwrap_or_default());
                if left.is_zero() {
                    break false;
                }
                left
            }
            None => LEASE_CHECK,
        };
        if lease.is_some() {
            left = left.min(LEASE_CHECK);
        }
        let seconds = left.as_millis().div_ceil(1000).max(1).to_string();
        match delegate(&["watch", id, "--timeout", &seconds]).map(|status| status.code()) {
            Ok(Some(0)) => return,
            // Still running at the watch's timeout: look at the clock again.
            Ok(Some(1)) => {}
            // The watch failed: try again, so the job is still held to its
            // limit and its lease. With only a lease, a pause long enough not
            // to spin until it ends and the job is cancelled.
            _ if limit.is_some() => thread::sleep(Duration::from_millis(20)),
            _ => thread::sleep(WATCH_RETRY),
        }
    };
    if lost {
        let _ = append(&dir.join("stderr"), lease_note());
        let _ = delegate(&["cancel", id]);
        let _ = write_atomic(&dir.join("exit"), LOST);
        return;
    }
    let note = timeout_note(limit.unwrap_or_default());
    let _ = append(&dir.join("stderr"), &format!("\n{note}"));
    if write_atomic(&dir.join(TIMED_OUT), &note).is_ok() {
        let _ = delegate(&["cancel", id]);
    }
}

/// The job's inputs are in `dir`: `kind`, `findings`, and `prompt.md` unless
/// the kind is `check`. Returns whether the kind is `check`.
fn inputs(dir: &Path) -> Result<bool, String> {
    let kind = fs::read_to_string(dir.join("kind"));
    let kind = kind.map_err(|error| format!("{}/kind: {error}", dir.display()))?;
    let check = kind.trim() == "check";
    let mut needed = vec!["findings"];
    if !check {
        needed.push("prompt.md");
    }
    match needed.into_iter().find(|name| !dir.join(name).is_file()) {
        Some(name) => Err(format!(
            "{}/{name}: the job's input is missing",
            dir.display()
        )),
        None => Ok(check),
    }
}

/// Remove the tree at `root`, first making every dir in it owner-readable,
/// -writable and -searchable, so a dir the command locked does not stop it.
/// Symlinks are removed, never followed. A tree already gone is removed.
pub(super) fn remove_tree(root: &Path) -> io::Result<()> {
    fn open_up(path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_dir() {
            return Ok(());
        }
        let mode = meta.permissions().mode() | 0o700;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        for entry in fs::read_dir(path)? {
            open_up(&entry?.path())?;
        }
        Ok(())
    }
    match open_up(root).and_then(|()| fs::remove_dir_all(root)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !root.exists() => Ok(()),
        removed => removed,
    }
}

/// Take the job dir: a full `lock` file appears at once or not at all.
fn lock(dir: &Path) -> io::Result<bool> {
    let pid = std::process::id();
    let start = process_start(pid).unwrap_or_default();
    take_lock(dir, &pid.to_string(), &format!("{pid} {start}"))
}

/// Make `lock` in `dir` hold `content`, atomically, unless it exists: `true`
/// when this call made it. `tag` names the temp file it is built in and must
/// be unique among callers that may race.
pub(super) fn take_lock(dir: &Path, tag: &str, content: &str) -> io::Result<bool> {
    let mine = dir.join(format!("lock.{tag}"));
    fs::write(&mine, content)?;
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
    #[cfg(debug_assertions)]
    if std::env::var_os(DIE_AFTER_SPAWN).is_some() {
        // SAFETY: kill takes plain integers and touches no memory.
        unsafe { kill(std::process::id() as i32, 9) };
    }
    if args.timeout.is_none() && args.lease.is_none() {
        return child.wait().map(ended);
    }
    let deadline = args.timeout.map(|timeout| Instant::now() + timeout);
    let mut lease_read = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(ended(status));
        }
        if let Some(lease) = &args.lease
            && lease_read.elapsed() >= LEASE_CHECK
        {
            lease_read = Instant::now();
            if lease_past(lease) {
                kill_group(child.id(), Some(&mut child));
                let log = match args.merge_stderr {
                    true => "stdout",
                    false => "stderr",
                };
                let _ = append(&args.dir.join(log), lease_note());
                return Ok(LOST.to_string());
            }
        }
        if let Some(deadline) = deadline
            && Instant::now() >= deadline
        {
            let timeout = args.timeout.unwrap_or_default();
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

pub fn append(path: &Path, text: &str) -> io::Result<()> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// Write `text` to a temp file beside `path`, then rename it over `path`.
/// The temp name carries the pid and a per-call counter, so two threads
/// writing the same `path` at once never share a temp file.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    static CALLS: AtomicU64 = AtomicU64::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(".{}.{call}.tmp", std::process::id()));
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}

unsafe extern "C" {
    fn setsid() -> i32;
    fn getsid(pid: i32) -> i32;
    #[cfg(debug_assertions)]
    fn kill(pid: i32, signal: i32) -> i32;
}

/// Make this process the leader of its own session, so its session id is its
/// pid. It is already the leader when `command` started it.
fn lead_session() -> io::Result<()> {
    // SAFETY: getsid and setsid take plain integers and touch no memory.
    unsafe {
        if getsid(0) == std::process::id() as i32 || setsid() != -1 {
            return Ok(());
        }
    }
    Err(io::Error::last_os_error())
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use super::*;

    #[test]
    fn concurrent_write_atomic_calls_on_one_target_both_succeed() {
        let dir = std::env::temp_dir().join(format!("yard-write-atomic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("exit");
        for round in 0..200 {
            let barrier = Arc::new(Barrier::new(2));
            let writers: Vec<_> = ["0", "stopped"]
                .into_iter()
                .map(|text| {
                    let (barrier, target) = (Arc::clone(&barrier), target.clone());
                    thread::spawn(move || {
                        barrier.wait();
                        write_atomic(&target, text)
                    })
                })
                .collect();
            for writer in writers {
                writer
                    .join()
                    .unwrap()
                    .unwrap_or_else(|e| panic!("round {round}: {e}"));
            }
            let ended = fs::read_to_string(&target).unwrap();
            assert!(
                ended == "0" || ended == "stopped",
                "round {round}: {ended:?}"
            );
        }
        let left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["exit"], "no temp file is left behind");
        fs::remove_dir_all(&dir).unwrap();
    }
}
