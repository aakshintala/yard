//! `yard slot run -- <command>` (repos.md section 3): take a build slot of
//! the caller's host with the lane's token, run the command with the repo's
//! `check_env` filled for the slot, and free the slot.
//!
//! The command runs under a guard: a `yard slot-guard` in a session of its
//! own, so a kill of the caller's process group does not reach it. The guard
//! claims the slot first, then makes the slot's directory (which may remove
//! one over its cap, a long walk), so the hold is the guard's the whole time
//! the directory is touched. It runs the command in a process group of its
//! own, with the caller's stdin, and reads [`LIVENESS_FD`], a pipe from `yard
//! slot run`: end of file means the caller died. At that, or at the timeout,
//! the guard kills the command's group, waits until no process of it is left,
//! and only then frees the slot. On a normal exit it does the same for
//! anything the command left running.
//!
//! The wait before the command starts is capped (D-646-1): past
//! `--max-wait`, else `CARGO_SLOT_MAX_WAIT`, else [`MAX_WAIT_SECS`], it gives
//! up its place, says to run it again and exits [`EXIT_NO_SLOT`], so a
//! harness's tool timeout never kills a build that only waited. A yardd that
//! gives no answer to the take or the claim, as when it restarts, is asked
//! again until the cap; a transient SQLite lock is retried too, while other
//! errors yardd answers end the run. A slot claimed within the cap keeps it
//! while its directory is made ready, for up to [`PREPARE_GRACE_SECS`] past
//! the cap (t-2282).

use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::{BuildCommand, CliError, Command, Output, SlotCommand};
use crate::ports::job_runner::build_tree;
use crate::ports::job_runner::live::SLOT_RUN_DROPPED_ENV;
use crate::ports::job_runner::peak_mem::Sampler;
use crate::ports::job_runner::slot_waits::{self, Wait};
use crate::ports::job_runner::slots::{
    self, SlotPaths, fill_check_env, mark_group, mark_guard, mark_guard_copying, unmark_group,
    unmark_guard,
};
use crate::service::gate::CPU_HELD;

/// The exit code when the command was killed at the timeout, as
/// `timeout(1)` gives.
pub(crate) const EXIT_TIMEOUT: i32 = 124;
/// The exit code when the caller died and the command was killed.
pub(crate) const EXIT_CALLER_GONE: i32 = 137;
/// The exit code when no slot came within the cap: `EX_TEMPFAIL`, run it
/// again.
pub(crate) const EXIT_NO_SLOT: i32 = 75;
/// The cap on the wait before the command starts when the caller sets none:
/// under a harness's ~600 s tool timeout, with room for the command's start.
pub(crate) const MAX_WAIT_SECS: u64 = 540;
/// How far past the wait's cap the making of a claimed slot's directory may
/// end: with [`MAX_WAIT_SECS`], still under a harness's ~600 s tool timeout.
pub(crate) const PREPARE_GRACE_SECS: u64 = 45;
/// Why [`out_of_time`] ends a run whose slot's directory took too long.
const NOT_READY: &str = "the slot's directory was not ready in time";
/// The slot-wait cause recorded for such a run.
const PREPARE_CAUSE: &str = "prepare";
/// The descriptor the guard reads to see the caller die: the read end of a
/// pipe whose write end only `yard slot run` holds.
const LIVENESS_FD: i32 = 3;

/// The private copy a macOS caller gives its guard. Both can remove it:
/// the guard does so after starting any freer, even if its caller has died.
#[cfg(any(target_os = "macos", test))]
struct StagedExecutable(PathBuf);

#[cfg(any(target_os = "macos", test))]
impl StagedExecutable {
    fn copy(source: &Path) -> std::io::Result<Self> {
        use std::os::unix::ffi::OsStringExt;
        use std::os::unix::fs::OpenOptionsExt;
        let mut template = std::env::temp_dir()
            .join("yard-slot-XXXXXX")
            .into_os_string()
            .into_vec();
        template.push(0);
        // SAFETY: mkdtemp receives a writable, NUL-terminated template.
        if unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) }.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        template.pop();
        let dir = PathBuf::from(std::ffi::OsString::from_vec(template));
        let staged = Self(dir.join("yard"));
        let mut input = std::fs::File::open(source)?;
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&staged.0)?;
        std::io::copy(&mut input, &mut output)?;
        drop(output);
        Ok(staged)
    }

    #[cfg(target_os = "macos")]
    fn adopt(path: std::ffi::OsString) -> Self {
        Self(path.into())
    }

    fn path(&self) -> PathBuf {
        self.0.clone()
    }
}

#[cfg(any(target_os = "macos", test))]
impl Drop for StagedExecutable {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        if let Some(dir) = self.0.parent() {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

#[cfg(target_os = "macos")]
const STAGED_EXECUTABLE_ENV: &str = "YARD_SLOT_STAGED_EXECUTABLE";

/// The line `yard slot run` ends with when no slot came within `secs`,
/// naming what it was still waiting on.
pub(crate) fn no_slot_line(secs: u64, why: &str) -> String {
    format!(
        "yard: no build slot within {secs} s; the machine is fine, run the same command again \
         (still waiting: {why})"
    )
}

/// `yard slot run`: take a slot through `ask`, waiting while every slot is
/// held, then run `command` under a guard and answer with its exit code.
/// Past `max_wait` seconds before the command starts (0: no cap) it asks for
/// no slot again, says so and answers [`EXIT_NO_SLOT`].
pub(crate) fn run(
    job: &str,
    command: &[String],
    max_wait: u64,
    config: Option<&Path>,
    ask: &mut dyn FnMut(Command, String, Option<Duration>) -> Result<Output, CliError>,
) -> Result<Output, CliError> {
    let config_os = config
        .map(Path::as_os_str)
        .unwrap_or_default()
        .to_os_string();
    // Time before the command starts is left out of the job's timeout.
    let waiting = Wait::start(slot_waits_dir().as_deref());
    run_with(
        job,
        command,
        max_wait,
        config,
        ask,
        &Instant::now,
        &|key, exe| free_slot(key, &config_os, None, exe),
        waiting,
    )
}

/// How long past the cap a take may go unanswered before `yard slot run`
/// stops waiting on yardd for it.
const ANSWER_GRACE: Duration = Duration::from_millis(300);

/// How long `yard slot run` waits before it takes again from a yardd that
/// gave no answer.
const UNREACHABLE_PAUSE: Duration = Duration::from_secs(2);

fn store_locked(error: &CliError) -> bool {
    matches!(error, CliError::Service(_) | CliError::Store(_))
        && error.to_string().contains("sqlite: database is locked")
}

/// Where the calling job records its slot waits.
fn slot_waits_dir() -> Option<PathBuf> {
    std::env::var_os(slot_waits::ENV).map(PathBuf::from)
}

/// [`run`] with the clock it reads the cap by, and the record of its wait,
/// over when the guard is started or the run gives up.
#[allow(clippy::too_many_arguments)]
fn run_with(
    job: &str,
    command: &[String],
    max_wait: u64,
    config: Option<&Path>,
    ask: &mut dyn FnMut(Command, String, Option<Duration>) -> Result<Output, CliError>,
    now: &dyn Fn() -> Instant,
    give_back: &dyn Fn(&str, &Path),
    waiting: Option<Wait>,
) -> Result<Output, CliError> {
    // Stage before waiting: macOS cannot exec an open unlinked binary.
    #[cfg(target_os = "macos")]
    let staged = StagedExecutable::copy(&std::env::current_exe().map_err(CliError::Exe)?)
        .map_err(CliError::Exe)?;
    #[cfg(target_os = "macos")]
    let exe = staged.path();
    #[cfg(target_os = "linux")]
    let exe = PathBuf::from("/proc/self/exe");
    // A cap too long for the clock to add is no cap.
    let deadline = (max_wait > 0)
        .then(|| now().checked_add(Duration::from_secs(max_wait)))
        .flatten();
    let left = || deadline.map(|deadline| deadline.saturating_duration_since(now()));
    let no_slot = |held: &str| Output {
        value: serde_json::json!({ "held": held, "code": EXIT_NO_SLOT }),
        text: String::new(),
        code: EXIT_NO_SLOT as u8,
        raw: false,
        notes: Vec::new(),
    };
    let free = |key: &str,
                ask: &mut dyn FnMut(
        Command,
        String,
        Option<Duration>,
    ) -> Result<Output, CliError>| {
        let command = Command::Build(BuildCommand::Slot {
            command: SlotCommand::Free {
                key: key.to_string(),
                peak_mem_mb: None,
            },
        });
        ask(command, String::new(), None).map(|_| ())
    };
    let record_wait = |cause: &str,
                       ask: &mut dyn FnMut(
        Command,
        String,
        Option<Duration>,
    ) -> Result<Output, CliError>| {
        let record = Command::Build(BuildCommand::Slot {
            command: SlotCommand::Waited {
                job: job.to_string(),
                cause: cause.to_string(),
            },
        });
        match ask(record, String::new(), Some(ANSWER_GRACE)) {
            Err(error) => eprintln!("yard: could not record slot wait: {error}"),
            Ok(answer) if answer.code != 0 => {
                eprintln!("yard: could not record slot wait: {}", answer.text)
            }
            Ok(_) => {}
        }
    };
    // Every take of this run names it, so it keeps one place in the order.
    let run = format!(
        "{}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis()),
        std::process::id()
    );
    let mut said = None;
    let mut last_held = None;
    let mut taken = loop {
        // Each take waits no longer than what is left of the cap, at least a
        // millisecond: one ask always goes.
        let wait_ms = left().map(|left| u64::try_from(left.as_millis()).unwrap_or(u64::MAX).max(1));
        let take = Command::Build(BuildCommand::Slot {
            command: SlotCommand::Take {
                job: job.to_string(),
                wait_ms,
                run: Some(run.clone()),
            },
        });
        // The ask itself is bounded: yardd that accepts it and never answers
        // does not hold the caller past the cap. A slot yardd gave meanwhile
        // is never claimed, and goes back at its claim deadline.
        let within = left().map(|left| left + ANSWER_GRACE);
        let answer = match ask(take, String::new(), within) {
            Ok(output) => output.value,
            Err(CliError::Unreachable(_) | CliError::TimedOut(_))
                if left() == Some(Duration::ZERO) =>
            {
                let why = "yardd did not answer in time";
                eprintln!("{}", no_slot_line(max_wait, why));
                return Ok(no_slot("yardd"));
            }
            // No answer of yardd's, as when it restarts: taken again. A slot
            // granted in an answer that was lost is never claimed, and goes
            // back at its claim deadline.
            Err(CliError::Unreachable(why)) => {
                if said.as_ref() != Some(&why) {
                    eprintln!("yard: waiting for yardd to answer: {why}");
                    said = Some(why);
                }
                // Never past the cap: the next ask is the one that ends it.
                std::thread::sleep(
                    left().map_or(UNREACHABLE_PAUSE, |left| UNREACHABLE_PAUSE.min(left)),
                );
                continue;
            }
            Err(ref error) if store_locked(error) && left() == Some(Duration::ZERO) => {
                eprintln!("{}", no_slot_line(max_wait, "yardd's store is locked"));
                return Ok(no_slot("yardd"));
            }
            Err(error) if store_locked(&error) => {
                let why = error.to_string();
                if said.as_ref() != Some(&why) {
                    eprintln!("yard: waiting for yardd's store: {why}");
                    said = Some(why);
                }
                std::thread::sleep(
                    left().map_or(UNREACHABLE_PAUSE, |left| UNREACHABLE_PAUSE.min(left)),
                );
                continue;
            }
            Err(error) => return Err(error),
        };
        match answer["held"].as_str() {
            None => {
                // A slot that came after the cap is given back, not run.
                if left() == Some(Duration::ZERO) {
                    // Given back with retries, and a freer of its own if yardd
                    // stays out of reach: the run still ends with 75.
                    if let Some(key) = answer["key"].as_str() {
                        give_back(key, &exe);
                    }
                    let why = "a slot came after the cap";
                    eprintln!("{}", no_slot_line(max_wait, why));
                    // A grant in the answer grace was never claimed. Keep
                    // the actual preceding cause, not a synthetic `slots`.
                    if let Some(held) = last_held.as_deref() {
                        record_wait(held, ask);
                    }
                    return Ok(no_slot(last_held.as_deref().unwrap_or("slots")));
                }
                break answer;
            }
            Some(held) => {
                last_held = Some(held.to_string());
                let why = answer["why"].as_str().unwrap_or_default().to_string();
                if left() == Some(Duration::ZERO) {
                    eprintln!("{}", no_slot_line(max_wait, &why));
                    record_wait(held, ask);
                    return Ok(no_slot(held));
                }
                if said.as_ref() != Some(&why) {
                    eprintln!("yard: waiting for a build slot: {why}");
                    said = Some(why);
                }
            }
        }
    };
    // The guard's claim, which the host's CPU pressure may hold, counts
    // against the same cap: it reads the deadline as wall-clock time.
    if let Some(left) = left() {
        let until = SystemTime::now()
            .checked_add(left)
            .unwrap_or(SystemTime::now());
        let until_ms = until
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        taken["max_wait"] = serde_json::json!({
            "secs": max_wait,
            "until_ms": until_ms,
            "prepare_until_ms": until_ms.saturating_add(PREPARE_GRACE_SECS * 1_000),
        });
    }
    let field = |name: &str| {
        taken[name]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| CliError::Service(format!("yardd's slot answer holds no {name}")))
    };
    let key = field("key")?;
    let timeout = taken["timeout_secs"].as_u64().unwrap_or(0);
    // The caller's end of the liveness pipe closes when this process ends.
    let (alive, caller) = match std::io::pipe() {
        Ok(ends) => ends,
        Err(error) => {
            free(&key, ask)?;
            return Err(CliError::Usage(format!("making the guard's pipe: {error}")));
        }
    };
    let alive = alive.as_raw_fd();
    let mut guard = Process::new(&exe);
    guard
        .arg("slot-guard")
        .arg(&key)
        .arg(timeout.to_string())
        .arg(config.map_or_else(PathBuf::new, Path::to_path_buf))
        .arg(taken.to_string())
        .args(command)
        .stdin(Stdio::inherit())
        .env_remove(slot_waits::HANDED);
    // The guard takes the wait over open: it has no gap while it starts.
    let handed = waiting
        .as_ref()
        .is_some_and(|wait| match wait.hand_over(&mut guard) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("yard: could not hand the slot wait to the guard: {error}");
                false
            }
        });
    guard.env_remove("YARD_SLOT_EXECUTABLE_FD");
    #[cfg(target_os = "macos")]
    guard.env(STAGED_EXECUTABLE_ENV, &exe);
    // SAFETY: setsid, dup2 and fcntl take plain integers and are
    // async-signal-safe.
    unsafe {
        guard.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            let moved = match alive == LIVENESS_FD {
                // Already there: only keep it across the exec.
                true => libc::fcntl(alive, libc::F_SETFD, 0),
                false => libc::dup2(alive, LIVENESS_FD),
            };
            match moved {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            }
        });
    }
    let mut guard = match guard.spawn() {
        Ok(guard) => guard,
        Err(error) => {
            free(&key, ask)?;
            return Err(CliError::Usage(format!(
                "starting the slot's guard: {error}"
            )));
        }
    };
    match waiting {
        Some(wait) if handed => wait.handed(),
        ended => drop(ended),
    }
    // Held open until this process ends: the guard reads its end of file as
    // the caller gone.
    let _caller = caller;
    let status = guard
        .wait()
        .map_err(|error| CliError::Usage(format!("waiting for the slot's guard: {error}")))?;
    let code = status.code().unwrap_or(1);
    Ok(Output {
        value: serde_json::json!({ "slot": taken["slot"], "code": code }),
        text: String::new(),
        code: u8::try_from(code).unwrap_or(1),
        raw: false,
        notes: Vec::new(),
    })
}

/// What [`slot_env`] made: the command's environment, its copy of the
/// worktree under `slot_copy`, and the slot's paths, whose directory is the
/// one the build runs in (a set-aside gave it a new name).
type SlotEnv = (Vec<String>, Option<SlotCopy>, Option<SlotPaths>);

/// The `check_env` entries for the slot yardd answered with: filled for
/// it under `job_build_dir = "slot"`, after making `{cache}` and
/// `{slot_dir}` in the lane's host; under `worktree`, the entries with no
/// placeholder; under `slot_copy`, filled, with the slot's copy made ready.
/// Run by the guard once it holds the slot.
fn slot_env(taken: &Value, top: &Path) -> Result<SlotEnv, CliError> {
    let entries: Vec<String> = taken["check_env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.as_str().map(str::to_string))
        .collect();
    if taken["job_build_dir"].as_str() == Some("worktree") {
        return Ok((fill_check_env(&entries, None), None, None));
    }
    let repo = taken["repo"].as_str().unwrap_or_default();
    let slot = taken["slot"]
        .as_u64()
        .and_then(|slot| u32::try_from(slot).ok())
        .ok_or_else(|| CliError::Service("yardd's slot answer holds no slot".to_string()))?;
    let worktrees = worktrees_root_of(top, repo)?;
    let mut paths = SlotPaths::new(&worktrees, Path::new(repo), slot);
    paths
        .make(taken["cache_max_gb"].as_u64())
        .map_err(|error| CliError::Usage(format!("making the slot's directory: {error}")))?;
    let mut env = fill_check_env(&entries, Some(&paths));
    if taken["job_build_dir"].as_str() != Some("slot_copy") {
        prepare_tree(top, top, &env)?;
        return Ok((env, None, Some(paths)));
    }
    let copy_back = taken["copy_back"].as_bool().unwrap_or(true);
    let copy = SlotCopy::prepare(top, &paths.slot_dir, copy_back)
        .map_err(|error| CliError::Usage(format!("making the slot's copy: {error}")))?;
    env.push(copy::NO_GIT_LOCKS.to_string());
    prepare_tree(top, &copy.dir_for(top), &env)?;
    Ok((env, Some(copy), Some(paths)))
}

/// Before the command, when `env` names a cargo target directory in the
/// slot's: clean the workspace's crates there if it last built another tree
/// than the worktree `top` holds, or at another path than `build_dir` (repos.md section 3, D-1171-1). `build_dir`
/// is where the command builds: the worktree, or the slot's copy of it.
fn prepare_tree(top: &Path, build_dir: &Path, env: &[String]) -> Result<(), CliError> {
    let Some(target) = build_tree::target_of(&build_tree::pairs(env)) else {
        return Ok(());
    };
    let prepared =
        build_tree::prepare(top, build_dir, &target, &build_tree::pairs(env)).map_err(|error| {
            CliError::Usage(format!(
                "checking the tree the slot's build directory last built: {error}"
            ))
        })?;
    if let Some(note) = prepared.note() {
        eprintln!("{note}");
    }
    Ok(())
}

/// The cargo target directory `env` names in the slot's, with where the
/// command builds (the slot's copy of `top`, or `top`): what [`record_built`]
/// records the tree of after a build that passed.
fn tree_to_record(
    env: &[String],
    copy: Option<&SlotCopy>,
    top: &Path,
) -> Option<(PathBuf, PathBuf)> {
    let target = build_tree::target_of(&build_tree::pairs(env))?;
    let build_dir = copy.map_or_else(|| top.to_path_buf(), |copy| copy.dir_for(top));
    Some((target, build_dir))
}

/// After a command that passed: record the tree it built (D-1171-1).
fn record_built(to_record: Option<&(PathBuf, PathBuf)>) {
    if let Some((target, build_dir)) = to_record
        && let Err(error) = build_tree::built(build_dir, target)
    {
        eprintln!("yard slot-guard: recording the tree built: {error}");
    }
}

/// How long the guard waits for the slot's lock to copy back: the slot's
/// next build holds it only while it makes the directory.
const COPY_LOCK_WAIT: Duration = Duration::from_secs(60);

/// Enter the guard's copy back: take the slot's lock, which keeps its next
/// build out until the copy is done (its expiry does not wait: at the hold's
/// deadline the guard is stopped and the job ends failed), and check the slot's group
/// file still names this command. It does not when yardd expired the hold and
/// set the directory aside or a later build took the slot: the guard's copy
/// then points at a directory that is not its build's (repos.md section 3).
fn enter_copy_back(
    paths: &SlotPaths,
    group: Option<u32>,
    job: &str,
) -> Result<slots::SlotLock, String> {
    enter_copy_back_naming(paths, group, job, |lock| {
        lock.note_holder(&paths.cache, paths.slot)
    })
}

/// [`enter_copy_back`], with `name` as the way the guard names itself.
fn enter_copy_back_naming(
    paths: &SlotPaths,
    group: Option<u32>,
    job: &str,
    name: impl FnOnce(&mut slots::SlotLock) -> std::io::Result<()>,
) -> Result<slots::SlotLock, String> {
    let group = group.ok_or("the command never started")?;
    let mut lock = slots::lock_slot(&paths.cache, paths.slot, COPY_LOCK_WAIT)
        .map_err(|error| format!("locking the slot: {error}"))?
        .ok_or("the slot stayed locked")?;
    // Named in the lock file: yardd stops this guard, and the copy with it,
    // at the hold's deadline instead of waiting for it (D-848-5).
    // A guard that cannot name itself does not copy back: nothing could stop
    // its copy at the deadline, which sets the directory aside under it.
    name(&mut lock).map_err(|error| format!("naming the copy-back in the slot's lock: {error}"))?;
    if !slots::marked_by(&paths.slot_dir, group, job) {
        return Err(format!(
            "the slot's hold was expired and {} is not this build's",
            paths.slot_dir.display()
        ));
    }
    Ok(lock)
}

/// The top of the git worktree the caller runs in.
fn worktree_top() -> Result<PathBuf, CliError> {
    let top = Process::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .stderr(Stdio::null())
        .output()
        .map_err(|error| CliError::Usage(format!("running git: {error}")))?;
    Ok(PathBuf::from(String::from_utf8_lossy(&top.stdout).trim()))
}

/// The worktrees root of the lane this runs in: the lane's worktree is
/// `<worktrees>/<owner>/<name>/<ticket>`, and `repo` is `<owner>/<name>`.
fn worktrees_root(repo: &str) -> Result<PathBuf, CliError> {
    worktrees_root_of(&worktree_top()?, repo)
}

/// As [`worktrees_root`], for the worktree whose top is `top`.
fn worktrees_root_of(top: &Path, repo: &str) -> Result<PathBuf, CliError> {
    let lane = top.parent().filter(|parent| parent.ends_with(repo));
    lane.and_then(|lane| lane.parent()?.parent())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            CliError::Usage(format!(
                "run yard slot run inside the lane's worktree of {repo}"
            ))
        })
}

/// How a guarded command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// It exited on its own, with this code.
    Exited(i32),
    /// It ran past the timeout and was killed.
    TimedOut,
    /// The caller died and it was killed.
    CallerGone,
}

impl Ended {
    pub(crate) fn code(self) -> i32 {
        match self {
            Ended::Exited(code) => code,
            Ended::TimedOut => EXIT_TIMEOUT,
            Ended::CallerGone => EXIT_CALLER_GONE,
        }
    }
}

/// Run `command` in a process group of its own until it exits, `timeout`
/// passes (`None`: no limit) or `caller_gone` says the caller died. Then
/// kill the group, wait until no process of it is left, and call `free`.
/// `started` is called with the group's id as soon as the command runs, so
/// whoever holds the slot for it can tell the group from a guard that died.
/// It says whether the id was recorded; when it was not, the group is killed
/// and gone, the slot is freed and the run is an error: a group nobody
/// recorded could outlive a guard that dies, and its slot be given away.
#[cfg(test)]
pub(crate) fn guard(
    command: &mut Process,
    timeout: Option<Duration>,
    caller_gone: &Receiver<()>,
    started: impl FnOnce(libc::pid_t) -> bool,
    free: impl FnOnce(),
) -> std::io::Result<Ended> {
    guard_with(command, timeout, caller_gone, started, || {}, |_| free())
}

/// As [`guard`], and calls `over` once the command's run is over, before its
/// group is killed and waited for, so the guard can publish that it is
/// copying back while its command still counts as running: a tick that found
/// the group empty and the guard not yet copying would free the slot under
/// the copy (t-848). `free` is given how the command ended, `None` when it
/// never ran.
pub(crate) fn guard_with(
    command: &mut Process,
    timeout: Option<Duration>,
    caller_gone: &Receiver<()>,
    started: impl FnOnce(libc::pid_t) -> bool,
    over: impl FnOnce(),
    free: impl FnOnce(Option<Ended>),
) -> std::io::Result<Ended> {
    // Its stdin is the caller's, unless the caller of `guard` set another.
    let mut child = command.process_group(0).spawn();
    let child = match child.as_mut() {
        Ok(child) => child,
        Err(_) => {
            free(None);
            return child.map(|_| Ended::Exited(1));
        }
    };
    let group = libc::pid_t::try_from(child.id()).unwrap_or(0);
    if !started(group) {
        end_group(group, child);
        free(None);
        return Err(std::io::Error::other(
            "the command's process group could not be recorded with yardd: the command was stopped",
        ));
    }
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    let mut over = Some(over);
    let ended = loop {
        // A leader that has exited but is not reaped is still in its group:
        // say the run is over before the reap can empty the group. The exit is
        // seen by this look and nothing else, so no reap comes first.
        match leader_exited(group) {
            Ok(true) => {
                if let Some(over) = over.take() {
                    over();
                }
                break Ended::Exited(child.wait()?.code().unwrap_or(1));
            }
            Ok(false) => {}
            // The look failed: the leader's exit is seen by reaping it, which
            // can come before `over` (a window of microseconds, t-848).
            Err(_) => {
                if let Some(status) = child.try_wait()? {
                    break Ended::Exited(status.code().unwrap_or(1));
                }
            }
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            break Ended::TimedOut;
        }
        match caller_gone.recv_timeout(Duration::from_millis(50)) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break Ended::CallerGone,
            Err(RecvTimeoutError::Timeout) => {}
        }
    };
    if let Some(over) = over {
        over();
    }
    end_group(group, child);
    free(Some(ended));
    Ok(ended)
}

/// Whether child `pid` has exited and is not yet reaped: it is looked at
/// without being waited for.
fn leader_exited(pid: libc::pid_t) -> std::io::Result<bool> {
    // SAFETY: an all-zero siginfo_t is a valid out-parameter for waitid.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: waitid with WNOHANG | WNOWAIT only reports the child's state.
    let looked = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if looked != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the field is read after waitid filled the struct in.
    #[cfg(target_os = "linux")]
    let who = unsafe { info.si_pid() };
    #[cfg(not(target_os = "linux"))]
    let who = info.si_pid;
    Ok(who != 0)
}

/// Kill every process of `group`, reap `child`, its leader, and wait until
/// the group is gone.
fn end_group(group: libc::pid_t, child: &mut std::process::Child) {
    if group > 0 {
        // SAFETY: kill takes plain integers; a negative pid names the group.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    let _ = child.wait();
    if group <= 0 {
        return;
    }
    // SAFETY: as above; signal 0 only asks whether any process is left.
    while unsafe { libc::kill(-group, 0) } == 0
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    {
        // SAFETY: as above.
        unsafe { libc::kill(-group, libc::SIGKILL) };
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Call `yard slot <verb> <key>` under `config`, when it names one, as this
/// process: with the lane's token it inherited.
fn slot_call(
    config: &std::ffi::OsStr,
    verb: &str,
    key: &str,
    extra: &[String],
) -> Result<(), CliError> {
    let mut argv = vec![std::ffi::OsString::from("yard")];
    if !config.is_empty() {
        argv.push("--config".into());
        argv.push(config.to_os_string());
    }
    argv.extend(["slot".into(), verb.into(), key.into()]);
    argv.extend(extra.iter().map(std::ffi::OsString::from));
    let cli = <super::Cli as clap::Parser>::try_parse_from(&argv)
        .map_err(|error| CliError::Usage(error.to_string()))?;
    // Unit tests must never send a slot request to the lane's inherited URL.
    #[cfg(test)]
    let result = super::run_in(&cli, &|_| None).map(|_| ());
    #[cfg(not(test))]
    let result = super::run(&cli).map(|_| ());
    if verb == "free" && matches!(result, Err(CliError::Unreachable(_))) && owner_gone() {
        return Err(CliError::Usage(OWNER_GONE.to_string()));
    }
    // Only a local socket has a directory the client can check. A URL can
    // name a remote yardd, so its local paths say nothing about the server.
    if verb == "free"
        && matches!(result, Err(CliError::Unreachable(_)))
        && std::env::var_os("YARD_URL").is_none_or(|url| url.is_empty())
        && let Some(path) = cli.config.as_deref()
        && let Ok(config) = crate::config::Config::load(path)
        && config.client.url.as_deref().is_none_or(str::is_empty)
        && let Some(dir) = config.service.socket.parent()
        && path_missing(dir)
    {
        return Err(CliError::Usage(format!(
            "slot freer: directory missing: {}",
            dir.display()
        )));
    }
    result
}

/// Tests set this to the pid of the run a freer is for. A run killed part
/// way leaves its yardd root and config behind, so a freer whose run is gone
/// ends here; a real job's freer has no such variable and keeps retrying.
const OWNER_PID_ENV: &str = "YARD_TEST_OWNER_PID";

/// The message of a freer whose run is gone: permanent, as its yardd is not
/// coming back for it.
const OWNER_GONE: &str = "slot freer: the run that started it is gone";

/// Whether the run named by `OWNER_PID_ENV` has exited. Unset, or a pid that
/// is not one, is not a gone run.
fn owner_gone() -> bool {
    let Some(pid) = std::env::var(OWNER_PID_ENV)
        .ok()
        .and_then(|pid| pid.parse::<i32>().ok())
        .filter(|pid| *pid > 0)
    else {
        return false;
    };
    // SAFETY: signal zero only asks whether this pid exists.
    let signalled = unsafe { libc::kill(pid, 0) };
    signalled == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Missing, including a path below a file, but not a transient read error.
fn path_missing(path: &Path) -> bool {
    match path.try_exists() {
        Ok(exists) => !exists,
        Err(error) => matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        ),
    }
}

/// Errors which make a free impossible rather than merely delayed.
fn permanent_free_error(error: &CliError) -> bool {
    match error {
        CliError::Config(crate::config::ConfigError::Read { source, .. }) => {
            matches!(
                source.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            )
        }
        CliError::Usage(message) => {
            message.starts_with("slot freer: directory missing:")
                || message == OWNER_GONE
                || message
                    == "name the config with --config or YARD_CONFIG, or the network API with YARD_URL"
                || message.starts_with("token file ")
                    && (message.contains("No such file") || message.contains("Not a directory"))
        }
        CliError::Service(message) => {
            let text = message.to_ascii_lowercase();
            text == "unauthorized"
                || text.contains("may not take a build slot")
                || text.contains("only its own slot")
                || text.contains("only") && text.contains("own job's builds")
                || text.contains("already freed")
                || (text.contains("slot") || text.contains("key"))
                    && (text.contains("unknown")
                        || text.contains("not found")
                        || text.contains("not a slot run's key")
                        || text.contains("was given back before its guard claimed it"))
        }
        _ => false,
    }
}

/// Run `attempt` up to `tries` times, `pause` apart, until it goes through;
/// whether it did.
fn retried(tries: u32, pause: Duration, mut attempt: impl FnMut() -> Result<(), CliError>) -> bool {
    for left in (0..tries).rev() {
        match attempt() {
            Ok(()) => return true,
            Err(error) if left == 0 || permanent_free_error(&error) => {
                eprintln!("yard slot-guard: {error}");
                return false;
            }
            Err(_) => std::thread::sleep(pause),
        }
    }
    false
}

/// The wall clock, in milliseconds since the epoch.
fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Whether the cap `yard slot run` put in its answer to the take
/// (`max_wait`) has passed, or for [`NOT_READY`] its `prepare_until_ms`
/// (else the cap and [`PREPARE_GRACE_SECS`] more); when it has, say so, naming `why`.
fn out_of_time(taken: &std::ffi::OsStr, why: &str) -> bool {
    out_of_time_at(taken, why, wall_ms())
}

/// [`out_of_time`] at `now_ms`.
fn out_of_time_at(taken: &std::ffi::OsStr, why: &str, now_ms: u64) -> bool {
    let taken = serde_json::from_str::<Value>(&taken.to_string_lossy()).unwrap_or_default();
    let (Some(secs), Some(until_ms)) = (
        taken["max_wait"]["secs"].as_u64(),
        taken["max_wait"]["until_ms"].as_u64(),
    ) else {
        return false;
    };
    let preparing = why == NOT_READY;
    let end_ms = if preparing {
        taken["max_wait"]["prepare_until_ms"]
            .as_u64()
            .unwrap_or_else(|| until_ms.saturating_add(PREPARE_GRACE_SECS * 1_000))
    } else {
        until_ms
    };
    if now_ms < end_ms {
        return false;
    }
    if preparing {
        eprintln!(
            "yard: {why} ({PREPARE_GRACE_SECS} s past the {secs} s wait); the machine is fine, \
             run the same command again"
        );
    } else {
        eprintln!("{}", no_slot_line(secs, why));
    }
    true
}

/// What is left of the cap `yard slot run` put in its answer to the take, a
/// millisecond over so that a pause of it ends past the cap; `None` with no
/// cap.
fn time_left(taken: &std::ffi::OsStr) -> Option<Duration> {
    time_left_at(taken, wall_ms())
}

/// [`time_left`] at `now_ms`.
fn time_left_at(taken: &std::ffi::OsStr, now_ms: u64) -> Option<Duration> {
    let taken = serde_json::from_str::<Value>(&taken.to_string_lossy()).unwrap_or_default();
    let until_ms = taken["max_wait"]["until_ms"].as_u64()?;
    Some(Duration::from_millis(until_ms.saturating_sub(now_ms) + 1))
}

/// How a guard's claim of its slot ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claimed {
    Taken,
    /// Refused, or the caller left: the hold, unclaimed, is given back.
    Refused,
    /// Still held for the host's CPU pressure past the caller's cap.
    OutOfTime,
}

/// How long a guard waits between asks while its claim is held for the
/// host's CPU pressure.
const CPU_HELD_PAUSE: Duration = Duration::from_secs(2);

/// The guard's claim: an answer saying the host is past its CPU ceiling
/// ([`CPU_HELD`]), and no answer at all ([`CliError::Unreachable`]), are
/// asked again every `pause` until yardd takes the claim, `gone` says the
/// caller left, or `out_of_time`, given the reason, says the caller's cap has
/// passed. Any other error, such as a refused token, ends it at once.
fn claim_waiting(
    pause: Duration,
    gone: &dyn Fn() -> bool,
    out_of_time: &dyn Fn(&str) -> bool,
    remaining: &dyn Fn() -> Option<Duration>,
    mut attempt: impl FnMut() -> Result<(), CliError>,
) -> Claimed {
    loop {
        match attempt() {
            // A claim that goes through after the cap is given back, not run.
            Ok(()) if out_of_time("the claim came after the cap") => return Claimed::OutOfTime,
            Ok(()) => return Claimed::Taken,
            Err(error)
                if matches!(error, CliError::Unreachable(_))
                    || store_locked(&error)
                    || error.to_string().contains(CPU_HELD) =>
            {
                if gone() {
                    return Claimed::Refused;
                }
                let text = error.to_string();
                let why = match error {
                    CliError::Unreachable(_) => "yardd did not answer the claim",
                    _ => text.find(CPU_HELD).map_or(&text[..], |at| &text[at..]),
                };
                if out_of_time(why) {
                    return Claimed::OutOfTime;
                }
                // Never past the cap: the next ask is the one that ends it.
                std::thread::sleep(remaining().map_or(pause, |left| pause.min(left)));
            }
            Err(error) => {
                eprintln!("yard slot-guard: {error}");
                return Claimed::Refused;
            }
        }
    }
}

/// A detached freer tries for at most a day. A slot's own deadline and the
/// gate's `reap_ended` release a hold even if yardd is down longer.
const FREER_PAUSE: Duration = Duration::from_secs(10);
const FREER_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Append the last error to a private, persistent per-user log. The log is
/// outside a job's temporary directory, which may disappear with the job.
fn record_freer_error(key: &str, error: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let Some(home) = std::env::var_os("HOME") else {
        let _ = writeln!(
            std::io::stderr(),
            "yard slot-guard: cannot record {key}: HOME is unset: {error}"
        );
        return;
    };
    let dir = PathBuf::from(home).join(".yard");
    let result = std::fs::create_dir_all(&dir).and_then(|()| {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(dir.join("slot-freer.log"))?;
        writeln!(
            file,
            "{}",
            serde_json::json!({"key": key, "error": error, "at_ms": wall_ms()})
        )
    });
    if let Err(problem) = result {
        let _ = writeln!(
            std::io::stderr(),
            "yard slot-guard: cannot record {key}: {problem}; last error: {error}"
        );
    } else {
        let _ = writeln!(std::io::stderr(), "yard slot-guard: freer {key}: {error}");
    }
}

/// Retry until success, a permanent error, or `age`; the clock and pause are
/// supplied separately so the deadline can be tested without waiting a day.
fn freer_retry(
    age: Duration,
    pause: Duration,
    now: impl Fn() -> Duration,
    mut sleep: impl FnMut(Duration),
    mut attempt: impl FnMut() -> Result<(), CliError>,
) -> Result<(), String> {
    let start = now();
    loop {
        let left = age.saturating_sub(now().saturating_sub(start));
        if left.is_zero() {
            return Err("freer age limit reached before a request".to_string());
        }
        match attempt() {
            Ok(()) => return Ok(()),
            Err(error) => {
                let message = error.to_string();
                if permanent_free_error(&error) {
                    return Err(message);
                }
                let left = age.saturating_sub(now().saturating_sub(start));
                if left.is_zero() {
                    return Err(format!("freer age limit reached; last error: {message}"));
                }
                sleep(pause.min(left));
                if now().saturating_sub(start) >= age {
                    return Err(format!("freer age limit reached; last error: {message}"));
                }
            }
        }
    }
}

/// Wait at most `age` even when the worker is blocked in a request.
fn wait_for_freer(
    rx: &Receiver<Result<(), String>>,
    age: Duration,
    last: &std::sync::Mutex<Option<String>>,
) -> Result<(), String> {
    rx.recv_timeout(age).unwrap_or_else(|_| {
        let last = last
            .lock()
            .ok()
            .and_then(|last| last.clone())
            .unwrap_or_else(|| "yardd did not answer the free".to_string());
        Err(format!("freer age limit reached; last error: {last}"))
    })
}

/// The arguments `yard slot free` takes after the key for a build whose peak
/// memory was measured.
fn peak_args(peak_mem_mb: Option<u32>) -> Vec<String> {
    peak_mem_mb
        .map(|mb| vec!["--peak-mem-mb".to_string(), mb.to_string()])
        .unwrap_or_default()
}

/// The arguments of the freer `slot-guard` hands off to: `--free <key>
/// <config>`, then the build's peak memory in MB when one was measured.
fn freer_args(
    key: &str,
    config: &std::ffi::OsStr,
    peak_mem_mb: Option<u32>,
) -> Vec<std::ffi::OsString> {
    let mut args = vec!["--free".into(), key.into(), config.to_os_string()];
    args.extend(peak_mem_mb.map(|mb| std::ffi::OsString::from(mb.to_string())));
    args
}

/// What a freer's [`freer_args`] name: the key, the config and the peak
/// memory; `None` when `args` are not a freer's.
fn freer_of(args: &[std::ffi::OsString]) -> Option<(String, &std::ffi::OsStr, Option<u32>)> {
    let [flag, key, config, peak @ ..] = args else {
        return None;
    };
    if flag != "--free" {
        return None;
    }
    let peak = match peak {
        [] => None,
        [mb] => Some(mb.to_str()?.parse().ok()?),
        _ => return None,
    };
    Some((key.to_string_lossy().into_owned(), config, peak))
}

/// Free `key` as the guard does once its command's group is gone. A few
/// quick tries answer the caller at once; when yardd stays out of reach a
/// freer of its own, in a session apart, goes on asking until it answers, so
/// the slot is never left held for want of three tries. `peak_mem_mb`, the
/// build's measured peak memory, goes with both, so a build freed after an
/// outage keeps its figure.
fn free_slot(key: &str, config: &std::ffi::OsStr, peak_mem_mb: Option<u32>, exe: &Path) {
    let peak = peak_args(peak_mem_mb);
    let mut permanent = None;
    let freed = retried(3, Duration::from_secs(1), || {
        let result = slot_call(config, "free", key, &peak);
        if let Err(error) = &result
            && permanent_free_error(error)
        {
            permanent = Some(error.to_string());
        }
        result
    });
    if let Some(error) = permanent {
        record_freer_error(key, &error);
    } else {
        free_or_hand_off(|| freed, || start_freer(key, config, peak_mem_mb, exe));
    }
}

/// Free through `try_free`; when it fails, `hand_off` to the freer.
fn free_or_hand_off(try_free: impl FnOnce() -> bool, hand_off: impl FnOnce()) {
    if !try_free() {
        hand_off();
    }
}

/// Tests set this to a file where a guard records each detached freer pid.
const FREER_PID_ENV: &str = "YARD_TEST_FREER_PID";

/// Start the detached freer of `key`.
fn start_freer(key: &str, config: &std::ffi::OsStr, peak_mem_mb: Option<u32>, exe: &Path) {
    let mut freer = Process::new(exe);
    freer
        .arg("slot-guard")
        .args(freer_args(key, config, peak_mem_mb))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid takes no arguments and only changes the new child's
    // session; it is async-signal-safe.
    unsafe {
        freer.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    match freer.spawn() {
        Ok(child) => {
            if let Some(path) = std::env::var_os(FREER_PID_ENV) {
                use std::io::Write;
                let result = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .and_then(|mut file| writeln!(file, "{}", child.id()));
                if let Err(error) = result {
                    eprintln!("yard slot-guard: recording the freer pid: {error}");
                }
            }
        }
        Err(error) => eprintln!("yard slot-guard: starting the freer of {key}: {error}"),
    }
}

/// Run the freer's request worker and enforce its deadline even if it blocks.
fn run_freer(
    key: String,
    config: &std::ffi::OsStr,
    peak: Option<u32>,
    age: Duration,
    record: impl Fn(&str, &str),
) -> i32 {
    let peak = peak_args(peak);
    let (tx, rx) = mpsc::sync_channel(1);
    let last = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let last_ask = last.clone();
    let (asked_key, asked_config) = (key.clone(), config.to_os_string());
    std::thread::spawn(move || {
        let start = Instant::now();
        let freed = freer_retry(
            age,
            FREER_PAUSE,
            || start.elapsed(),
            std::thread::sleep,
            || {
                let result = slot_call(&asked_config, "free", &asked_key, &peak);
                if let Err(error) = &result
                    && let Ok(mut last) = last_ask.lock()
                {
                    *last = Some(error.to_string());
                }
                result
            },
        );
        let _ = tx.send(freed);
    });
    match wait_for_freer(&rx, age, &last) {
        Ok(()) => {
            if let Some(error) = last.lock().ok().and_then(|last| last.clone()) {
                record(&key, &format!("freed after earlier error: {error}"));
            }
            0
        }
        Err(error) => {
            record(&key, &error);
            1
        }
    }
}

/// `yard slot-guard <key> <timeout-secs> <config> <slot> <command>...`:
/// started by [`run`], never by hand; `<slot>` is yardd's answer to the take.
/// Claims the slot, makes its directory, runs the command, and frees the slot
/// through yardd with the caller's token, under `<config>` when it names one.
/// `yard slot-guard --free <key> <config>` is the freer it hands off to.
pub fn guard_main(args: &[std::ffi::OsString]) -> i32 {
    if let Some((key, config, peak)) = freer_of(args) {
        return run_freer(key, config, peak, FREER_AGE, record_freer_error);
    }
    #[cfg(target_os = "linux")]
    let exe = PathBuf::from("/proc/self/exe");
    #[cfg(target_os = "macos")]
    let staged = std::env::var_os(STAGED_EXECUTABLE_ENV).map(StagedExecutable::adopt);
    #[cfg(target_os = "macos")]
    let exe = match staged.as_ref() {
        Some(staged) => staged.path(),
        None => match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                eprintln!("yard slot-guard: finding its executable: {error}");
                return 1;
            }
        },
    };
    let [key, timeout, config, taken, command @ ..] = args else {
        eprintln!("yard slot-guard: started without its arguments");
        return 2;
    };
    let Some(program) = command.first() else {
        eprintln!("yard slot-guard: no command");
        return 2;
    };
    // The claim and the slot's directory are still the job's wait.
    let handed = std::env::var(slot_waits::HANDED).ok();
    let waiting = std::cell::RefCell::new(match handed.and_then(|fd| fd.parse().ok()) {
        // SAFETY: `run` named the descriptor it passed for this alone.
        Some(fd) => unsafe { Wait::adopt(fd) },
        None => Wait::start(slot_waits_dir().as_deref()),
    });
    let key = key.to_string_lossy().into_owned();
    let pid = vec!["--pid".to_string(), std::process::id().to_string()];
    let (gone, caller_gone) = mpsc::channel();
    watch_caller(gone);
    let timeout = timeout
        .to_str()
        .and_then(|secs| secs.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .map(Duration::from_secs);
    let mut process = Process::new(program);
    process.args(&command[1..]);
    process.env_remove("YARD_SLOT_EXECUTABLE_FD");
    process.env_remove("YARD_SLOT_STAGED_EXECUTABLE");
    // A file naming this guard's pids, so its host's worker can tell a
    // restarted yardd the slot is still in use (repos.md section 3). The
    // guard runs nothing without it: with no file, a restart would drop the
    // hold while the command still runs.
    let worktrees = serde_json::from_str::<Value>(&taken.to_string_lossy())
        .map_err(|error| format!("the slot's answer: {error}"))
        .and_then(|taken| {
            let repo = taken["repo"].as_str().unwrap_or_default().to_string();
            worktrees_root(&repo).map_err(|error| error.to_string())
        });
    let record = |pids: &[u32]| record_guard(&worktrees, &key, pids);
    // The slot's paths, under `job_build_dir` "slot" or "slot_copy", once the
    // environment step has made them: its group file names the command's
    // group, so a build after one left running past its deadline sets the
    // directory aside (D-848-1).
    let slot_paths = std::cell::RefCell::new(None::<SlotPaths>);
    // The cargo target directory in the slot's that the command builds in,
    // once the environment names it: it records the tree after a build that
    // passed (D-1171-1).
    let target = std::cell::RefCell::new(None::<(PathBuf, PathBuf)>);
    let job = key
        .split_once(crate::service::slot::MARK)
        .map_or(key.as_str(), |(job, _)| job)
        .to_string();
    let group_of = std::cell::Cell::new(None::<u32>);
    // The command's peak memory, sampled from its start until its slot is
    // freed (repos.md section 6).
    let sampler = std::cell::RefCell::new(None::<Sampler>);
    // The slot's copy under `job_build_dir = "slot_copy"`, once made.
    let slot_copy = copy::Hold::default();
    let unmark = || {
        if let Ok(worktrees) = &worktrees {
            unmark_guard(worktrees, &key);
        }
    };
    let code = run_guarded(
        &mut process,
        timeout,
        &caller_gone,
        &Steps {
            record: &|| record(&[std::process::id()]),
            // The slot is the command's only once the guard says so: one
            // taken for a caller that has gone is given back, and the command
            // never runs.
            claim: &|| {
                claim_waiting(
                    CPU_HELD_PAUSE,
                    &|| !matches!(caller_gone.try_recv(), Err(mpsc::TryRecvError::Empty)),
                    &|why| out_of_time(taken, why),
                    &|| time_left(taken),
                    || match time_left(taken) {
                        None => slot_call(config, "claim", &key, &pid),
                        // Bounded by the cap: a yardd that never answers the
                        // claim is left behind, and the guard frees the slot
                        // (a late claim then goes through before the free).
                        Some(left) => {
                            let (config, key, pid) =
                                (config.to_os_string(), key.clone(), pid.clone());
                            let (done, answer) = mpsc::channel();
                            std::thread::spawn(move || {
                                let _ = done.send(slot_call(&config, "claim", &key, &pid));
                            });
                            answer
                                .recv_timeout(left + ANSWER_GRACE)
                                .unwrap_or_else(|_| {
                                    Err(CliError::Unreachable(
                                        "yardd did not answer the claim in time".to_string(),
                                    ))
                                })
                        }
                    },
                )
            },
            late: &|| {
                let late = out_of_time(taken, NOT_READY);
                if late {
                    record_prepare_wait(config, &job);
                }
                late
            },
            env: &|| {
                let (env, made, paths) = serde_json::from_str::<Value>(&taken.to_string_lossy())
                    .map_err(|error| CliError::Usage(format!("the slot's answer: {error}")))
                    .and_then(|taken| slot_env(&taken, &worktree_top()?))?;
                if paths.is_some() {
                    target.replace(tree_to_record(&env, made.as_ref(), &worktree_top()?));
                }
                slot_copy.set(made);
                slot_paths.replace(paths);
                Ok(env)
            },
            dir: &|| {
                let cwd = std::env::current_dir().ok()?;
                slot_copy.dir(&cwd)
            },
            // The guard's own pid was recorded before the claim; now the
            // command's group is, so a guard killed meanwhile does not let
            // the slot go while the group runs. A group the file or yardd
            // does not take in time fails the build: the command is stopped,
            // not left to run under the guard's pid alone.
            started: &|group| {
                // The command runs: the wait is over.
                waiting.take();
                let Ok(group) = u32::try_from(group) else {
                    return false;
                };
                if !record(&[std::process::id(), group]) {
                    return false;
                }
                group_of.set(Some(group));
                if let Some(paths) = slot_paths.borrow().as_ref()
                    && let Err(error) = mark_group(&paths.slot_dir, group, &job)
                {
                    // Without the marker a survivor of this group could not be
                    // told from a slot a later build may enter: stop the command.
                    eprintln!("yard slot-guard: recording the group of {key}: {error}");
                    return false;
                }
                sampler.replace(Some(Sampler::watch(group)));
                let (config, key) = (config.to_os_string(), key.clone());
                let recorded = within(GROUP_RECORD_WAIT, move || {
                    let group = vec!["--pid".to_string(), group.to_string()];
                    retried(3, Duration::from_secs(1), || {
                        slot_call(&config, "claim", &key, &group)
                    })
                });
                // The restart suite's signal (t-934): yardd's answer to the
                // group's record has reached the guard, so a kill of yardd
                // from here on is one the guard has heard the claim go
                // through before.
                if recorded && let Some(mark) = std::env::var_os(ACKED_MARK_ENV) {
                    let _ = std::fs::write(mark, "");
                }
                recorded
            },
            // The command is over and its group may be empty before `free`
            // runs: publish the copy-back now, while the group still counts,
            // so no tick frees the hold, and no next build replaces the
            // group marker, before the copy is entered.
            ended: &|| {
                if slot_copy.copies_back()
                    && let (Ok(worktrees), Some(group)) = (&worktrees, group_of.get())
                {
                    let _ = mark_guard_copying(worktrees, &key, &[std::process::id(), group]);
                }
            },
            built: &|| record_built(target.borrow().as_ref()),
            free: &|| {
                // Before the slot is freed: another build may take its copy.
                // The slot's lock is held for it: the slot's expiry waits.
                slot_copy.copy_back(|| match slot_paths.borrow().as_ref() {
                    Some(paths) => {
                        // From here the guard, not the command, keeps the
                        // hold: its command's group is empty (D-848-4).
                        if let (Ok(worktrees), Some(group)) = (&worktrees, group_of.get()) {
                            let _ =
                                mark_guard_copying(worktrees, &key, &[std::process::id(), group]);
                        }
                        enter_copy_back(paths, group_of.get(), &job)
                    }
                    None => Err("the slot's directory was never made".to_string()),
                });
                unmark();
                if let (Some(paths), Some(group)) = (slot_paths.borrow().as_ref(), group_of.get()) {
                    unmark_group(&paths.slot_dir, group);
                }
                let peak = sampler.take().and_then(Sampler::stop);
                free_slot(&key, config, peak, &exe);
            },
        },
    );
    unmark();
    slot_copy.code(code)
}

/// Record that `job`'s run ended with its slot's directory not ready, so a
/// job that stops on it waits for a slot instead of parking. A failure is
/// printed; the run still exits 75.
fn record_prepare_wait(config: &std::ffi::OsStr, job: &str) {
    let (config, job) = (config.to_os_string(), job.to_string());
    // Short: it follows the preparation's limit, inside the tool timeout.
    let recorded = within(Duration::from_secs(5), move || {
        let extra = ["--job".to_string(), job];
        slot_call(&config, "waited", PREPARE_CAUSE, &extra)
            .inspect_err(|error| eprintln!("yard: could not record slot wait: {error}"))
            .is_ok()
    });
    if !recorded {
        eprintln!("yard: the slot wait was not recorded");
    }
}

/// Write the guard file of `key` under the lane's worktrees root; whether it
/// was written. A guard that cannot write it, or cannot find the root, is not
/// one a restart can tell is running.
fn record_guard(worktrees: &Result<PathBuf, String>, key: &str, pids: &[u32]) -> bool {
    let written = worktrees
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|root| mark_guard(root, key, pids).map_err(|error| error.to_string()));
    if let Err(error) = &written {
        eprintln!("yard slot-guard: recording the guard of {key}: {error}");
    }
    written.is_ok()
}

/// The path the guard writes once yardd has answered its record of the
/// command's group; set only by the restart suite (tests/restarts.rs).
const ACKED_MARK_ENV: &str = "YARD_TEST_GUARD_ACKED";

/// How long yardd has to take the command's group: the request has no
/// timeout of its own, and a yardd that accepts it and never answers must not
/// leave the command running unrecorded.
const GROUP_RECORD_WAIT: Duration = Duration::from_secs(30);

/// Whether `work`, run on a thread of its own, returned `true` within `wait`.
/// A call still going at `wait` is left behind and counts as `false`.
fn within(wait: Duration, work: impl FnOnce() -> bool + Send + 'static) -> bool {
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    answer.recv_timeout(wait).unwrap_or(false)
}

/// What a guard does around its command, in this order: record itself, claim
/// the slot, make the environment (which makes the slot's directory), and,
/// after the command, free the slot.
struct Steps<'a> {
    /// Record the guard itself as running, before anything else; whether it
    /// was recorded.
    record: &'a dyn Fn() -> bool,
    claim: &'a dyn Fn() -> Claimed,
    env: &'a dyn Fn() -> Result<Vec<String>, CliError>,
    /// Where the command runs, asked once the environment is made; `None`:
    /// the caller's directory.
    dir: &'a dyn Fn() -> Option<PathBuf>,
    /// The command's process group is running: its id. Whether it was
    /// recorded.
    started: &'a dyn Fn(libc::pid_t) -> bool,
    /// The command's run is over, its group not yet gone: the guard says it
    /// is copying back, so no tick finds the group empty and the guard not
    /// copying (t-848).
    ended: &'a dyn Fn(),
    /// The command exited 0: the slot's build directory records the tree
    /// it built (D-1171-1), before the slot is freed.
    built: &'a dyn Fn(),
    free: &'a dyn Fn(),
    /// The preparation's limit has passed: asked after the environment is
    /// made, before the command starts.
    late: &'a dyn Fn() -> bool,
}

/// Claim the slot, make `command`'s environment, run it under [`guard`] and
/// free the slot; the guard's exit code. The directory is made only once the
/// slot is claimed, and the slot is freed after it, whatever ends the run.
fn run_guarded(
    command: &mut Process,
    timeout: Option<Duration>,
    caller_gone: &Receiver<()>,
    steps: &Steps,
) -> i32 {
    // Nothing touches the slot's directory or runs while a restart could not
    // tell this guard is running; the unclaimed hold is given back.
    if !(steps.record)() {
        eprintln!("yard slot-guard: the guard could not be recorded: the command did not run");
        (steps.free)();
        return 1;
    }
    match (steps.claim)() {
        Claimed::Taken => {}
        Claimed::Refused => {
            eprintln!("yard slot-guard: the slot was not claimed: the command did not run");
            return 1;
        }
        // Its place is given up at once, not left to the claim deadline.
        Claimed::OutOfTime => {
            (steps.free)();
            return EXIT_NO_SLOT;
        }
    }
    let env = match (steps.env)() {
        Ok(env) => env,
        Err(error) => {
            eprintln!("yard slot-guard: {error}");
            (steps.free)();
            return 1;
        }
    };
    // The directory's making has its own limit past the cap (t-2282).
    if (steps.late)() {
        (steps.free)();
        return EXIT_NO_SLOT;
    }
    // A caller that died while the directory was made has no use for the run.
    if !matches!(caller_gone.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        (steps.free)();
        return EXIT_CALLER_GONE;
    }
    if let Some(dir) = (steps.dir)() {
        command.current_dir(dir);
    }
    for entry in &env {
        if let Some((name, value)) = entry.split_once('=') {
            command.env(name, value);
        }
    }
    // After the slot environment: a check_env entry naming one of these must
    // not bring it back.
    for name in SLOT_RUN_DROPPED_ENV {
        command.env_remove(name);
    }
    command.env_remove(slot_waits::HANDED);
    match guard_with(
        command,
        timeout,
        caller_gone,
        steps.started,
        steps.ended,
        |ended| {
            if ended == Some(Ended::Exited(0)) {
                (steps.built)();
            }
            (steps.free)()
        },
    ) {
        Ok(Ended::TimedOut) => {
            eprintln!("yard: the command ran past the repo's check timeout and was killed");
            EXIT_TIMEOUT
        }
        Ok(ended) => ended.code(),
        Err(error) => {
            eprintln!("yard slot-guard: {error}");
            1
        }
    }
}

/// Send on `gone` once the caller's end of the liveness pipe closes.
fn watch_caller(gone: mpsc::Sender<()>) {
    // SAFETY: the descriptor is the guard's own, passed by `run`; it is owned
    // here from now on, and kept from the command.
    let mut pipe = unsafe {
        libc::fcntl(LIVENESS_FD, libc::F_SETFD, libc::FD_CLOEXEC);
        std::fs::File::from_raw_fd(LIVENESS_FD)
    };
    std::thread::spawn(move || {
        let mut sink = [0u8; 256];
        while pipe.read(&mut sink).is_ok_and(|read| read > 0) {}
        let _ = gone.send(());
    });
}

mod bound;
pub(super) use bound::run as run_bounded;
mod copy;
#[cfg(test)]
mod unreachable_tests;
use copy::SlotCopy;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn staged_executable_keeps_the_original_and_is_private_and_removed() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::testing::TempDir::new("slot", "staged-executable");
        let source = root.join("source");
        std::fs::write(&source, "#!/bin/sh\nexit 0\n").unwrap();
        let staged = StagedExecutable::copy(&source).unwrap();
        let path = staged.path();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        std::fs::write(&source, "#!/bin/sh\nexit 42\n").unwrap();
        assert!(Process::new(&path).status().unwrap().success());
        let dir = path.parent().unwrap().to_path_buf();
        drop(staged);
        assert!(!path.exists());
        assert!(!dir.exists());
    }

    /// A claim the host's CPU pressure holds is asked again until it goes
    /// through, or the caller leaves; any other refusal ends it at once
    /// (repos.md section 3).
    #[test]
    fn a_claim_held_for_cpu_pressure_is_asked_again_until_it_is_taken() {
        let held = || {
            Err(CliError::Service(format!(
                "keeping the claim: {CPU_HELD}: 80"
            )))
        };
        let mut asks = 0;
        let claimed = claim_waiting(Duration::ZERO, &|| false, &|_| false, &|| None, || {
            asks += 1;
            if asks < 6 { held() } else { Ok(()) }
        });
        assert_eq!(claimed, Claimed::Taken);
        assert_eq!(asks, 6);

        let asks = std::cell::Cell::new(0);
        let claimed = claim_waiting(
            Duration::ZERO,
            &|| asks.get() >= 2,
            &|_| false,
            &|| None,
            || {
                asks.set(asks.get() + 1);
                held()
            },
        );
        assert_eq!(claimed, Claimed::Refused, "the caller left");

        let mut asks = 0;
        let claimed = claim_waiting(Duration::ZERO, &|| false, &|_| false, &|| None, || {
            asks += 1;
            Err(CliError::Service("given back".to_string()))
        });
        assert_eq!(claimed, Claimed::Refused);
        assert_eq!(asks, 1);
    }

    /// D-646-1: a claim still held for CPU pressure past the caller's cap
    /// ends, told the reason; the guard frees the slot, runs nothing and
    /// exits 75.
    #[test]
    fn a_claim_held_past_the_cap_gives_up_and_the_guard_exits_75() {
        let reasons = std::cell::RefCell::new(Vec::new());
        let asks = std::cell::Cell::new(0);
        let claimed = claim_waiting(
            Duration::ZERO,
            &|| false,
            &|why| {
                reasons.borrow_mut().push(why.to_string());
                asks.get() >= 3
            },
            &|| None,
            || {
                asks.set(asks.get() + 1);
                Err(CliError::Service(format!(
                    "keeping the claim: {CPU_HELD}: 80"
                )))
            },
        );
        assert_eq!(claimed, Claimed::OutOfTime);
        assert_eq!(asks.get(), 3);
        assert_eq!(reasons.borrow().last().unwrap(), &format!("{CPU_HELD}: 80"));

        let (code, events) = steps_run_claimed(Claimed::OutOfTime, Ok(vec![]), false, "exit 0");
        assert_eq!(code, EXIT_NO_SLOT);
        assert_eq!(events, ["claim", "free"]);
    }

    /// The cap's deadline rides in the take's answer to the guard; past it
    /// the guard is out of time, before it, or with none, it is not. The
    /// time is a fixed one, not the wall clock's.
    #[test]
    fn the_guard_reads_the_cap_from_the_take_s_answer() {
        let answer = std::ffi::OsString::from(
            serde_json::json!({ "max_wait": { "secs": 2, "until_ms": 5_000 } }).to_string(),
        );
        assert!(out_of_time_at(&answer, "held", 5_000));
        assert!(out_of_time_at(&answer, "held", 9_000));
        assert!(!out_of_time_at(&answer, "held", 4_999));
        assert!(!out_of_time_at(std::ffi::OsStr::new("{}"), "held", 9_000));
        assert_eq!(
            time_left_at(&answer, 4_000),
            Some(Duration::from_millis(1_001))
        );
        assert_eq!(time_left_at(&answer, 9_000), Some(Duration::from_millis(1)));
        assert_eq!(time_left_at(std::ffi::OsStr::new("{}"), 0), None);
    }

    /// D-646-1: with every take answered "held", `run` stops asking at the
    /// cap and answers 75, having asked each take to wait no longer than
    /// what was left. The clock is the test's: each ask advances it.
    #[test]
    fn a_slot_run_with_every_slot_held_answers_75_at_its_cap() {
        let base = Instant::now();
        let at = std::cell::Cell::new(Duration::ZERO);
        let clock = || base + at.get();
        let mut runs = Vec::new();
        let mut waits = Vec::new();
        let mut recorded = false;
        let mut ask = |command: Command, _: String, _: Option<Duration>| {
            if let Command::Build(BuildCommand::Slot {
                command: SlotCommand::Waited { job, cause },
            }) = &command
            {
                assert_eq!(job, "job");
                assert_eq!(cause, "full");
                recorded = true;
                return Ok(Output {
                    value: serde_json::json!({ "recorded": true }),
                    text: String::new(),
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                });
            }
            let Command::Build(BuildCommand::Slot {
                command: SlotCommand::Take { wait_ms, run, .. },
            }) = command
            else {
                panic!("asked {command:?}");
            };
            runs.push(run.unwrap());
            waits.push(wait_ms.unwrap());
            at.set(at.get() + Duration::from_millis(wait_ms.unwrap().min(400)));
            Ok(Output {
                value: serde_json::json!({ "held": "full", "why": "both slots are held" }),
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        };
        let output = run_with(
            "job",
            &["true".to_string()],
            1,
            None,
            &mut ask,
            &clock,
            &|_, _| {},
            None,
        )
        .unwrap();
        assert_eq!(output.code, 75);
        assert_eq!(output.value["held"], "full");
        assert!(recorded);
        assert_eq!(waits, [1000, 600, 200]);
        // Every ask of one run names it alike, so it keeps one place.
        assert!(runs.windows(2).all(|pair| pair[0] == pair[1]), "{runs:?}");
        assert_eq!(
            no_slot_line(1, "both slots are held"),
            "yard: no build slot within 1 s; the machine is fine, run the same command again \
             (still waiting: both slots are held)"
        );
    }

    /// t-1350: a proxy's 502 page while yardd restarts is no answer of
    /// yardd's, so the take is asked again until the cap ends it with 75.
    #[test]
    fn a_proxy_502_page_is_asked_again_until_the_cap() {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut reader = std::io::BufReader::new(stream.unwrap());
                let mut length = 0;
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                    let lower = line.to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    line.clear();
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                let page = "<html>502 Bad Gateway</html>";
                let answer = format!(
                    "HTTP/1.1 502 Bad Gateway\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{page}",
                    page.len()
                );
                reader.get_mut().write_all(answer.as_bytes()).unwrap();
            }
        });
        let mut ask = |command: Command, stdin: String, within: Option<Duration>| {
            let request = crate::service::server::Request {
                command,
                stdin,
                token: Some("t".to_string()),
            };
            crate::service::server::ask_url_within(&url, &request, within)
        };
        let output = run("job", &["true".to_string()], 1, None, &mut ask)
            .expect("the run ends at its cap, not at the first 502");
        assert_eq!(output.code, 75);
    }

    /// A timeout on full slots must be recorded with yardd for this job,
    /// rather than being visible only in the CLI's exit status.
    #[test]
    fn a_full_slot_timeout_is_reported_to_yardd() {
        let base = Instant::now();
        let at = std::cell::Cell::new(Duration::ZERO);
        let clock = || base + at.get();
        let mut calls = 0;
        let mut ask = |command: Command, _: String, _: Option<Duration>| {
            calls += 1;
            if calls == 2 {
                assert!(matches!(command, Command::Build(BuildCommand::Slot {
                    command: SlotCommand::Waited { job, cause },
                }) if job == "job" && cause == "full"));
            }
            at.set(Duration::from_secs(1));
            Ok(Output {
                value: serde_json::json!({ "held": "full", "why": "both slots are held" }),
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        };
        run_with(
            "job",
            &["true".to_string()],
            1,
            None,
            &mut ask,
            &clock,
            &|_, _| {},
            None,
        )
        .unwrap();
        assert!(calls > 1, "the full-slot timeout was not reported to yardd");
    }

    #[test]
    fn a_failed_timeout_record_still_exits_75() {
        for transport_error in [false, true] {
            let base = Instant::now();
            let at = std::cell::Cell::new(Duration::ZERO);
            let mut calls = 0;
            let mut ask = |_: Command, _: String, _: Option<Duration>| {
                calls += 1;
                at.set(Duration::from_secs(1));
                if calls == 2 && transport_error {
                    return Err(CliError::Service("record refused".to_string()));
                }
                Ok(Output {
                    value: serde_json::json!({ "held": "full", "why": "both slots are held" }),
                    text: "record refused".to_string(),
                    code: if calls == 2 { 1 } else { 0 },
                    raw: false,
                    notes: Vec::new(),
                })
            };
            let output = run_with(
                "job",
                &["true".to_string()],
                1,
                None,
                &mut ask,
                &|| base + at.get(),
                &|_, _| {},
                None,
            )
            .unwrap();
            assert_eq!(output.code, 75);
            assert_eq!(calls, 2);
        }
    }

    /// A final take can be granted in the answer grace after the cap.
    /// Giving that slot back must not lose the preceding structured cause.
    #[test]
    fn a_late_grant_records_the_last_held_cause_before_exiting_75() {
        for causes in [vec!["full"], vec!["full", "disk"]] {
            let base = Instant::now();
            let at = std::cell::Cell::new(Duration::ZERO);
            let mut takes = 0;
            let mut recorded = Vec::new();
            let given = std::cell::RefCell::new(Vec::new());
            let mut ask = |command: Command, _: String, _: Option<Duration>| {
                let value = match command {
                    Command::Build(BuildCommand::Slot {
                        command: SlotCommand::Take { .. },
                    }) => {
                        takes += 1;
                        if takes <= causes.len() {
                            at.set(Duration::from_millis(100 * takes as u64));
                            serde_json::json!({"held": causes[takes - 1], "why": "still held"})
                        } else {
                            at.set(Duration::from_secs(1) + ANSWER_GRACE);
                            serde_json::json!({"key": "late-slot", "slot": 1})
                        }
                    }
                    Command::Build(BuildCommand::Slot {
                        command: SlotCommand::Waited { job, cause },
                    }) => {
                        assert_eq!(job, "job");
                        recorded.push(cause);
                        serde_json::json!({"recorded": true})
                    }
                    other => panic!("unexpected command: {other:?}"),
                };
                Ok(Output {
                    value,
                    text: String::new(),
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                })
            };
            let output = run_with(
                "job",
                &["true".to_string()],
                1,
                None,
                &mut ask,
                &|| base + at.get(),
                &|key, _| given.borrow_mut().push(key.to_string()),
                None,
            )
            .unwrap();
            assert_eq!(output.code, 75);
            assert_eq!(*given.borrow(), ["late-slot"]);
            assert_eq!(takes, causes.len() + 1);
            assert_eq!(output.value["held"], *causes.last().unwrap());
            assert_eq!(recorded, [causes.last().unwrap().to_string()]);
        }
    }

    /// A take answered with a slot after the cap is given back, not run:
    /// 75, whatever the give-back's first ask did.
    #[test]
    fn a_slot_that_comes_after_the_cap_is_freed_and_not_run() {
        let base = Instant::now();
        let at = std::cell::Cell::new(Duration::ZERO);
        let clock = || base + at.get();
        let given = std::cell::RefCell::new(Vec::new());
        let mut ask = |_: Command, _: String, _: Option<Duration>| {
            at.set(Duration::from_secs(5));
            Ok(Output {
                value: serde_json::json!({ "key": "k1", "slot": 0 }),
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        };
        let give_back = |key: &str, exe: &Path| {
            assert!(exe.is_file(), "the late free needs the pinned executable");
            #[cfg(target_os = "macos")]
            assert_ne!(exe, std::env::current_exe().unwrap());
            given.borrow_mut().push(key.to_string());
        };
        let output = run_with(
            "job",
            &["true".to_string()],
            1,
            None,
            &mut ask,
            &clock,
            &give_back,
            None,
        )
        .unwrap();
        assert_eq!(output.code, 75);
        assert_eq!(*given.borrow(), ["k1"]);
    }

    /// A take yardd never answers ends at the cap with 75 and the line, not
    /// as the error of the ask: and the ask was bounded by the cap.
    #[test]
    fn a_take_that_yardd_does_not_answer_ends_at_the_cap_with_75() {
        let base = Instant::now();
        let at = std::cell::Cell::new(Duration::ZERO);
        let clock = || base + at.get();
        let bound = std::cell::Cell::new(None);
        let mut ask = |_: Command, _: String, within: Option<Duration>| {
            bound.set(within);
            at.set(Duration::from_secs(5));
            Err(CliError::TimedOut("timed out".to_string()))
        };
        let output = run_with(
            "job",
            &["true".to_string()],
            1,
            None,
            &mut ask,
            &clock,
            &|_, _| {},
            None,
        )
        .unwrap();
        assert_eq!(output.code, 75);
        assert_eq!(bound.get(), Some(Duration::from_secs(1) + ANSWER_GRACE));
        // An error before the cap stays an error.
        let mut early = |_: Command, _: String, _: Option<Duration>| {
            Err(CliError::Service("refused".to_string()))
        };
        let early = run_with(
            "job",
            &["true".to_string()],
            100,
            None,
            &mut early,
            &clock,
            &|_, _| {},
            None,
        );
        assert!(matches!(early, Err(CliError::Service(_))));
    }

    #[test]
    fn late_granted_slot_keeps_command_after_directory_preparation() {
        let now_ms = std::cell::Cell::new(539_000_u64);
        let taken = std::ffi::OsString::from(
            serde_json::json!({"max_wait": {"secs": 540, "until_ms": 540_000}}).to_string(),
        );
        let started = std::cell::Cell::new(false);
        let (_alive, caller_gone) = mpsc::channel::<()>();
        let mut command = Process::new("true");
        let code = run_guarded(
            &mut command,
            None,
            &caller_gone,
            &Steps {
                record: &|| true,
                claim: &|| {
                    assert!(now_ms.get() < 540_000);
                    Claimed::Taken
                },
                env: &|| {
                    // Two seconds of preparation after a grant with one second left.
                    now_ms.set(now_ms.get() + 2_000);
                    Ok(vec![])
                },
                started: &|_| {
                    started.set(true);
                    true
                },
                ended: &|| {},
                built: &|| {},
                free: &|| {},
                late: &|| {
                    out_of_time_at(
                        &taken,
                        "the slot's directory was not ready in time",
                        now_ms.get(),
                    )
                },
                dir: &|| None,
            },
        );
        assert_eq!(
            code, 0,
            "a granted slot must survive preparation past the wait deadline"
        );
        assert!(started.get());
    }

    /// The directory has [`PREPARE_GRACE_SECS`] past the wait's cap, and the
    /// two end before a harness's ~600 s tool timeout.
    #[test]
    fn preparation_has_its_own_limit_past_the_wait() {
        let answer = std::ffi::OsString::from(
            serde_json::json!({ "max_wait": { "secs": 540, "until_ms": 540_000 } }).to_string(),
        );
        let end = 540_000 + PREPARE_GRACE_SECS * 1_000;
        assert!(!out_of_time_at(&answer, NOT_READY, end - 1));
        assert!(out_of_time_at(&answer, NOT_READY, end));
        const { assert!(MAX_WAIT_SECS + PREPARE_GRACE_SECS < 600) };
    }

    /// A setup that took longer than its limit runs nothing: the slot is freed
    /// and the guard exits 75.
    #[test]
    fn a_directory_made_past_the_cap_runs_nothing_and_exits_75() {
        let events = std::cell::RefCell::new(Vec::new());
        let note = |what: &'static str| events.borrow_mut().push(what);
        let (_gone, caller_gone) = mpsc::channel::<()>();
        let mut command = Process::new("true");
        let code = run_guarded(
            &mut command,
            None,
            &caller_gone,
            &Steps {
                record: &|| true,
                claim: &|| Claimed::Taken,
                env: &|| {
                    note("env");
                    Ok(vec![])
                },
                started: &|_| {
                    note("started");
                    true
                },
                ended: &|| {},
                built: &|| {},
                free: &|| note("free"),
                late: &|| true,
                dir: &|| None,
            },
        );
        assert_eq!(code, EXIT_NO_SLOT);
        assert_eq!(*events.borrow(), ["env", "free"]);
    }

    /// A free that fails is handed to the freer, once; one that works is not.
    #[test]
    fn a_failed_free_is_handed_to_the_freer() {
        let handed = std::cell::Cell::new(0);
        free_or_hand_off(|| false, || handed.set(handed.get() + 1));
        assert_eq!(handed.get(), 1);
        free_or_hand_off(|| true, || handed.set(handed.get() + 1));
        assert_eq!(handed.get(), 1);
    }

    /// A cap too long to add to the clock is no cap, not a panic.
    #[test]
    fn a_cap_too_long_for_the_clock_does_not_panic() {
        let ask = |_: Command, _: String, _: Option<Duration>| {
            Ok(Output {
                value: serde_json::json!({ "held": "slots", "why": "w" }),
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        };
        let mut asks = 0;
        let mut counting = |command, input, within| {
            asks += 1;
            match asks {
                3 => Err(CliError::Usage("stop".to_string())),
                _ => ask(command, input, within),
            }
        };
        let result = run("job", &["true".to_string()], u64::MAX, None, &mut counting);
        assert!(matches!(result, Err(CliError::Usage(_))));
    }

    /// A claim that goes through after the cap is given back, and a pause
    /// never runs past it.
    #[test]
    fn a_claim_that_succeeds_after_the_cap_is_out_of_time_and_the_pause_is_bounded() {
        let claimed = claim_waiting(Duration::ZERO, &|| false, &|_| true, &|| None, || Ok(()));
        assert_eq!(claimed, Claimed::OutOfTime);

        let started = Instant::now();
        let asks = std::cell::Cell::new(0);
        let late = std::cell::Cell::new(false);
        let claimed = claim_waiting(
            Duration::from_secs(60),
            &|| false,
            &|_| late.get(),
            &|| Some(Duration::from_millis(20)),
            || {
                asks.set(asks.get() + 1);
                late.set(asks.get() >= 2);
                match asks.get() {
                    1 => Err(CliError::Service(format!("x: {CPU_HELD}"))),
                    _ => Ok(()),
                }
            },
        );
        assert_eq!(claimed, Claimed::OutOfTime);
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// Whether any process of `group` is left.
    fn alive(group: libc::pid_t) -> bool {
        // SAFETY: signal 0 only asks.
        unsafe { libc::kill(-group, 0) == 0 }
    }

    /// The pid `file` holds once its line is complete.
    fn pid_in(file: &Path) -> Option<libc::pid_t> {
        let text = std::fs::read_to_string(file).ok()?;
        text.strip_suffix('\n')?.parse().ok()
    }

    #[test]
    fn when_the_caller_dies_no_process_of_the_group_is_left_when_the_slot_frees() {
        let dir = crate::testing::TempDir::new("slot", "guard");
        let (pid_file, child_file) = (dir.join("pid"), dir.join("child"));
        // The command, its group's leader, says its pid: the group's id. It
        // leaves a child of its own in the group and says that pid after the
        // child is started, so the caller dies only once the child lives.
        let mut command = Process::new("sh");
        command.args([
            "-c",
            &format!(
                "echo $$ > {}; sleep 300 & echo $! > {}; sleep 300",
                pid_file.display(),
                child_file.display()
            ),
        ]);
        let (gone, caller_gone) = mpsc::channel();
        let watched = child_file.clone();
        std::thread::spawn(move || {
            while pid_in(&watched).is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            // The caller dies: its end of the pipe closes.
            drop(gone);
        });
        let left = Arc::new(Mutex::new(None));
        let at_free = left.clone();
        let ended = guard(
            &mut command,
            None,
            &caller_gone,
            |_| true,
            || {
                let group = pid_in(&pid_file).unwrap();
                let child = pid_in(&child_file).unwrap();
                // SAFETY: signal 0 only asks.
                let child_alive = unsafe { libc::kill(child, 0) } == 0;
                *at_free.lock().unwrap() = Some((alive(group), child_alive));
            },
        )
        .unwrap();
        assert_eq!(ended, Ended::CallerGone);
        assert_eq!(
            *left.lock().unwrap(),
            Some((false, false)),
            "a process of the group was alive at the free"
        );
    }

    /// A build freed by the detached freer, after yardd was out of reach for
    /// the quick tries, still carries its peak memory to `yard slot free`.
    #[test]
    fn the_detached_freer_carries_the_peak_memory() {
        let config = std::ffi::OsStr::new("yard.toml");
        for peak in [None, Some(4096)] {
            let args = freer_args("job.slot.1-1", config, peak);
            let (key, read, carried) = freer_of(&args).unwrap();
            assert_eq!(
                (key.as_str(), read, carried),
                ("job.slot.1-1", config, peak)
            );
            // What the freer asks yardd is what the quick tries ask.
            let mut free = vec!["yard".to_string(), "slot".into(), "free".into(), key];
            free.extend(peak_args(carried));
            let parsed = <crate::cli::Cli as clap::Parser>::try_parse_from(&free).unwrap();
            let Command::Build(BuildCommand::Slot {
                command: SlotCommand::Free { peak_mem_mb, .. },
            }) = parsed.command
            else {
                panic!("not a slot free: {free:?}");
            };
            assert_eq!(peak_mem_mb, peak);
        }
        assert!(freer_of(&["--free".into(), "key".into()]).is_none());
    }

    #[test]
    fn a_freer_stops_when_its_config_is_missing() {
        let dir = crate::testing::TempDir::new("freer", "missing-config");
        for config in [
            std::path::Path::new(file!()).join("missing.toml"),
            dir.join("missing.toml"),
        ] {
            let mut calls = 0;
            let error = freer_retry(
                Duration::from_secs(30),
                Duration::ZERO,
                || Duration::ZERO,
                |_| {},
                || {
                    calls += 1;
                    slot_call(config.as_os_str(), "free", "missing-key", &[])
                },
            )
            .unwrap_err();
            assert_eq!(calls, 1, "{config:?} was retried");
            assert!(
                error.contains("No such file") || error.contains("Not a directory"),
                "{error}"
            );
        }
        assert!(permanent_free_error(&CliError::Usage(
            "name the config with --config or YARD_CONFIG, or the network API with YARD_URL".into()
        )));
    }

    #[test]
    fn a_freer_stops_on_real_permanent_slot_refusals() {
        for message in [
            "key is not a slot run's key",
            "key is not lane:build's: a lane frees only its own slot",
            "key is not helper:build's: a helper job frees only its own slot",
            "reviewer:build may not take a build slot for another job: a reviewer's or a helper job's token runs its own job's builds only",
            "unauthorized",
        ] {
            let mut calls = 0;
            let error = freer_retry(
                Duration::from_secs(30),
                Duration::ZERO,
                || Duration::ZERO,
                |_| {},
                || {
                    calls += 1;
                    Err(CliError::Service(message.into()))
                },
            )
            .unwrap_err();
            assert_eq!(calls, 1, "{message}");
            assert_eq!(error, message);
        }
    }

    #[test]
    fn the_detached_freer_outlasts_an_outage_but_not_its_age_limit() {
        let elapsed = std::cell::Cell::new(Duration::ZERO);
        let mut calls = 0;
        let freed = freer_retry(
            Duration::from_secs(30),
            Duration::from_secs(10),
            || elapsed.get(),
            |pause| elapsed.set(elapsed.get() + pause),
            || {
                calls += 1;
                if calls == 3 {
                    Ok(())
                } else {
                    Err(CliError::Unreachable("yardd is out of reach".into()))
                }
            },
        );
        assert!(freed.is_ok());
        assert_eq!(calls, 3);
        elapsed.set(Duration::ZERO);
        calls = 0;
        let error = freer_retry(
            Duration::from_secs(30),
            Duration::from_secs(10),
            || elapsed.get(),
            |pause| elapsed.set(elapsed.get() + pause),
            || {
                calls += 1;
                Err(CliError::Unreachable("yardd is out of reach".into()))
            },
        )
        .unwrap_err();
        assert_eq!(calls, 3);
        assert_eq!(elapsed.get(), Duration::from_secs(30));
        assert!(error.contains("yardd is out of reach"));
    }

    #[test]
    fn a_freer_gives_up_even_if_yardd_never_answers() {
        let root = crate::testing::TempDir::new("freer", "silent-yardd");
        let socket = root.join("yardd.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let config = root.join("yard.toml");
        let text = crate::config::testing::full("yard.db")
            .replace("socket = \"yardd.sock\"", &format!("socket = {:?}", socket));
        std::fs::write(&config, text).unwrap();
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();
        let thread = std::thread::spawn(move || {
            run_freer(
                "test.slot.1".into(),
                config.as_os_str(),
                None,
                Duration::from_secs(2),
                |key, error| {
                    tx.send((key.to_string(), error.to_string())).unwrap();
                },
            )
        });
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "freer never reached the socket: {:?}",
                        rx.try_recv()
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept: {error}"),
            }
        };
        let (key, error) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("freer exceeded its bound");
        assert_eq!(key, "test.slot.1");
        assert!(
            error.contains("age limit") && error.contains("did not answer"),
            "{error}"
        );
        assert_eq!(thread.join().unwrap(), 1);
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(stream);
    }

    #[test]
    fn a_freer_stops_when_yardd_says_the_key_is_unknown_or_freed() {
        let root = crate::testing::TempDir::new("freer", "real-free");
        let config =
            crate::config::Config::parse(&crate::config::testing::full("yard.db"), root.path())
                .unwrap();
        let (store, _) = crate::store::testing::store();
        let shared = crate::service::Shared::new(1);
        let holder = crate::service::slot::Holder::Helper("job".into());
        let mut calls = 0;
        let error = freer_retry(
            Duration::from_secs(30),
            Duration::ZERO,
            || Duration::ZERO,
            |_| {},
            || {
                calls += 1;
                crate::service::slot::free(
                    &config,
                    &store,
                    &shared,
                    holder.clone(),
                    "bad-key",
                    None,
                )
                .map(|_| ())
            },
        )
        .unwrap_err();
        assert_eq!(calls, 1);
        assert_eq!(error, "bad-key is not a slot run's key");
        calls = 0;
        let result = freer_retry(
            Duration::from_secs(30),
            Duration::ZERO,
            || Duration::ZERO,
            |_| {},
            || {
                calls += 1;
                crate::service::slot::free(
                    &config,
                    &store,
                    &shared,
                    holder.clone(),
                    "job.slot.1",
                    None,
                )
                .map(|_| ())
            },
        );
        assert!(result.is_ok());
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_freer_does_not_outlive_yardds_directory() {
        use std::os::unix::net::UnixListener;
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let root = crate::testing::TempDir::new("freer", "yardd-dir");
        let server = root.join("server");
        std::fs::create_dir(&server).unwrap();
        let socket = server.join("yardd.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let config = root.join("yard.toml");
        let text = crate::config::testing::full("yard.db")
            .replace("socket = \"yardd.sock\"", &format!("socket = {:?}", socket));
        std::fs::write(&config, text).unwrap();
        let mut child = Child(
            crate::testing::command(crate::testing::yard_binary())
                .env("HOME", root.path())
                .args(["slot-guard", "--free", "test.slot.1"])
                .arg(&config)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        crate::testing::wait::wait_until("freer reaches yardd", || match listener.accept() {
            Ok((stream, _)) => {
                drop(stream);
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
            Err(error) => panic!("accept: {error}"),
        });
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "the freer did not retry an outage"
        );
        drop(listener);
        std::fs::remove_dir_all(&server).unwrap();
        crate::testing::wait::wait_until("freer exits after yardd's directory is removed", || {
            child.0.try_wait().unwrap().is_some()
        });
        let log = std::fs::read_to_string(root.join(".yard/slot-freer.log")).unwrap();
        assert!(log.contains("test.slot.1"), "{log}");
        assert!(log.contains("directory missing"), "{log}");
        let mut stderr = String::new();
        child
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert!(
            stderr.contains("test.slot.1") && stderr.contains("directory missing"),
            "{stderr}"
        );
    }

    #[test]
    fn a_free_that_cannot_reach_yardd_is_tried_again_until_it_does() {
        let mut refusals = 2;
        let mut asked = 0;
        let freed = retried(5, Duration::ZERO, || {
            asked += 1;
            match refusals {
                0 => Ok(()),
                _ => {
                    refusals -= 1;
                    Err(CliError::Service("yardd is not reachable".to_string()))
                }
            }
        });
        assert!(freed);
        assert_eq!(asked, 3);
        // Out of tries it says so, for the freer that goes on asking.
        let freed = retried(2, Duration::ZERO, || {
            Err(CliError::Service("yardd is not reachable".to_string()))
        });
        assert!(!freed);
    }

    #[test]
    fn a_command_past_the_timeout_is_killed_before_the_slot_frees() {
        let (_gone, caller_gone) = mpsc::channel::<()>();
        let mut command = Process::new("sh");
        command.args(["-c", "sleep 300"]);
        let freed = Arc::new(Mutex::new(false));
        let at_free = freed.clone();
        let ended = guard(
            &mut command,
            Some(Duration::from_millis(200)),
            &caller_gone,
            |_| true,
            || *at_free.lock().unwrap() = true,
        )
        .unwrap();
        assert_eq!(ended, Ended::TimedOut);
        assert!(*freed.lock().unwrap());
    }

    /// The events a guard's steps and its command leave, in order.
    fn steps_run(
        claimed: bool,
        env: Result<Vec<String>, CliError>,
        caller_gone: bool,
        script: &str,
    ) -> (i32, Vec<String>) {
        let mut command = Process::new("sh");
        command.args(["-c", script]);
        let claimed = if claimed {
            Claimed::Taken
        } else {
            Claimed::Refused
        };
        steps_run_in(&mut command, claimed, env, caller_gone)
    }

    /// As [`steps_run`], with the claim ending as `claimed`.
    fn steps_run_claimed(
        claimed: Claimed,
        env: Result<Vec<String>, CliError>,
        caller_gone: bool,
        script: &str,
    ) -> (i32, Vec<String>) {
        let mut command = Process::new("sh");
        command.args(["-c", script]);
        steps_run_in(&mut command, claimed, env, caller_gone)
    }

    /// As [`steps_run`], for a command the test has given a caller environment.
    fn steps_run_in(
        command: &mut Process,
        claimed: Claimed,
        env: Result<Vec<String>, CliError>,
        caller_gone: bool,
    ) -> (i32, Vec<String>) {
        let events = std::cell::RefCell::new(Vec::new());
        let note = |event: &str| events.borrow_mut().push(event.to_string());
        let (gone, rx) = mpsc::channel::<()>();
        if caller_gone {
            drop(gone);
        }
        let env = std::cell::RefCell::new(Some(env));
        let code = run_guarded(
            command,
            None,
            &rx,
            &Steps {
                record: &|| true,
                claim: &|| {
                    note("claim");
                    claimed
                },
                env: &|| {
                    note("env");
                    env.borrow_mut().take().unwrap()
                },
                started: &|_| {
                    note("started");
                    true
                },
                ended: &|| {},
                built: &|| {},
                free: &|| note("free"),
                late: &|| false,
                dir: &|| None,
            },
        );
        let events = events.into_inner();
        (code, events)
    }

    #[test]
    fn the_slot_is_claimed_before_its_directory_is_made_and_freed_after_the_command() {
        let (code, events) = steps_run(true, Ok(vec!["X=1".into()]), false, "test \"$X\" = 1");
        assert_eq!(code, 0);
        assert_eq!(events, ["claim", "env", "started", "free"]);
    }

    /// A command whose caller's environment holds both Fiber session
    /// variables and one other, given through the command, not this process.
    fn caller_command() -> Process {
        let script = "test -z \"${FIBER_SESSION_ID+set}\" && test -z \"${FIBER_HUB_SESSION+set}\" \
             && test \"$KEPT\" = kept && test \"$X\" = 1";
        let mut command = Process::new("sh");
        command.args(["-c", script]);
        command.env("FIBER_SESSION_ID", "lane-session");
        command.env("FIBER_HUB_SESSION", "lane-hub");
        command.env("KEPT", "kept");
        command
    }

    #[test]
    fn the_command_sees_no_fiber_session_but_the_slot_env_and_other_variables() {
        let (code, _) = steps_run_in(
            &mut caller_command(),
            Claimed::Taken,
            Ok(vec!["X=1".into()]),
            false,
        );
        assert_eq!(code, 0);
    }

    #[test]
    fn a_check_env_entry_does_not_bring_a_fiber_session_variable_back() {
        let env = vec![
            "X=1".to_string(),
            "FIBER_SESSION_ID=collision".to_string(),
            "FIBER_HUB_SESSION=collision".to_string(),
        ];
        let (code, _) = steps_run_in(&mut caller_command(), Claimed::Taken, Ok(env), false);
        assert_eq!(code, 0);
    }

    #[test]
    fn a_copy_back_that_cannot_name_itself_fails_the_build_and_frees_the_slot() {
        let root = crate::testing::TempDir::new("slot", "unnamed-copy");
        let lane = copy_lane(&root);
        let worktrees = root.join("worktrees");
        let mut paths = SlotPaths::new(&worktrees, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let copy = copy::SlotCopy::prepare(&lane, &paths.slot_dir, true).unwrap();
        std::fs::write(paths.slot_dir.join("src/sub/f.txt"), "built\n").unwrap();
        std::fs::write(paths.slot_dir.join("src/sub/new.txt"), "new\n").unwrap();
        slots::mark_group(&paths.slot_dir, 4242, "j").unwrap();
        let hold = copy::Hold::default();
        hold.set(Some(copy));

        hold.copy_back(|| {
            enter_copy_back_naming(&paths, Some(4242), "j", |_| {
                Err(std::io::Error::other("no identity"))
            })
        });

        assert_eq!(hold.code(0), 1);
        assert_eq!(
            std::fs::read_to_string(lane.join("sub/f.txt")).unwrap(),
            "plain\n"
        );
        assert!(!lane.join("sub/new.txt").exists());
        assert!(
            slots::lock_slot(&paths.cache, 1, Duration::ZERO)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_guard_that_cannot_be_recorded_claims_nothing_runs_nothing_and_frees() {
        let events = std::cell::RefCell::new(Vec::new());
        let note = |event: &str| events.borrow_mut().push(event.to_string());
        let (_gone, rx) = mpsc::channel::<()>();
        let dir = crate::testing::TempDir::new("slot", "unrecorded-guard");
        let ran = dir.join("ran");
        let mut command = Process::new("sh");
        command.args(["-c", &format!("touch {}", ran.display())]);
        // The worktrees root is a file, so `.guards` cannot be made under it.
        std::fs::write(dir.join("root"), "").unwrap();
        let root = Ok(dir.join("root"));
        let code = run_guarded(
            &mut command,
            None,
            &rx,
            &Steps {
                record: &|| record_guard(&root, "job.slot.1-1", &[1]),
                claim: &|| {
                    note("claim");
                    Claimed::Taken
                },
                env: &|| {
                    note("env");
                    Ok(vec![])
                },
                started: &|_| {
                    note("started");
                    true
                },
                ended: &|| {},
                built: &|| {},
                free: &|| note("free"),
                late: &|| false,
                dir: &|| None,
            },
        );
        assert_eq!(code, 1);
        assert_eq!(*events.borrow(), ["free"]);
        assert!(!ran.exists());
    }

    /// A lane worktree at `<root>/worktrees/o/r/t-1` with one tracked file in
    /// `sub`, the lane's place for `yard slot run`.
    fn copy_lane(root: &Path) -> PathBuf {
        let lane = root.join("worktrees/o/r/t-1");
        std::fs::create_dir_all(lane.join("sub")).unwrap();
        let git = |args: &[&str]| {
            let out = crate::testing::command("git")
                .arg("-C")
                .arg(&lane)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}");
        };
        git(&["init", "--quiet", "-b", "main"]);
        git(&["config", "user.name", "Yard"]);
        git(&["config", "user.email", "yard@example.invalid"]);
        std::fs::write(lane.join("sub/f.txt"), "plain\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "base"]);
        lane
    }

    /// Run `script` through the guard's steps under `slot_copy`, for a caller
    /// in `lane/sub`; the guard's code, and the events with what the
    /// worktree's `sub/f.txt` held at each.
    fn copy_run(lane: &Path, copy_back: bool, script: &str) -> (i32, Vec<String>) {
        let taken = serde_json::json!({
            "repo": "o/r", "slot": 1, "job_build_dir": "slot_copy",
            "check_env": ["WARM={slot_dir}/warm"], "copy_back": copy_back,
        });
        let events = std::cell::RefCell::new(Vec::new());
        let hold = copy::Hold::default();
        let (_gone, rx) = mpsc::channel::<()>();
        let mut command = Process::new("sh");
        command.args(["-c", script]);
        let code = run_guarded(
            &mut command,
            None,
            &rx,
            &Steps {
                record: &|| true,
                claim: &|| Claimed::Taken,
                env: &|| {
                    let (env, made, _) = slot_env(&taken, lane)?;
                    hold.set(made);
                    Ok(env)
                },
                dir: &|| hold.dir(&lane.join("sub")),
                started: &|_| true,
                ended: &|| {},
                built: &|| {},
                free: &|| {
                    hold.copy_back(|| Ok::<_, String>(()));
                    let seen = std::fs::read_to_string(lane.join("sub/f.txt")).unwrap_or_default();
                    events.borrow_mut().push(format!("free {}", seen.trim()));
                },
                late: &|| false,
            },
        );
        (hold.code(code), events.into_inner())
    }

    /// Through the guard's own steps, as `guard_with` wires them: the tree is
    /// recorded in the slot's target directory only after a command that
    /// passed, and the next run of another tree cleans first.
    #[test]
    fn the_guard_records_the_tree_built_only_after_a_pass() {
        for slot_copy in [false, true] {
            let root = crate::testing::TempDir::new("slot", "tree-guard");
            let lane = copy_lane(&root);
            let record = root
                .join("worktrees/.cache/o/r/slot-1/target")
                .join(build_tree::RECORD);
            let run = |script: &str| {
                let taken = serde_json::json!({
                    "repo": "o/r", "slot": 1,
                    "job_build_dir": if slot_copy { "slot_copy" } else { "slot" },
                    "check_env": ["CARGO_TARGET_DIR={slot_dir}/target"],
                    "copy_back": false,
                });
                let to_record = std::cell::RefCell::new(None);
                let hold = copy::Hold::default();
                let (_gone, rx) = mpsc::channel::<()>();
                let mut command = Process::new("sh");
                command.args(["-c", script]);
                command.current_dir(&lane);
                run_guarded(
                    &mut command,
                    None,
                    &rx,
                    &Steps {
                        record: &|| true,
                        claim: &|| Claimed::Taken,
                        env: &|| {
                            let (env, made, _) = slot_env(&taken, &lane)?;
                            to_record.replace(tree_to_record(&env, made.as_ref(), &lane));
                            hold.set(made);
                            Ok(env)
                        },
                        dir: &|| hold.dir(&lane),
                        started: &|_| true,
                        ended: &|| {},
                        built: &|| record_built(to_record.borrow().as_ref()),
                        free: &|| {
                            hold.copy_back(|| Ok::<_, String>(()));
                        },
                        late: &|| false,
                    },
                )
            };
            assert_eq!(run("exit 3"), 3);
            assert!(
                !record.exists(),
                "a failed command records (copy {slot_copy})"
            );
            assert_eq!(run("true"), 0);
            assert!(record.exists(), "a pass records (copy {slot_copy})");
            let before = std::fs::read_to_string(&record).unwrap();
            // A command that edits the sources it builds still records the
            // tree it began with (D-1171-2): the next run at that head keeps
            // the build.
            assert_eq!(run("echo x >> sub/f.txt"), 0);
            assert_eq!(
                std::fs::read_to_string(&record).unwrap(),
                before,
                "the tree recorded is the one the run began with (copy {slot_copy})"
            );
        }
    }

    /// Two lanes whose one workspace crate differs, the second's source older
    /// than the first's build, built in turn through the guard into the
    /// slot's one target directory: each links its own source, in `slot` and
    /// `slot_copy` alike. Without the clean before the build the second
    /// links the first's crate.
    #[test]
    fn two_lanes_built_in_turn_through_the_guard_each_link_their_own_source() {
        use crate::ports::job_runner::build_tree::tests as trees;
        for (mode, shared) in [
            ("slot", false),
            ("slot_copy", false),
            ("slot", true),
            ("slot_copy", true),
        ] {
            let mode = if shared {
                format!("{mode} shared")
            } else {
                mode.to_string()
            };
            let job_dir = mode.trim_end_matches(" shared").to_string();
            let root = crate::testing::TempDir::new("slot", "cross-tree");
            let (one, two) = (
                root.join("worktrees/o/r/t-1"),
                root.join("worktrees/o/r/t-2"),
            );
            // `shared`: the binary prints what its workspace library crate
            // `shared`, one name and version in both trees, says.
            let make = |dir: &Path, says: &str| {
                if shared {
                    trees::shared_tree(dir, says);
                } else {
                    trees::tree(dir, says, None);
                }
            };
            let age = |dir: &Path| {
                trees::age(&dir.join("src/main.rs"));
                if shared {
                    trees::age(&dir.join("shared/src/lib.rs"));
                }
            };
            make(&one, "A");
            make(&two, "B");
            age(&two);
            let run = |lane: &Path, said: &Path| {
                let taken = serde_json::json!({
                    "repo": "o/r", "slot": 1, "job_build_dir": job_dir,
                    "check_env": ["CARGO_TARGET_DIR={slot_dir}/target"], "copy_back": false,
                });
                let script = format!(
                    "RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= cargo run -q --offline > '{}'",
                    said.display()
                );
                let to_record = std::cell::RefCell::new(None);
                let hold = copy::Hold::default();
                let (_gone, rx) = mpsc::channel::<()>();
                let mut command = crate::testing::toolchain_command("sh");
                command.args(["-c", &script]).current_dir(lane);
                let code = run_guarded(
                    &mut command,
                    None,
                    &rx,
                    &Steps {
                        record: &|| true,
                        claim: &|| Claimed::Taken,
                        env: &|| {
                            let (env, made, _) = slot_env(&taken, lane)?;
                            to_record.replace(tree_to_record(&env, made.as_ref(), lane));
                            hold.set(made);
                            Ok(env)
                        },
                        dir: &|| hold.dir(lane),
                        started: &|_| true,
                        ended: &|| {},
                        built: &|| record_built(to_record.borrow().as_ref()),
                        free: &|| {
                            hold.copy_back(|| Ok::<_, String>(()));
                        },
                        late: &|| false,
                    },
                );
                assert_eq!(code, 0, "{mode}");
                std::fs::read_to_string(said).unwrap().trim().to_string()
            };
            assert_eq!(run(&one, &root.join("said-1")), "A", "{mode}");
            assert_eq!(
                run(&two, &root.join("said-2")),
                "B",
                "{mode}: linked the other tree's crate"
            );
            age(&one);
            assert_eq!(
                run(&one, &root.join("said-3")),
                "A",
                "{mode}: linked the other tree's crate"
            );
        }
    }

    #[test]
    fn under_slot_copy_the_command_runs_in_the_copy_and_its_changes_come_back_before_the_free() {
        let root = crate::testing::TempDir::new("slot", "copy-guard");
        let lane = copy_lane(&root);
        let slot_dir = root.join("worktrees/.cache/o/r/slot-1");
        let script = "pwd > here.txt; echo \"$GIT_OPTIONAL_LOCKS $WARM\" > env.txt; \
                      echo formatted > f.txt";
        let (code, events) = copy_run(&lane, true, script);
        assert_eq!(code, 0);
        // The rewrite is in the worktree when the slot frees.
        assert_eq!(events, ["free formatted"]);
        let read = |path: &str| std::fs::read_to_string(lane.join(path)).unwrap();
        let here = read("sub/here.txt");
        let here = std::fs::canonicalize(here.trim()).unwrap();
        assert_eq!(
            here,
            std::fs::canonicalize(slot_dir.join("src/sub")).unwrap()
        );
        assert_eq!(
            read("sub/env.txt").trim(),
            format!("0 {}/warm", slot_dir.display())
        );
        assert!(slot_dir.join("src/.git").is_file());
    }

    #[test]
    fn under_slot_copy_a_reviewer_s_changes_stay_in_the_copy() {
        let root = crate::testing::TempDir::new("slot", "copy-guard-reviewer");
        let lane = copy_lane(&root);
        let (code, events) = copy_run(&lane, false, "echo rewritten > f.txt");
        assert_eq!(code, 0);
        assert_eq!(events, ["free plain"]);
    }

    #[test]
    fn a_command_whose_changes_cannot_be_copied_back_does_not_succeed_and_the_slot_frees() {
        let root = crate::testing::TempDir::new("slot", "copy-guard-failing");
        let lane = copy_lane(&root);
        let script = format!(
            "echo made > made.txt; rm -rf {0}; touch {0}",
            lane.display()
        );
        let (code, events) = copy_run(&lane, true, &script);
        assert_eq!(code, 1);
        assert_eq!(events.len(), 1, "the slot is freed once");
    }

    #[test]
    fn a_guard_with_no_worktrees_root_is_not_recorded() {
        let root = Err("run yard slot run inside the lane's worktree".to_string());
        assert!(!record_guard(&root, "job.slot.1-1", &[1]));
    }

    #[test]
    fn a_slot_that_was_given_back_makes_no_directory_and_runs_nothing() {
        let (code, events) = steps_run(false, Ok(vec![]), false, "exit 0");
        assert_eq!(code, 1);
        assert_eq!(events, ["claim"]);
    }

    #[test]
    fn a_directory_that_cannot_be_made_frees_the_slot_and_runs_nothing() {
        let error = CliError::Usage("no space".to_string());
        let (code, events) = steps_run(true, Err(error), false, "exit 0");
        assert_eq!(code, 1);
        assert_eq!(events, ["claim", "env", "free"]);
    }

    #[test]
    fn a_caller_that_died_while_the_directory_was_made_runs_nothing_and_frees() {
        let (code, events) = steps_run(true, Ok(vec![]), true, "exit 0");
        assert_eq!(code, EXIT_CALLER_GONE);
        assert_eq!(events, ["claim", "env", "free"]);
    }

    #[test]
    fn the_command_reads_the_stdin_it_is_given() {
        let dir = crate::testing::TempDir::new("slot", "stdin");
        std::fs::write(dir.join("in"), "data\n").unwrap();
        let (_gone, caller_gone) = mpsc::channel::<()>();
        let mut command = Process::new("sh");
        command
            .args(["-c", "read x; test \"$x\" = data"])
            .stdin(std::fs::File::open(dir.join("in")).unwrap());
        let ended = guard(&mut command, None, &caller_gone, |_| true, || {}).unwrap();
        assert_eq!(ended, Ended::Exited(0));
    }

    #[test]
    fn the_command_s_group_is_told_once_it_runs_and_before_the_slot_frees() {
        let (_gone, caller_gone) = mpsc::channel::<()>();
        let mut command = Process::new("sh");
        command.args(["-c", "echo $$"]);
        command.stdout(Stdio::null());
        let told = Arc::new(Mutex::new(Vec::new()));
        let (at_start, at_free) = (told.clone(), told.clone());
        guard(
            &mut command,
            None,
            &caller_gone,
            |group| {
                at_start
                    .lock()
                    .unwrap()
                    .push(format!("group {}", group > 0));
                true
            },
            || at_free.lock().unwrap().push("free".to_string()),
        )
        .unwrap();
        assert_eq!(*told.lock().unwrap(), ["group true", "free"]);
    }

    /// The run's end is told while the command's group still has a member (its
    /// exited leader, not yet reaped, or a killed one), and before the slot
    /// frees: the guard publishes its copy-back then, so no tick finds the
    /// group empty and the guard not yet copying (t-848).
    #[test]
    fn the_end_of_the_run_is_told_before_the_group_is_gone_and_before_the_slot_frees() {
        for (script, timeout) in [
            ("exit 0", None),
            ("sleep 300", Some(Duration::from_millis(100))),
        ] {
            let (_gone, caller_gone) = mpsc::channel::<()>();
            let mut command = Process::new("sh");
            command.args(["-c", script]);
            let group = Arc::new(std::sync::atomic::AtomicI32::new(0));
            let told = Arc::new(Mutex::new(Vec::new()));
            let (at_start, at_end, at_free) = (group.clone(), told.clone(), told.clone());
            let seen = group.clone();
            guard_with(
                &mut command,
                timeout,
                &caller_gone,
                |id| {
                    at_start.store(id, std::sync::atomic::Ordering::SeqCst);
                    true
                },
                || {
                    let id = seen.load(std::sync::atomic::Ordering::SeqCst);
                    // An exited leader that is not reaped still counts: macOS
                    // does not show it to kill(2), waitid(2) does.
                    let counts = alive(id) || leader_exited(id).unwrap_or(false);
                    at_end
                        .lock()
                        .unwrap()
                        .push(format!("ended, command counted {counts}"));
                },
                |_| at_free.lock().unwrap().push("free".to_string()),
            )
            .unwrap();
            assert_eq!(
                *told.lock().unwrap(),
                ["ended, command counted true", "free"],
                "{script}"
            );
        }
    }

    #[test]
    fn a_command_whose_group_cannot_be_recorded_is_killed_and_the_run_fails() {
        let dir = crate::testing::TempDir::new("slot", "unrecorded");
        let pid_file = dir.join("pid");
        let (_gone, caller_gone) = mpsc::channel::<()>();
        let mut command = Process::new("sh");
        command.args([
            "-c",
            &format!("echo $$ > {}; sleep 300", pid_file.display()),
        ]);
        let told = Arc::new(Mutex::new(Vec::new()));
        let (at_start, at_free) = (told.clone(), told.clone());
        let started = pid_file.clone();
        let ended = guard(
            &mut command,
            None,
            &caller_gone,
            |group| {
                // Refused only once the command runs, so there is a group to kill.
                while pid_in(&started).is_none() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                at_start
                    .lock()
                    .unwrap()
                    .push(format!("group {}", group > 0));
                false
            },
            || {
                // Nothing of the group is left when the slot frees.
                let gone = !alive(pid_in(&pid_file).unwrap());
                at_free
                    .lock()
                    .unwrap()
                    .push(format!("free, group gone {gone}"));
            },
        );
        assert!(ended.is_err());
        assert_eq!(
            *told.lock().unwrap(),
            ["group true", "free, group gone true"]
        );
    }

    #[test]
    fn a_registration_that_yardd_never_answers_counts_as_not_recorded() {
        let (hold, held) = mpsc::channel::<()>();
        let recorded = within(Duration::from_millis(50), move || {
            // Waits on a channel that only closes when the test ends.
            let _ = held.recv();
            true
        });
        assert!(!recorded);
        assert!(within(Duration::from_secs(60), || true));
        drop(hold);
    }

    #[test]
    fn a_command_that_exits_frees_with_its_code() {
        let (_gone, caller_gone) = mpsc::channel::<()>();
        let mut command = Process::new("sh");
        command.args(["-c", "exit 3"]);
        let ended = guard(&mut command, None, &caller_gone, |_| true, || {}).unwrap();
        assert_eq!(ended, Ended::Exited(3));
    }
}
