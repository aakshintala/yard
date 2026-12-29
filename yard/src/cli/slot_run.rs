//! `yard slot run -- <command>` (repos.md section 3): take a build slot of
//! the caller's host with the lane's token, run the command with the repo's
//! `check_env` filled for the slot, and free the slot. Edit this module for
//! slot runner behavior; its guard lives in `slot_run/guard.rs` and its tests
//! live under `slot_run/tests/`.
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

mod guard;
#[cfg(test)]
pub(crate) use guard::guard;
pub use guard::guard_main;
pub(crate) use guard::guard_with;
#[cfg(test)]
use guard::{Claimed, Steps, claim_waiting, leader_exited, record_guard, run_guarded, within};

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

mod bound;
pub(super) use bound::run as run_bounded;
mod copy;
#[cfg(test)]
mod unreachable_tests;
use copy::SlotCopy;

#[cfg(test)]
mod tests;
