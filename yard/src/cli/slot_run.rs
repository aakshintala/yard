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

use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{BuildCommand, CliError, Command, Output, SlotCommand};
use crate::ports::job_runner::live::SLOT_RUN_DROPPED_ENV;
use crate::ports::job_runner::peak_mem::Sampler;
use crate::ports::job_runner::slots::{SlotPaths, fill_check_env, mark_guard, unmark_guard};
use crate::service::gate::CPU_HELD;

/// The exit code when the command was killed at the timeout, as
/// `timeout(1)` gives.
pub const EXIT_TIMEOUT: i32 = 124;
/// The exit code when the caller died and the command was killed.
pub const EXIT_CALLER_GONE: i32 = 137;
/// The descriptor the guard reads to see the caller die: the read end of a
/// pipe whose write end only `yard slot run` holds.
const LIVENESS_FD: i32 = 3;

/// `yard slot run`: take a slot through `ask`, waiting while every slot is
/// held, then run `command` under a guard and answer with its exit code.
pub fn run(
    job: &str,
    command: &[String],
    config: Option<&Path>,
    ask: &mut dyn FnMut(Command, String) -> Result<Output, CliError>,
) -> Result<Output, CliError> {
    let take = Command::Build(BuildCommand::Slot {
        command: SlotCommand::Take {
            job: job.to_string(),
        },
    });
    let mut said = None;
    let taken = loop {
        let answer = ask(take.clone(), String::new())?.value;
        match answer["held"].as_str() {
            None => break answer,
            Some(_) => {
                let why = answer["why"].as_str().unwrap_or_default().to_string();
                if said.as_ref() != Some(&why) {
                    eprintln!("yard: waiting for a build slot: {why}");
                    said = Some(why);
                }
            }
        }
    };
    let field = |name: &str| {
        taken[name]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| CliError::Service(format!("yardd's slot answer holds no {name}")))
    };
    let key = field("key")?;
    let free = |key: &str, ask: &mut dyn FnMut(Command, String) -> Result<Output, CliError>| {
        let command = Command::Build(BuildCommand::Slot {
            command: SlotCommand::Free {
                key: key.to_string(),
                peak_mem_mb: None,
            },
        });
        ask(command, String::new()).map(|_| ())
    };
    let timeout = taken["timeout_secs"].as_u64().unwrap_or(0);
    let exe = std::env::current_exe().map_err(CliError::Exe)?;
    // The caller's end of the liveness pipe closes when this process ends.
    let (alive, caller) = match std::io::pipe() {
        Ok(ends) => ends,
        Err(error) => {
            free(&key, ask)?;
            return Err(CliError::Usage(format!("making the guard's pipe: {error}")));
        }
    };
    let alive = alive.as_raw_fd();
    let mut guard = Process::new(exe);
    guard
        .arg("slot-guard")
        .arg(&key)
        .arg(timeout.to_string())
        .arg(config.map_or_else(PathBuf::new, Path::to_path_buf))
        .arg(taken.to_string())
        .args(command)
        .stdin(Stdio::inherit());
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

/// The `check_env` entries for the slot yardd answered with: filled for
/// it under `job_build_dir = "slot"`, after making `{cache}` and
/// `{slot_dir}` in the lane's host; under `worktree`, the entries with no
/// placeholder. Run by the guard once it holds the slot.
fn slot_env(taken: &Value) -> Result<Vec<String>, CliError> {
    let entries: Vec<String> = taken["check_env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.as_str().map(str::to_string))
        .collect();
    if taken["job_build_dir"].as_str() == Some("worktree") {
        return Ok(fill_check_env(&entries, None));
    }
    let repo = taken["repo"].as_str().unwrap_or_default();
    let slot = taken["slot"]
        .as_u64()
        .and_then(|slot| u32::try_from(slot).ok())
        .ok_or_else(|| CliError::Service("yardd's slot answer holds no slot".to_string()))?;
    let worktrees = worktrees_root(repo)?;
    let paths = SlotPaths::new(&worktrees, Path::new(repo), slot);
    paths
        .make(taken["cache_max_gb"].as_u64())
        .map_err(|error| CliError::Usage(format!("making the slot's directory: {error}")))?;
    Ok(fill_check_env(&entries, Some(&paths)))
}

/// The worktrees root of the lane this runs in: the lane's worktree is
/// `<worktrees>/<owner>/<name>/<ticket>`, and `repo` is `<owner>/<name>`.
fn worktrees_root(repo: &str) -> Result<PathBuf, CliError> {
    let top = Process::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .stderr(Stdio::null())
        .output()
        .map_err(|error| CliError::Usage(format!("running git: {error}")))?;
    let top = PathBuf::from(String::from_utf8_lossy(&top.stdout).trim());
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
pub enum Ended {
    /// It exited on its own, with this code.
    Exited(i32),
    /// It ran past the timeout and was killed.
    TimedOut,
    /// The caller died and it was killed.
    CallerGone,
}

impl Ended {
    pub fn code(self) -> i32 {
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
pub fn guard(
    command: &mut Process,
    timeout: Option<Duration>,
    caller_gone: &Receiver<()>,
    started: impl FnOnce(libc::pid_t) -> bool,
    free: impl FnOnce(),
) -> std::io::Result<Ended> {
    // Its stdin is the caller's, unless the caller of `guard` set another.
    let mut child = command.process_group(0).spawn();
    let child = match child.as_mut() {
        Ok(child) => child,
        Err(_) => {
            free();
            return child.map(|_| Ended::Exited(1));
        }
    };
    let group = libc::pid_t::try_from(child.id()).unwrap_or(0);
    if !started(group) {
        end_group(group, child);
        free();
        return Err(std::io::Error::other(
            "the command's process group could not be recorded with yardd: the command was stopped",
        ));
    }
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    let ended = loop {
        if let Some(status) = child.try_wait()? {
            break Ended::Exited(status.code().unwrap_or(1));
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            break Ended::TimedOut;
        }
        match caller_gone.recv_timeout(Duration::from_millis(50)) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break Ended::CallerGone,
            Err(RecvTimeoutError::Timeout) => {}
        }
    };
    end_group(group, child);
    free();
    Ok(ended)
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
    <super::Cli as clap::Parser>::try_parse_from(&argv)
        .map_err(|error| CliError::Usage(error.to_string()))
        .and_then(|cli| super::run(&cli))
        .map(|_| ())
}

/// Run `attempt` up to `tries` times, `pause` apart, until it goes through;
/// whether it did.
fn retried(tries: u32, pause: Duration, mut attempt: impl FnMut() -> Result<(), CliError>) -> bool {
    for left in (0..tries).rev() {
        match attempt() {
            Ok(()) => return true,
            Err(error) if left == 0 => eprintln!("yard slot-guard: {error}"),
            Err(_) => std::thread::sleep(pause),
        }
    }
    false
}

/// How long a guard waits between asks while its claim is held for the
/// host's CPU pressure.
const CPU_HELD_PAUSE: Duration = Duration::from_secs(2);

/// The guard's claim: up to three tries, one second apart, as [`retried`]
/// does, except that an answer saying the host is past its CPU ceiling
/// ([`CPU_HELD`]) keeps the slot held and is asked again every `pause`
/// until the host is back within it, or `gone` says the caller left. Whether
/// the slot was claimed.
fn claim_waiting(
    pause: Duration,
    gone: &dyn Fn() -> bool,
    mut attempt: impl FnMut() -> Result<(), CliError>,
) -> bool {
    let mut failed = 0;
    loop {
        match attempt() {
            Ok(()) => return true,
            Err(error) if error.to_string().contains(CPU_HELD) => {
                if gone() {
                    return false;
                }
                std::thread::sleep(pause);
            }
            Err(error) => {
                failed += 1;
                if failed == 3 {
                    eprintln!("yard slot-guard: {error}");
                    return false;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

/// How often the freer a guard hands off to asks yardd. It goes on until
/// yardd answers: a slot is never left held for want of a deadline.
const FREER_PAUSE: Duration = Duration::from_secs(10);
const FREER_TRIES: u32 = u32::MAX;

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
fn free_slot(key: &str, config: &std::ffi::OsStr, peak_mem_mb: Option<u32>) {
    let peak = peak_args(peak_mem_mb);
    if retried(3, Duration::from_secs(1), || {
        slot_call(config, "free", key, &peak)
    }) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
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
    if let Err(error) = freer.spawn() {
        eprintln!("yard slot-guard: starting the freer of {key}: {error}");
    }
}

/// `yard slot-guard <key> <timeout-secs> <config> <slot> <command>...`:
/// started by [`run`], never by hand; `<slot>` is yardd's answer to the take.
/// Claims the slot, makes its directory, runs the command, and frees the slot
/// through yardd with the caller's token, under `<config>` when it names one.
/// `yard slot-guard --free <key> <config>` is the freer it hands off to.
pub fn guard_main(args: &[std::ffi::OsString]) -> i32 {
    if let Some((key, config, peak)) = freer_of(args) {
        let peak = peak_args(peak);
        let freed = retried(FREER_TRIES, FREER_PAUSE, || {
            slot_call(config, "free", &key, &peak)
        });
        return if freed { 0 } else { 1 };
    }
    let [key, timeout, config, taken, command @ ..] = args else {
        eprintln!("yard slot-guard: started without its arguments");
        return 2;
    };
    let Some(program) = command.first() else {
        eprintln!("yard slot-guard: no command");
        return 2;
    };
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
    // The command's peak memory, sampled from its start until its slot is
    // freed (repos.md section 6).
    let sampler = std::cell::RefCell::new(None::<Sampler>);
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
                    || slot_call(config, "claim", &key, &pid),
                )
            },
            env: &|| {
                serde_json::from_str::<Value>(&taken.to_string_lossy())
                    .map_err(|error| CliError::Usage(format!("the slot's answer: {error}")))
                    .and_then(|taken| slot_env(&taken))
            },
            // The guard's own pid was recorded before the claim; now the
            // command's group is, so a guard killed meanwhile does not let
            // the slot go while the group runs. A group the file or yardd
            // does not take in time fails the build: the command is stopped,
            // not left to run under the guard's pid alone.
            started: &|group| {
                let Ok(group) = u32::try_from(group) else {
                    return false;
                };
                if !record(&[std::process::id(), group]) {
                    return false;
                }
                sampler.replace(Some(Sampler::watch(group)));
                let (config, key) = (config.to_os_string(), key.clone());
                within(GROUP_RECORD_WAIT, move || {
                    let group = vec!["--pid".to_string(), group.to_string()];
                    retried(3, Duration::from_secs(1), || {
                        slot_call(&config, "claim", &key, &group)
                    })
                })
            },
            free: &|| {
                unmark();
                let peak = sampler.take().and_then(Sampler::stop);
                free_slot(&key, config, peak);
            },
        },
    );
    unmark();
    code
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
    claim: &'a dyn Fn() -> bool,
    env: &'a dyn Fn() -> Result<Vec<String>, CliError>,
    /// The command's process group is running: its id. Whether it was
    /// recorded.
    started: &'a dyn Fn(libc::pid_t) -> bool,
    free: &'a dyn Fn(),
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
    if !(steps.claim)() {
        eprintln!("yard slot-guard: the slot was not claimed: the command did not run");
        return 1;
    }
    let env = match (steps.env)() {
        Ok(env) => env,
        Err(error) => {
            eprintln!("yard slot-guard: {error}");
            (steps.free)();
            return 1;
        }
    };
    // A caller that died while the directory was made has no use for the run.
    if !matches!(caller_gone.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        (steps.free)();
        return EXIT_CALLER_GONE;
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
    match guard(command, timeout, caller_gone, steps.started, steps.free) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A claim the host's CPU pressure holds is asked again until it goes
    /// through, or the caller leaves; any other refusal ends after three
    /// tries (repos.md section 5).
    #[test]
    fn a_claim_held_for_cpu_pressure_is_asked_again_until_it_is_taken() {
        let held = || {
            Err(CliError::Service(format!(
                "keeping the claim: {CPU_HELD}: 80"
            )))
        };
        let mut asks = 0;
        let claimed = claim_waiting(Duration::ZERO, &|| false, || {
            asks += 1;
            if asks < 6 { held() } else { Ok(()) }
        });
        assert!(claimed);
        assert_eq!(asks, 6);

        let asks = std::cell::Cell::new(0);
        let claimed = claim_waiting(Duration::ZERO, &|| asks.get() >= 2, || {
            asks.set(asks.get() + 1);
            held()
        });
        assert!(!claimed, "the caller left");

        let mut asks = 0;
        let claimed = claim_waiting(Duration::ZERO, &|| false, || {
            asks += 1;
            Err(CliError::Service("given back".to_string()))
        });
        assert!(!claimed);
        assert_eq!(asks, 3);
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
    fn the_detached_freer_outlasts_any_outage_of_yardd() {
        // At its ten-second pause the old day's worth of tries (8640) ended
        // after a day; the freer's tries must go on far past that.
        let mut calls = 0u32;
        let freed = retried(FREER_TRIES, Duration::ZERO, || {
            calls += 1;
            match calls > 100_000 {
                true => Ok(()),
                false => Err(CliError::Usage("yardd is out of reach".to_string())),
            }
        });
        assert!(freed);
        assert!(calls > 8640);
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
        steps_run_in(&mut command, claimed, env, caller_gone)
    }

    /// As [`steps_run`], for a command the test has given a caller environment.
    fn steps_run_in(
        command: &mut Process,
        claimed: bool,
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
                free: &|| note("free"),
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
        let (code, _) = steps_run_in(&mut caller_command(), true, Ok(vec!["X=1".into()]), false);
        assert_eq!(code, 0);
    }

    #[test]
    fn a_check_env_entry_does_not_bring_a_fiber_session_variable_back() {
        let env = vec![
            "X=1".to_string(),
            "FIBER_SESSION_ID=collision".to_string(),
            "FIBER_HUB_SESSION=collision".to_string(),
        ];
        let (code, _) = steps_run_in(&mut caller_command(), true, Ok(env), false);
        assert_eq!(code, 0);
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
                    true
                },
                env: &|| {
                    note("env");
                    Ok(vec![])
                },
                started: &|_| {
                    note("started");
                    true
                },
                free: &|| note("free"),
            },
        );
        assert_eq!(code, 1);
        assert_eq!(*events.borrow(), ["free"]);
        assert!(!ran.exists());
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
