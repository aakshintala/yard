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
//! No job is held to its runner: when the runner restarts, the supervisor
//! finishes the job and writes `exit`, and the runner that starts next
//! collects it (t-2330).
//!
//! However a check ends (its own exit, its timeout or the lease) the
//! supervisor kills the command's group, the rest of its session, and what
//! the check started that left both:
//! - Where its unit delegates a cgroup (`Delegate=yes`), the check starts in a
//!   cgroup of its own and the end kills everything it and the cgroups
//!   made inside it list, and removes them (D-755-1). It is empty-handed
//!   without the delegation, so:
//! - On Linux the supervisor adopts orphans (`PR_SET_CHILD_SUBREAPER`), so
//!   everything the check leaves behind stays a descendant of the supervisor,
//!   and it kills every descendant, whatever it did to its group, session or
//!   environment: the fallback where no cgroup could be made. While the
//!   check runs it reaps each adopted orphan that ends, the check itself
//!   left to its own wait, so none stays a zombie that `kill(pid, 0)` still
//!   finds (t-1196).
//! - On every host the command carries [`CHECK_ID`] set to the job dir in its
//!   environment, and every process of its user whose environment carries
//!   that mark is killed too. A runner that recovers a dead supervisor's check
//!   kills by the mark alone: the tree died with the supervisor.
//!
//! Best effort: macOS hides a platform binary's environment, and a process
//! that began while the check ran, was orphaned to init and shows none is
//! named in the log as one it could not tell from the check's, as is what
//! outlives the kills.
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
//!   with write-then-rename, after the temp dir is gone. An activation whose
//!   temp dir could not be removed keeps its own end: the runner removes it
//!   before it takes the job as ended.
//! - `measure`: for a command, what its build measured as JSON: its peak
//!   memory and run time (repos.md section 6), written before `exit`. The
//!   memory is sampled every second, or every `--sample-every-ms <ms>` when
//!   given (tests shorten it).
//!   A job dir with a `checkout` file (a split check's test job) also
//!   samples the size of the directory it names, and `measure` gives the
//!   largest as `test_disk_mb`, taken once more as the command ends.
//! - `timeout`: with `--job-timeout-ms`, for a model job that ran past its
//!   limit: the note the job's log ends with (see [`super::builtin`]).
//!
//! With `--lease <file>`, as a worker starts it, the supervisor holds the job
//! to the host's lease: the file holds the time, in ms since the epoch, after
//! which nothing may run (`docs/design/worker.md` section 5). It reads the
//! file before it starts the command and every [`LEASE_CHECK`] after, or
//! every `--lease-check-ms <ms>` when given (tests shorten it); once the time
//! is past, or the file is gone, it stops the command and records `exit` as
//! `lost`.
//!
//! With `--then <script>`, for a split check (`super::split`), once the
//! command exits 0 it runs `/bin/sh -c <script>` in the same directory and
//! environment, into the same log and under a timeout of its own: `exit` is
//! the command's when it failed, else the script's, and `measure` covers
//! both.
//!
//! With `--builtin` and no command, it runs a model job in its harness
//! itself, as [`super::builtin`] describes, and applies the job's limit, the
//! lease and the harness's idle windows while it runs. Its `--tmp`, an
//! activation's, is made new and for its user alone before the harness
//! starts; a job whose dir cannot be made does not run (t-1691). When the
//! job ends, times out or is stopped, what it started is ended by this
//! supervisor's session, its adopted tree and the [`CHECK_ID`] mark, as a
//! check's is, but for Fiber's shared hub, so no cgroup and no group kill
//! (t-1757).

use crate::values::redact::RemoverFailed;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::live::{
    CHECK_ID, CheckCgroup, adopt_orphans, kill_descendants, kill_group, kill_marked, process_start,
    reap_orphans,
};

/// Test builds only: when set, the supervisor kills itself with SIGKILL right
/// after it spawns the command.
#[cfg(debug_assertions)]
pub(crate) const DIE_AFTER_SPAWN: &str = "YARD_TEST_DIE_AFTER_SPAWN";

/// The file in the job dir that holds what a command's build measured, a
/// [`super::BuildMeasure`] as JSON.
pub(crate) const MEASURE: &str = "measure";

/// A test job's file naming its test slot's checkout. With it, the
/// supervisor samples the checkout's size and `measure` gives its peak as
/// `test_disk_mb` (ci-throughput.md section 7, measure 7).
pub(crate) const CHECKOUT: &str = "checkout";

/// How often that checkout is walked, unless `--sample-every-ms` says.
const DISK_EVERY: Duration = Duration::from_secs(5);

/// The exit code when another supervisor already holds the job dir.
pub(crate) const LOCKED: i32 = 3;
/// What `lock` holds when a stop took it before any supervisor: no pid.
pub const STOPPED: &str = "stopped";
/// The exit code for bad arguments or a job dir it cannot use.
pub(crate) const BROKEN: i32 = 2;
/// The file a model job's dir holds once it ran past its limit.
pub(crate) const TIMED_OUT: &str = "timeout";
/// How often a supervisor with `--lease` reads the lease.
pub(crate) const LEASE_CHECK: Duration = Duration::from_secs(10);
pub(crate) use crate::values::constants::LOST;

/// Whether the lease in `path` has ended: the time it holds, in ms since
/// the epoch, is past, or the file cannot be read. A worker writes it before
/// any job starts, so a missing file is a lease nobody renewed.
pub(crate) fn lease_past(path: &Path) -> bool {
    lease_past_at(path, std::time::SystemTime::now())
}

fn lease_past_at(path: &Path, now: std::time::SystemTime) -> bool {
    let until = fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse::<u128>().ok());
    let now = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    until.is_none_or(|until| now >= until)
}

/// The note a job stopped at the end of its host's lease ends with.
fn lease_note() -> &'static str {
    "\nyard: the host's lease with yardd ended, so the job was stopped\n"
}

/// What a timed-out model job's last log line begins with.
pub(crate) const TIMEOUT_NOTE_START: &str = "yard: the job ran past its timeout of ";

/// The note a timed-out model job's log ends with.
pub(super) fn timeout_note(limit: Duration, waited: Duration) -> String {
    let secs = limit.as_secs();
    let bound = match waited >= limit && !limit.is_zero() {
        true => format!(", and the extra time reached its limit of {secs} s"),
        false => String::new(),
    };
    format!(
        "{TIMEOUT_NOTE_START}{secs} s and was cancelled; it waited {} s for build slots{bound}\n",
        waited.as_secs()
    )
}

/// Whether `log` ends with the note of a job the supervisor cancelled at its
/// timeout.
pub(crate) fn ends_timed_out(log: &str) -> bool {
    log.trim_end()
        .lines()
        .next_back()
        .is_some_and(|line| line.starts_with(TIMEOUT_NOTE_START))
}

struct Args {
    dir: PathBuf,
    cwd: Option<PathBuf>,
    tmp: Option<PathBuf>,
    /// A check's `test_report`, from `cwd`: removed before the run and
    /// kept in the job dir after it (`test_report.rs`).
    test_report: Option<String>,
    timeout: Option<Duration>,
    job_timeout: Option<Duration>,
    lease: Option<PathBuf>,
    /// How often the lease is read: [`LEASE_CHECK`] unless
    /// `--lease-check-ms` says otherwise.
    lease_check: Duration,
    /// How often a command's memory is sampled: every second unless
    /// `--sample-every-ms` says otherwise (tests shorten it).
    sample_every: Option<Duration>,
    merge_stderr: bool,
    builtin: bool,
    /// The live runner supplies an inventory on stdin, never inherited by jobs.
    output_secrets_stdin: bool,
    /// A builtin job's `ctl` takes a `send` from the supervisor's own user
    /// too: the worker and the jobs are one user on this host.
    own_uid_sends: bool,
    /// A builtin job's supervisor listens here too, for a worker that
    /// cannot enter the job's directory.
    send_socket: Option<PathBuf>,
    /// The one user it takes a `send` from, when given.
    sender_uid: Option<u32>,
    /// A split check's `check_test`, run once the command passes.
    then: Option<OsString>,
    /// With `--then`: a limit on both halves together, besides each
    /// half's `--timeout-ms`.
    total: Option<Duration>,
    command: Vec<OsString>,
}

fn parse(args: &[OsString]) -> Result<Args, String> {
    let mut parsed = Args {
        dir: PathBuf::new(),
        cwd: None,
        tmp: None,
        test_report: None,
        timeout: None,
        job_timeout: None,
        lease: None,
        lease_check: LEASE_CHECK,
        sample_every: None,
        merge_stderr: false,
        builtin: false,
        output_secrets_stdin: false,
        own_uid_sends: false,
        send_socket: None,
        sender_uid: None,
        then: None,
        total: None,
        command: Vec::new(),
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or(format!("{arg:?} needs a value"));
        match arg.to_str() {
            Some("--dir") => parsed.dir = value()?.into(),
            Some("--cwd") => parsed.cwd = Some(value()?.into()),
            Some("--tmp") => parsed.tmp = Some(value()?.into()),
            Some("--test-report") => {
                parsed.test_report = Some(value()?.into_string().map_err(|_| "bad --test-report")?)
            }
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
            Some("--lease-check-ms") => {
                let ms = value()?;
                let ms = ms.to_str().and_then(|ms| ms.parse().ok());
                let ms = ms.filter(|ms| *ms > 0).ok_or("bad --lease-check-ms")?;
                parsed.lease_check = Duration::from_millis(ms);
            }
            Some("--sample-every-ms") => {
                let ms = value()?;
                let ms = ms.to_str().and_then(|ms| ms.parse().ok());
                let ms = ms.filter(|ms| *ms > 0).ok_or("bad --sample-every-ms")?;
                parsed.sample_every = Some(Duration::from_millis(ms));
            }
            Some("--merge-stderr") => parsed.merge_stderr = true,
            Some("--runner") => {
                // A runner from before t-2330 still passes this while a
                // deploy has replaced the program but not yet restarted it.
                value()?;
            }
            Some("--builtin") => parsed.builtin = true,
            Some("--output-secrets-stdin") => parsed.output_secrets_stdin = true,
            Some("--own-uid-sends") => parsed.own_uid_sends = true,
            Some("--send-socket") => parsed.send_socket = Some(value()?.into()),
            Some("--sender-uid") => {
                let uid = value()?;
                let uid = uid.to_str().and_then(|uid| uid.parse().ok());
                parsed.sender_uid = Some(uid.ok_or("bad --sender-uid")?);
            }
            Some("--total-timeout-ms") => {
                let ms = value()?;
                let ms = ms.to_str().and_then(|ms| ms.parse().ok());
                parsed.total = Some(Duration::from_millis(ms.ok_or("bad --total-timeout-ms")?));
            }
            Some("--then") => parsed.then = Some(value()?),
            Some("--") => {
                parsed.command = args.cloned().collect();
                break;
            }
            _ => return Err(format!("unknown argument {arg:?}")),
        }
    }
    if parsed.dir.as_os_str().is_empty()
        || parsed.command.is_empty() != parsed.builtin
        || (parsed.builtin && parsed.then.is_some())
    {
        return Err("usage: yard supervise --dir <job dir> [--cwd <dir>] [--tmp <dir>] [--test-report <path>] [--timeout-ms <ms> [--total-timeout-ms <ms>]] [--job-timeout-ms <ms>] [--lease <file> [--lease-check-ms <ms>]] [--sample-every-ms <ms>] [--merge-stderr] ([--then <script>] -- <command...> | --builtin [--own-uid-sends] [--send-socket <path>] [--sender-uid <uid>])".into());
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
    if args.output_secrets_stdin
        && let Err(error) = super::output::receive_inventory()
    {
        let _ = writeln!(io::stderr(), "yard supervise: {error}");
        return BROKEN;
    }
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
    // A report an earlier run left is never read as this run's: one that
    // cannot be removed is not kept after the run either, so it reads as
    // missing.
    let cwd = args.cwd.clone().unwrap_or_default();
    let cleared = args
        .test_report
        .as_deref()
        .map(|report| (report, super::test_report::clear(&cwd, report)));
    let ran = match args.builtin {
        true => args
            .tmp
            .as_deref()
            .map_or(Ok(()), new_private_dir)
            .and_then(|()| {
                super::builtin::run(
                    &args.dir,
                    args.lease.as_deref().map(|lease| (lease, args.lease_check)),
                    args.job_timeout,
                    args.own_uid_sends,
                    args.send_socket.as_deref(),
                    args.sender_uid,
                )
            }),
        false => run(&args, check),
    };
    let mut ended = ended_of(&args.dir, ran);
    let kept = match cleared {
        Some((report, Ok(()))) => super::test_report::keep(&cwd, report, &args.dir)
            .map_err(|error| format!("could not keep the test report {report}: {error}")),
        Some((report, Err(error))) => Err(format!(
            "could not remove the old test report {report}: {error}"
        )),
        None => Ok(()),
    };
    if let Err(note) = kept {
        let _ = append(&args.dir.join(log), &format!("\nyard: {note}\n"));
    }
    if let Some(tmp) = &args.tmp
        && let Err(error) = match args.builtin {
            true => super::activation_tmp::remove(&args.dir, tmp),
            false => remove_tree(tmp),
        }
    {
        let note = format!("\nyard: could not remove {}: {error}\n", tmp.display());
        let _ = append(&args.dir.join(log), &note);
        // A model job's own end says whether its work counts.
        if !args.builtin {
            ended = "cleanup".to_string();
        }
    }
    if let Err(error) = write_atomic(&args.dir.join("exit"), &ended) {
        let _ = writeln!(io::stderr(), "yard supervise: exit: {error}");
        return BROKEN;
    }
    0
}

/// How the job in `dir` ended, given what running it returned. One that
/// could not build its secret remover leaves [`REMOVER_FAILED`], an empty
/// file that needs no remover, so that reading its result says so: the
/// error's own line cannot be written to the log.
pub(super) fn ended_of(dir: &Path, ran: io::Result<String>) -> String {
    ran.unwrap_or_else(|error| {
        if error
            .get_ref()
            .is_some_and(|inner| inner.is::<RemoverFailed>())
            && let Err(error) = write_atomic(&dir.join(REMOVER_FAILED), "")
        {
            let _ = writeln!(io::stderr(), "yard supervise: remover mark: {error}");
        }
        let _ = append(&dir.join("stderr"), &format!("yard: {error}\n"));
        "exit 127".to_string()
    })
}

/// The file [`ended_of`] leaves in a job dir.
pub(super) const REMOVER_FAILED: &str = "remover-failed";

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

/// Make `dir` new, empty and open to its user alone, whatever was there
/// before. Its parent is made when it is missing.
fn new_private_dir(dir: &Path) -> io::Result<()> {
    let named = |error: io::Error| {
        let message = format!("could not make the temp dir {}: {error}", dir.display());
        io::Error::new(error.kind(), message)
    };
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent).map_err(named)?;
    }
    remove_tree(dir).map_err(named)?;
    // Not recursive: a dir another process made meanwhile is refused.
    fs::DirBuilder::new().mode(0o700).create(dir).map_err(named)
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

fn run(args: &Args, check: bool) -> io::Result<String> {
    run_into(args, check, std::env::var("CARGO_TARGET_DIR").ok())
}

/// [`run`] with the cargo target directory the runner gave it, as text.
fn run_into(args: &Args, check: bool, target_dir: Option<String>) -> io::Result<String> {
    if let Some(tmp) = &args.tmp {
        fs::create_dir_all(tmp)?;
    }
    File::create(args.dir.join("stdout"))?;
    let stdout = OpenOptions::new()
        .append(true)
        .open(args.dir.join("stdout"))?;
    let stderr = match args.merge_stderr {
        true => stdout.try_clone()?,
        false => {
            File::create(args.dir.join("stderr"))?;
            OpenOptions::new()
                .append(true)
                .open(args.dir.join("stderr"))?
        }
    };
    // A check that builds into a cargo target directory first cleans the
    // workspace's crates there when it last built another tree, or at another
    // path (D-1171-1).
    let target = check_target(args, check, target_dir);
    if let (Some(target), Some(cwd)) = (&target, &args.cwd) {
        // This process's environment is the check's: cleared, then what
        // `check_env` names. A toolchain in it is the build's own.
        let toolchain: Vec<(String, String)> = std::env::var("RUSTUP_TOOLCHAIN")
            .map(|name| ("RUSTUP_TOOLCHAIN".to_string(), name))
            .into_iter()
            .collect();
        let prepared = super::build_tree::prepare(cwd, cwd, target, &toolchain)?;
        if let Some(note) = prepared.note() {
            // Through the log's own handle, which the command's output
            // shares, so it is not written over.
            let note = super::output::Redactor::new([])?.text(&note);
            let _ = writeln!(&stdout, "{note}");
        }
    }
    // What the build measured goes in `measure` before `exit` is written
    // (repos.md section 6); a peak only when a sample found the group.
    let began = now(args);
    let overall = args.total.map(|total| began + total);
    let mut peak = None;
    let mut disk = None;
    let mut result = spawn_wait(
        args,
        &args.command,
        &stdout,
        &stderr,
        (&mut peak, &mut disk),
        overall,
    );
    if let (Some(then), Ok("0")) = (&args.then, result.as_deref()) {
        let script = [OsString::from("/bin/sh"), "-c".into(), then.clone()];
        result = spawn_wait(
            args,
            &script,
            &stdout,
            &stderr,
            (&mut peak, &mut disk),
            overall,
        );
    }
    // A timeout or a signal is no exit code: it records nothing.
    let code = match result.as_deref() {
        Ok("0") => Some(0),
        Ok(said) => said
            .strip_prefix("exit ")
            .and_then(|code| code.parse().ok()),
        Err(_) => None,
    };
    if let (Some(target), Some(cwd), Some(code)) = (&target, &args.cwd, code)
        && let Err(error) = super::build_tree::ended(cwd, target, code)
    {
        let note = format!("\nyard: could not record the tree built: {error}\n");
        let _ = append(&args.dir.join("stdout"), &note);
    }
    let measure = super::BuildMeasure {
        peak_mem_mb: peak,
        test_disk_mb: disk,
        run_ms: u32::try_from(began.elapsed().as_millis()).ok(),
        ..Default::default()
    };
    if let Ok(text) = serde_json::to_string(&measure) {
        let _ = write_atomic(&args.dir.join(MEASURE), &text);
    }
    result
}

/// The cargo target directory a check builds into, from the environment the
/// runner gave this supervisor; none for a model job, or for a test job (its
/// dir names the test slot's checkout), which builds nothing.
fn check_target(args: &Args, check: bool, target_dir: Option<String>) -> Option<PathBuf> {
    if !check || args.dir.join(CHECKOUT).exists() {
        return None;
    }
    let env: Vec<(String, String)> = target_dir
        .map(|dir| ("CARGO_TARGET_DIR".to_string(), dir))
        .into_iter()
        .collect();
    super::build_tree::target_of(&env)
}

/// Start `command` with its output on `stdout` and `stderr`, in its own
/// process group, wait for it, sampling its memory into `peak`, and kill
/// whatever it left behind.
fn spawn_wait(
    args: &Args,
    command: &[OsString],
    stdout: &File,
    stderr: &File,
    (peak, disk): (&mut Option<u32>, &mut Option<u32>),
    overall: Option<Instant>,
) -> io::Result<String> {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    let (out_read, out_write) = UnixStream::pair()?;
    let (err_read, err_write) = match args.merge_stderr {
        true => (None, out_write.try_clone()?),
        false => {
            let (read, write) = UnixStream::pair()?;
            (Some(read), write)
        }
    };
    out_read.set_read_timeout(Some(Duration::from_millis(100)))?;
    if let Some(read) = &err_read {
        read.set_read_timeout(Some(Duration::from_millis(100)))?;
    }
    let out_redactor = super::output::Redactor::new([])?;
    let err_redactor = super::output::Redactor::new([])?;
    let out_file = stdout.try_clone()?;
    let err_file = stderr.try_clone()?;
    let mut spawn = Command::new(&command[0]);
    spawn
        .args(&command[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::from(OwnedFd::from(out_write)))
        .stderr(Stdio::from(OwnedFd::from(err_write)))
        // Its own process group, so a timeout kills everything it started.
        .process_group(0)
        // The mark the end of the check finds what it started by, one that
        // left the group and the session included (t-755).
        .env(CHECK_ID, &args.dir);
    if let Some(cwd) = &args.cwd {
        spawn.current_dir(cwd);
    }
    // Whatever the check starts and leaves behind stays in this process's
    // tree, so its end finds it without the environment (t-755).
    if owns_tree(args) {
        adopt_orphans();
    }
    // Where the host lets a cgroup be made, the check starts inside one, and
    // its end kills the cgroup's list (D-755-1).
    let cgroup = CheckCgroup::make(args.dir.as_os_str());
    if let Some(cgroup) = &cgroup {
        cgroup.enter(&mut spawn);
    }
    let mut child = spawn.spawn()?;
    // Drop the parent's writer handles: EOF follows the child tree's cleanup.
    drop(spawn);
    let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let out_finished = std::sync::Arc::clone(&finished);
    let err_finished = std::sync::Arc::clone(&finished);
    let out = thread::spawn(move || out_redactor.save(out_read, out_file, Some(&out_finished)));
    let err = err_read
        .map(|read| thread::spawn(move || err_redactor.save(read, err_file, Some(&err_finished))));
    #[cfg(debug_assertions)]
    if std::env::var_os(DIE_AFTER_SPAWN).is_some() {
        // SAFETY: kill takes plain integers and touches no memory.
        unsafe { kill(std::process::id() as i32, 9) };
    }
    let sampler = match args.sample_every {
        Some(every) => super::peak_mem::Sampler::watch_every(child.id(), every),
        None => super::peak_mem::Sampler::watch(child.id()),
    };
    // A test job (its dir names the test slot's checkout) also has the
    // checkout's size sampled, so the peak of what its tests left there at
    // once counts, not only what is left at the end.
    let checkout = fs::read_to_string(args.dir.join(CHECKOUT))
        .ok()
        .map(|path| PathBuf::from(path.trim()));
    let disk_sampler = checkout.as_ref().map(|path| {
        let every = args.sample_every.unwrap_or(DISK_EVERY);
        super::peak_mem::Sampler::watch_dir_every(path.clone(), every)
    });
    let began = Instant::now();
    let mut notes = Vec::new();
    let result = wait_child(args, &mut child, overall, &mut notes);
    let mb = sampler.stop();
    if let (Some(sampler), Some(path)) = (disk_sampler, &checkout) {
        let last = u32::try_from(super::peak_mem::dir_kb(path).div_ceil(1024)).unwrap_or(u32::MAX);
        let mb = sampler.stop().unwrap_or(0).max(last);
        *disk = Some(disk.map_or(mb, |disk| disk.max(mb)));
    }
    if owns_tree(args) {
        notes.extend(end_all(args, child.id(), began.elapsed(), cgroup.as_ref()));
    }
    finished.store(true, Ordering::Release);
    out.join()
        .map_err(|_| io::Error::other("output secret removal stopped"))??;
    if let Some(err) = err {
        err.join()
            .map_err(|_| io::Error::other("output secret removal stopped"))??;
    }
    append_notes(args, notes)?;
    if let Some(mb) = mb {
        *peak = Some(peak.map_or(mb, |peak| peak.max(mb)));
    }
    result
}

/// Kill everything the command whose group `pgid` leads started, however it
/// ended: its group, the rest of this session, every descendant of this
/// process (Linux: [`adopt_orphans`] put them there, whatever they did to
/// their group, session or environment), and every process of this user
/// marked with the check's [`CHECK_ID`] (the other hosts). What outlives that
/// is named in the log, as are cgroups that could not be removed, and orphans
/// of this user that began meanwhile and whose environment the host hides.
fn end_all(args: &Args, pgid: u32, ran: Duration, cgroup: Option<&CheckCgroup>) -> Vec<String> {
    kill_group(pgid, None);
    let in_cgroup = cgroup
        .map(|cgroup| cgroup.kill(END_WAIT))
        .unwrap_or_default();
    let marked = kill_marked(args.dir.as_os_str(), END_WAIT, Some(ran));
    let tree = kill_descendants(END_WAIT);
    let note = match (marked, tree) {
        (Ok(mut left), Ok(running)) => {
            left.running.extend(running);
            left.running.extend(in_cgroup);
            left.note()
        }
        (Err(error), _) | (_, Err(error)) => Some(format!(
            "could not look for processes the check started: {error}"
        )),
    };
    let kept = cgroup.and_then(CheckCgroup::kept_note);
    note.into_iter()
        .chain(kept)
        .map(|note| format!("\nyard: {note}\n"))
        .collect()
}

/// Supervisor diagnostics follow the buffered child output, including on a
/// timeout or lease loss, so a repair's log tail retains the reason it ended.
fn append_notes(args: &Args, notes: Vec<String>) -> io::Result<()> {
    for note in notes {
        append(&args.dir.join(log_name(args)), &note)?;
    }
    Ok(())
}

/// The file in the job dir the command's own output goes to last.
fn log_name(args: &Args) -> &'static str {
    match args.merge_stderr {
        true => "stdout",
        false => "stderr",
    }
}

/// How long [`end_all`] keeps killing marked processes.
const END_WAIT: Duration = Duration::from_secs(2);

/// When a phase that began at `started` is killed: its own `timeout` after
/// it began, or the combined `overall` deadline when that comes first. The
/// phase's clock starts over for each half of a split check; `overall`
/// does not.
fn phase_deadline(
    started: Instant,
    timeout: Option<Duration>,
    overall: Option<Instant>,
) -> Option<Instant> {
    timeout
        .map(|timeout| started + timeout)
        .into_iter()
        .chain(overall)
        .min()
}

/// How far ahead of the real clock the phase deadlines and the lease are
/// read: nothing, and in a test `skew(dir)`, so a test moves a job's time by
/// hand instead of sleeping.
#[cfg(not(test))]
fn ahead(_: &Args) -> Duration {
    Duration::ZERO
}

#[cfg(test)]
fn ahead(args: &Args) -> Duration {
    tests::skew(&args.dir).unwrap_or_default()
}

fn now(args: &Args) -> Instant {
    Instant::now() + ahead(args)
}

/// Whether the check's end may kill every process in this one's tree
/// ([`end_all`]). A test that drives the clock runs the supervisor inside
/// the test process, whose tree holds other tests' children: it keeps them.
#[cfg(not(test))]
fn owns_tree(_: &Args) -> bool {
    true
}

#[cfg(test)]
fn owns_tree(args: &Args) -> bool {
    tests::skew(&args.dir).is_none()
}

/// Wait for the command `child` to end, applying the timeout and the lease.
fn wait_child(
    args: &Args,
    child: &mut std::process::Child,
    overall: Option<Instant>,
    notes: &mut Vec<String>,
) -> io::Result<String> {
    let started = now(args);
    let deadline = phase_deadline(started, args.timeout, overall);
    let mut lease_read = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(ended(status));
        }
        // An orphan of the check that ended is reaped now, not at the end:
        // a zombie still answers `kill(pid, 0)` (t-1196).
        if owns_tree(args) {
            reap_orphans(child.id());
        }
        if let Some(lease) = &args.lease
            && lease_read.elapsed() >= args.lease_check
        {
            lease_read = Instant::now();
            if lease_past_at(lease, std::time::SystemTime::now() + ahead(args)) {
                kill_group(child.id(), Some(&mut *child));
                notes.push(lease_note().to_string());
                return Ok(LOST.to_string());
            }
        }
        if let Some(deadline) = deadline
            && now(args) >= deadline
        {
            // The limit that ended it: the combined one when it came first.
            let timeout = match (overall, args.total) {
                (Some(overall), Some(total)) if overall <= deadline => total,
                _ => args.timeout.unwrap_or_default(),
            };
            kill_group(child.id(), Some(&mut *child));
            let seconds = timeout.as_secs_f64();
            notes.push(format!("\nyard: the check timed out after {seconds} s\n"));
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

pub(crate) fn append(path: &Path, text: &str) -> io::Result<()> {
    let text = super::output::Redactor::new([])?.text(text);
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// Write `text` to a temp file beside `path`, then rename it over `path`.
/// The temp name carries the pid and a per-call counter, so two threads
/// writing the same `path` at once never share a temp file.
pub(crate) fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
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
pub(crate) mod tests {
    use std::ffi::OsStr;
    use std::sync::{Arc, Barrier};

    use super::*;

    #[test]
    fn ending_notes_follow_long_output_in_both_log_modes() {
        for merge in [true, false] {
            for lost in [false, true] {
                let dir = crate::testing::temp_path("ending-note-tail");
                fs::create_dir_all(&dir).unwrap();
                advance(&dir, Duration::ZERO);
                let lease = dir.join("lease");
                fs::write(&lease, u128::MAX.to_string()).unwrap();
                let script = format!(
                    "{} i=0; while [ $i -lt 250 ]; do echo diagnostic-$i; i=$((i+1)); done; touch {:?}; sleep 30",
                    if merge { "" } else { "exec 1>&2;" },
                    dir.join("ready")
                );
                let mut argv = vec![
                    "--dir",
                    dir.to_str().unwrap(),
                    "--timeout-ms",
                    "60000",
                    "--lease-check-ms",
                    "1",
                ];
                if lost {
                    argv.extend(["--lease", lease.to_str().unwrap()]);
                }
                if merge {
                    argv.push("--merge-stderr");
                }
                argv.extend(["--", "/bin/sh", "-c", &script]);
                let args = parse(&argv.iter().map(OsString::from).collect::<Vec<_>>()).unwrap();
                let ended = thread::scope(|scope| {
                    let running = scope.spawn(|| run_into(&args, true, None).unwrap());
                    wait_for(&dir.join("ready"));
                    if lost {
                        fs::write(&lease, "0").unwrap();
                    } else {
                        advance(&dir, Duration::from_millis(60_001));
                    }
                    running.join().unwrap()
                });
                assert_eq!(ended, if lost { "lost" } else { "timeout" });
                let log =
                    fs::read_to_string(dir.join(if merge { "stdout" } else { "stderr" })).unwrap();
                let note = if lost {
                    "yard: the host's lease with yardd ended, so the job was stopped"
                } else {
                    "yard: the check timed out after 60 s"
                };
                assert!(log.lines().count() > 200, "{log}");
                assert!(log.contains("diagnostic-249"), "{log}");
                assert_eq!(log.trim_end().lines().next_back(), Some(note), "{log}");
                assert!(
                    log.lines().rev().take(200).any(|line| line == note),
                    "repair tail lost ending note: {log}"
                );
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    #[test]
    fn check_output_does_not_save_a_split_token() {
        let dir = crate::testing::temp_path("check-split-token");
        fs::create_dir_all(&dir).unwrap();
        // This supervisor runs inside the test process: never kill its
        // other tests' children as though they belonged to this check.
        advance(&dir, Duration::ZERO);
        let script = "printf 'test example FAILED: ghs_'; printf 'abcdefghijklmnopqrstuvwxyz1234567890\\n'; exit 1";
        let argv = [
            "--dir",
            dir.to_str().unwrap(),
            "--merge-stderr",
            "--",
            "/bin/sh",
            "-c",
            script,
        ];
        let args = parse(&argv.iter().map(OsString::from).collect::<Vec<_>>()).unwrap();
        assert_eq!(run_into(&args, true, None).unwrap(), "exit 1");
        let log = fs::read_to_string(dir.join("stdout")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(log.contains("example FAILED"), "{log}");
        assert!(
            !log.contains("ghs_abcdefghijklmnopqrstuvwxyz1234567890"),
            "saved token in check output: {log}"
        );
    }

    #[test]
    fn concurrent_write_atomic_calls_on_one_target_both_succeed() {
        let dir = crate::testing::temp_path("write-atomic");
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

    /// A cgroup the check's end could not remove is named in its log. The
    /// end kills every descendant of its process, so it runs in a second
    /// copy of this test binary, filtered to this test.
    #[test]
    fn the_end_of_a_check_logs_a_cgroup_it_could_not_remove() {
        const ROOT: &str = "YARD_TEST_END_ALL_ROOT";
        // hermetic: ROOT is set by this test, for its second copy only.
        if let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) {
            let dir = root.join("job");
            let cgroup = CheckCgroup::fake(&root.join("cg"), dir.as_os_str());
            // A file in it, so it cannot be removed.
            for made in fs::read_dir(root.join("cg")).unwrap() {
                fs::write(made.unwrap().path().join("kept"), "").unwrap();
            }
            let argv = [
                "--dir".as_ref(),
                dir.as_os_str(),
                "--merge-stderr".as_ref(),
                "--".as_ref(),
                "true".as_ref(),
            ];
            let args = parse(&argv.map(OsStr::to_os_string)).unwrap();
            // The command's group, ended and reaped, as `spawn_wait` has it.
            let mut child = crate::testing::command("true")
                .process_group(0)
                .spawn()
                .unwrap();
            child.wait().unwrap();
            append_notes(
                &args,
                end_all(&args, child.id(), Duration::ZERO, Some(&cgroup)),
            )
            .unwrap();
            return;
        }
        let root = crate::testing::temp_path("end-all-kept");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("job")).unwrap();
        fs::create_dir_all(root.join("cg")).unwrap();
        fs::write(root.join("job/stdout"), "").unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let name = format!("{module}::the_end_of_a_check_logs_a_cgroup_it_could_not_remove");
        let status = crate::testing::command(std::env::current_exe().unwrap())
            .args([name.as_str(), "--exact"])
            .env(ROOT, &root)
            .status()
            .unwrap();
        let log = fs::read_to_string(root.join("job/stdout")).unwrap();
        let kept = fs::read_dir(root.join("cg")).unwrap().next().unwrap();
        let kept = kept.unwrap().path();
        fs::remove_dir_all(&root).unwrap();
        assert!(status.success(), "{status}");
        assert!(log.contains("could not remove the cgroups"), "{log:?}");
        assert!(log.contains(kept.to_str().unwrap()), "{log:?}");
    }

    static SKEW: std::sync::Mutex<Vec<(PathBuf, Duration)>> = std::sync::Mutex::new(Vec::new());

    /// How far ahead of the real clock the job in `dir` reads its time.
    /// `None` for a job whose clock no test drives.
    pub(super) fn skew(dir: &Path) -> Option<Duration> {
        let skews = SKEW.lock().unwrap();
        skews.iter().find(|(at, _)| at == dir).map(|(_, by)| *by)
    }

    fn advance(dir: &Path, by: Duration) {
        let mut skews = SKEW.lock().unwrap();
        match skews.iter_mut().find(|(at, _)| at == dir) {
            Some((_, now)) => *now += by,
            None => skews.push((dir.to_path_buf(), by)),
        }
    }

    /// A job under a supervisor whose host's lease was last renewed as it
    /// began, for a test that moves the job's clock with its own.
    pub(crate) struct LeasedJob {
        dir: PathBuf,
        running: thread::JoinHandle<String>,
    }

    impl LeasedJob {
        pub(crate) fn start(lease: Duration) -> LeasedJob {
            let dir = crate::testing::temp_path("leased-job");
            fs::create_dir_all(&dir).unwrap();
            advance(&dir, Duration::ZERO);
            let file = dir.join("lease");
            let until = std::time::SystemTime::now() + lease;
            let until = until.duration_since(std::time::UNIX_EPOCH).unwrap();
            fs::write(&file, until.as_millis().to_string()).unwrap();
            let script = gated(&dir, "job");
            let argv = [
                "--dir",
                dir.to_str().unwrap(),
                "--lease",
                file.to_str().unwrap(),
                "--lease-check-ms",
                "1",
                "--",
                "/bin/sh",
                "-c",
                &script,
            ];
            let args = parse(&argv.map(OsString::from)).unwrap();
            let running = thread::spawn(move || run(&args, false).unwrap());
            wait_for(&dir.join("job.started"));
            LeasedJob { dir, running }
        }

        pub(crate) fn advance(&self, by: Duration) {
            advance(&self.dir, by);
        }

        /// How the job ended, once it has. One nothing stops ends by itself
        /// with `0`.
        pub(crate) fn end(self) -> String {
            let result = self.running.join().unwrap();
            fs::remove_dir_all(&self.dir).unwrap();
            result
        }
    }

    fn wait_for(path: &Path) {
        for _ in 0..1500 {
            if path.exists() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("{} never appeared", path.display());
    }

    /// A shell script that marks `name`.started, then waits for `name`.go.
    /// It gives up after 30 s, so a supervisor that never kills it fails the
    /// test instead of hanging it.
    fn gated(dir: &Path, name: &str) -> String {
        let (started, go) = (
            dir.join(format!("{name}.started")),
            dir.join(format!("{name}.go")),
        );
        format!(
            "touch '{}'; i=0; while [ ! -e '{}' ] && [ $i -lt 1500 ]; do sleep 0.02; i=$((i+1)); done",
            started.display(),
            go.display()
        )
    }

    /// Run a split check whose halves each wait to be let go, move its
    /// clock by `steps` (one step per half, taken once that half has
    /// started) and let each half go after its step; the test half is left
    /// waiting unless `release_test`. Returns the result and
    /// the log.
    fn run_split(
        tag: &str,
        limits: &[&str],
        steps: [u64; 2],
        release_test: bool,
    ) -> (String, String) {
        let dir = crate::testing::temp_path(tag);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        advance(&dir, Duration::ZERO);
        let mut argv = vec!["--dir", dir.to_str().unwrap()];
        argv.extend_from_slice(limits);
        let (build, test) = (gated(&dir, "build"), gated(&dir, "test"));
        argv.extend([
            "--merge-stderr",
            "--then",
            &test,
            "--",
            "/bin/sh",
            "-c",
            &build,
        ]);
        let args = parse(&argv.iter().map(OsString::from).collect::<Vec<_>>()).unwrap();
        let result = thread::scope(|scope| {
            let running = scope.spawn(|| run(&args, false).unwrap());
            for (name, step) in ["build", "test"].into_iter().zip(steps) {
                wait_for(&dir.join(format!("{name}.started")));
                advance(&dir, Duration::from_millis(step));
                if name == "build" || release_test {
                    fs::write(dir.join(format!("{name}.go")), "").unwrap();
                }
            }
            running.join().unwrap()
        });
        let log = fs::read_to_string(dir.join("stdout")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        (result, log)
    }

    /// Two halves that each fit the limit, though together they do not, both
    /// pass: the second half's clock starts when it does. Reusing the
    /// build's deadline for the test kills it at 3 s of a 2 s limit.
    #[test]
    fn each_half_of_a_split_check_has_its_own_timeout() {
        let (result, log) = run_split("phase-reset", &["--timeout-ms", "2000"], [1500, 1500], true);
        assert_eq!(result, "0", "{log}");
    }

    /// Run a split check on the real clock: the build and test commands are
    /// given as shell text. Returns the result, the log, how long it took and
    /// the directory (removed by the caller). The clock is registered, so
    /// the run leaves other tests' processes alone.
    fn run_timed(
        tag: &str,
        limits: &[&str],
        build: &str,
        test: &str,
    ) -> (String, String, Duration, PathBuf) {
        let dir = crate::testing::temp_path(tag);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        advance(&dir, Duration::ZERO);
        let mut argv = vec!["--dir", dir.to_str().unwrap()];
        argv.extend_from_slice(limits);
        argv.extend([
            "--merge-stderr",
            "--then",
            test,
            "--",
            "/bin/sh",
            "-c",
            build,
        ]);
        let args = parse(&argv.iter().map(OsString::from).collect::<Vec<_>>()).unwrap();
        let began = Instant::now();
        let result = run(&args, false).unwrap();
        let took = began.elapsed();
        let log = fs::read_to_string(dir.join("stdout")).unwrap();
        (result, log, took, dir)
    }

    /// A check in a git worktree at `cwd` running `script` into the target
    /// directory `target`: its result.
    fn check_in(dir: &Path, cwd: &Path, target: &Path, script: &str) -> String {
        fs::create_dir_all(dir).unwrap();
        advance(dir, Duration::ZERO);
        let argv: Vec<OsString> = [
            "--dir",
            dir.to_str().unwrap(),
            "--cwd",
            cwd.to_str().unwrap(),
            "--merge-stderr",
            "--",
            "/bin/sh",
            "-c",
            script,
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let args = parse(&argv).unwrap();
        run_into(&args, true, Some(target.display().to_string())).unwrap()
    }

    /// A check records the tree it began with after a pass, and after an
    /// ordinary failure that left the files as they were (D-1171-1, t-3506).
    #[test]
    fn failed_check_keeps_same_tree_warm() {
        let root = crate::testing::TempDir::new("supervise", "failed-tree-warm");
        let (tree, target) = (root.join("tree"), root.join("target"));
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join("f.txt"), "a\n").unwrap();
        assert!(
            crate::testing::command(crate::testing::git())
                .args(["init", "-q"])
                .current_dir(&tree)
                .status()
                .unwrap()
                .success()
        );
        let record = target.join(super::super::build_tree::RECORD);
        let check = |name: &str, script: &str| check_in(&root.join(name), &tree, &target, script);
        assert_eq!(check("pass", "true"), "0");
        let first = fs::read_to_string(&record).unwrap();
        assert_eq!(check("fail", "exit 3"), "exit 3");
        assert_eq!(
            fs::read_to_string(&record).unwrap(),
            first,
            "an ordinary failed command should leave the same tree reusable"
        );
        // A signal, its own or a child's as a shell reports it, records none.
        assert_eq!(check("killed", "kill -9 $$"), "signal");
        assert!(!record.exists(), "a killed command leaves no record");
        assert_eq!(check("child-killed", "exit 137"), "exit 137");
        assert!(!record.exists(), "a killed child leaves no record");
        // A status above the signals' is the command's own.
        for (name, script) in [("own-128", "exit 128"), ("own-200", "exit 200")] {
            assert_eq!(check(name, script), script);
            assert_eq!(fs::read_to_string(&record).unwrap(), first, "{script}");
        }
        // A passing command that edits the sources still records the tree it
        // began with (D-1171-2); a failing one records none.
        assert_eq!(check("edits", "echo c >> f.txt"), "0");
        assert!(record.exists());
        assert_eq!(check("fail-edits", "echo d >> f.txt; exit 3"), "exit 3");
        assert!(!record.exists(), "edited while failing: no record");
    }

    /// Two checkouts whose one workspace crate differs, the second's source
    /// older than the first's build, checked in turn into one target
    /// directory through `run_into`: each links its own source.
    #[test]
    fn two_checks_in_turn_in_one_target_directory_each_link_their_own_source() {
        use super::super::build_tree::tests as trees;
        let root = crate::testing::TempDir::new("supervise", "cross-tree");
        let (one, two, target) = (root.join("one"), root.join("two"), root.join("target"));
        trees::tree(&one, "A", None);
        trees::tree(&two, "B", None);
        trees::age(&two.join("src/main.rs"));
        let check = |name: &str, lane: &Path| {
            let said = root.join(format!("said-{name}"));
            let script = format!(
                "RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= CARGO_TARGET_DIR='{}' cargo run -q --offline > '{}'",
                target.display(),
                said.display()
            );
            assert_eq!(check_in(&root.join(name), lane, &target, &script), "0");
            fs::read_to_string(said).unwrap().trim().to_string()
        };
        assert_eq!(check("a", &one), "A");
        assert_eq!(check("b", &two), "B", "linked the other tree's crate");
        trees::age(&one.join("src/main.rs"));
        assert_eq!(check("c", &one), "A", "linked the other tree's crate");
    }

    /// t-1381: a `RUSTUP_TOOLCHAIN` in a check's environment is the one its
    /// build runs, so the clean before it keeps it over the checkout's pin,
    /// which here names a toolchain no host has. `cargo test` under rustup
    /// sets the variable; without it there is nothing to keep.
    #[test]
    fn a_checks_clean_keeps_the_toolchain_its_environment_sets() {
        use super::super::build_tree::tests as trees;
        if crate::testing::opt_in("RUSTUP_TOOLCHAIN").is_none() {
            eprintln!("skipped: no RUSTUP_TOOLCHAIN is set, so there is none to keep");
            return;
        }
        let root = crate::testing::TempDir::new("supervise", "clean-toolchain");
        let (tree, target) = (root.join("tree"), root.join("target"));
        trees::tree(&tree, "A", None);
        fs::write(
            tree.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"yard-no-such-toolchain\"\n",
        )
        .unwrap();
        fs::create_dir_all(target.join("debug")).unwrap();
        assert_eq!(check_in(&root.join("check"), &tree, &target, "true"), "0");
        let log = fs::read_to_string(root.join("check/stdout")).unwrap();
        assert!(log.contains("cleaned 1 workspace crate(s)"), "{log}");
    }

    /// A job dir naming a checkout gets that checkout's peak size in its
    /// `measure`, not its size at the end: the command fills 5 MB there,
    /// holds it until the sampler has read the checkout twice since it was
    /// filled (the first read may have begun before) and removes it before it
    /// exits.
    #[test]
    fn a_test_jobs_measure_gives_its_checkouts_peak_size() {
        let dir = crate::testing::temp_path("disk-peak");
        let _ = fs::remove_dir_all(&dir);
        let checkout = dir.join("test-1");
        fs::create_dir_all(&checkout).unwrap();
        fs::write(dir.join(CHECKOUT), checkout.to_str().unwrap()).unwrap();
        advance(&dir, Duration::ZERO);
        let script = format!(
            "dd if=/dev/zero of='{0}/scratch' bs=1048576 count=5 2>/dev/null; \
             touch '{1}/filled'; while [ ! -e '{1}/seen' ]; do sleep 0.01; done; rm '{0}/scratch'",
            checkout.display(),
            dir.display()
        );
        let argv = [
            "--dir",
            dir.to_str().unwrap(),
            "--sample-every-ms",
            "50",
            "--",
            "/bin/sh",
            "-c",
            &script,
        ];
        let args = parse(&argv.iter().map(OsString::from).collect::<Vec<_>>()).unwrap();
        let watcher = {
            let (dir, checkout) = (dir.clone(), checkout.clone());
            std::thread::spawn(move || {
                let reads = || super::super::peak_mem::probed::reads(&checkout);
                while !dir.join("filled").exists() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let filled = reads();
                while reads() < filled + 2 {
                    std::thread::sleep(Duration::from_millis(5));
                }
                fs::write(dir.join("seen"), "").unwrap();
            })
        };
        assert_eq!(run(&args, false).unwrap(), "0");
        watcher.join().unwrap();
        assert_eq!(super::super::peak_mem::dir_kb(&checkout), 0);
        let measure: super::super::BuildMeasure =
            serde_json::from_str(&fs::read_to_string(dir.join(MEASURE)).unwrap()).unwrap();
        assert_eq!(measure.test_disk_mb, Some(5));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// `--total-timeout-ms` runs across the boundary: the build takes 0.9 s of
    /// 1.5 s, the test starts (it writes a marker) and is killed at 1.5 s in
    /// all. A total that started over for the test would end it at 2.4 s,
    /// past the 2.25 s bound.
    #[test]
    fn the_total_limit_of_a_split_check_runs_across_both_halves() {
        let limits = ["--timeout-ms", "600000", "--total-timeout-ms", "1500"];
        let marker = crate::testing::temp_path("total-marker");
        let test = format!("touch '{}'; sleep 30", marker.display());
        let (result, log, took, dir) = run_timed("total-limit", &limits, "sleep 0.9", &test);
        let started = marker.exists();
        let _ = fs::remove_file(&marker);
        fs::remove_dir_all(&dir).unwrap();
        assert!(started, "the test half never started: {log}");
        assert_eq!(result, "timeout", "{log}");
        assert!(log.contains("timed out"), "{log}");
        assert!(took < Duration::from_millis(2250), "ran {took:?}: {log}");
    }

    /// Each half sleeps 2 s under a 3 s limit of its own; together they
    /// run 4 s. Reusing the build's deadline for the test would kill it.
    #[test]
    fn a_split_check_whose_halves_each_fit_but_together_do_not_passes() {
        let limits = ["--timeout-ms", "3000"];
        let (result, log, _, dir) = run_timed("phase-sleeps", &limits, "sleep 2", "sleep 2");
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result, "0", "{log}");
    }

    /// Each half's deadline counts from its own start, and the combined one
    /// caps both; no clock is read, the instants are given.
    #[test]
    fn a_phases_deadline_starts_over_and_the_combined_one_caps_it() {
        let zero = Instant::now();
        let at = |ms| zero + Duration::from_millis(ms);
        let limit = Some(Duration::from_secs(2));
        // The test half starts 1.2 s in: it has until 3.2 s, not 2 s.
        assert_eq!(phase_deadline(at(0), limit, None), Some(at(2000)));
        assert_eq!(phase_deadline(at(1200), limit, None), Some(at(3200)));
        // A combined deadline at 2.5 s caps the second half.
        assert_eq!(
            phase_deadline(at(1200), limit, Some(at(2500))),
            Some(at(2500))
        );
        assert_eq!(phase_deadline(at(0), limit, Some(at(2500))), Some(at(2000)));
        assert_eq!(phase_deadline(at(0), None, None), None);
    }
}
