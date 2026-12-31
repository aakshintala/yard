//! The rehearsal at the end of a deploy's fetch: the new build's own `yardd
//! rehearse`, run before the drain (docs/design/worker.md, section 9a). What a
//! rehearsal copies, runs and removes is `service::rehearse`'s.
//!
//! Holds: the command's process and its life, how its answer is read, the
//! off-thread task the engine polls, and the deploy's record of the result,
//! beside the store and not in it, so an undo leaves it.
//!
//! Edit it for: how a deploy runs, ends, repeats or reports its rehearsal.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::config_check::reading;
use crate::config::Live;
use crate::service::rehearse::{self, Backup};

/// Runs the rehearsal of the `yardd` at the path until it ends or the flag
/// is set.
pub(super) type Rehearse = Arc<dyn Fn(&Path, &AtomicBool) -> State + Send + Sync>;

/// How often a running rehearsal is looked at.
const POLL: Duration = Duration::from_millis(100);

/// The exit code of a build that does not know the command.
const UNKNOWN_COMMAND: i32 = 2;

/// The lowest priority a process can have.
const NICE: libc::c_int = 19;

/// How long each part may take. The command keeps the five minutes itself;
/// these hold for one that does not.
struct Limits {
    /// From the command's start until it is told to end.
    whole: Duration,
    /// From then until it is killed.
    ending: Duration,
    /// How long another rehearsal on this store is waited for: one that a
    /// stopped deploy or an ended yardd left is still cleaning up.
    busy: Duration,
    /// Between two tries while another runs.
    again: Duration,
}

const LIMITS: Limits = Limits {
    whole: rehearse::LIMIT.saturating_add(Duration::from_secs(30)),
    ending: Duration::from_secs(25),
    busy: rehearse::LIMIT.saturating_add(Duration::from_secs(30)),
    again: Duration::from_secs(2),
};

/// What is known of a deploy's rehearsal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum State {
    Running,
    Passed(Measured),
    Failed {
        /// The command's own word for it, or `no-answer`.
        reason: String,
        detail: String,
        /// Absent when the command gave no report.
        measured: Option<Measured>,
    },
    /// The build has no such command.
    Cannot,
    /// The deploy ended while it ran.
    Stopped,
}

/// The part of a report that a deploy keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Measured {
    pub total_ms: u64,
    pub migration_ms: Option<u64>,
    pub backup: Option<Backup>,
}

/// `rehearse::Report` as a newer build may print it: only what is needed
/// here, with the reason as text, so a new reason or step is still read.
#[derive(Deserialize)]
struct Said {
    passed: bool,
    failure: Option<SaidFailure>,
    #[serde(flatten)]
    measured: Measured,
}

#[derive(Deserialize)]
struct SaidFailure {
    reason: String,
    detail: String,
}

impl State {
    fn no_answer(detail: impl Into<String>) -> State {
        State::Failed {
            reason: "no-answer".to_string(),
            detail: detail.into(),
            measured: None,
        }
    }

    fn busy(&self) -> bool {
        matches!(self, State::Failed { reason, .. } if reason == "busy")
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    deploy: i64,
    result: State,
}

fn path(database: &Path) -> PathBuf {
    database.with_extension("deploy-rehearsal.json")
}

fn read(database: &Path, deploy: i64) -> Result<Option<State>, String> {
    let bytes = match std::fs::read(path(database)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let record: Record = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok((record.deploy == deploy).then_some(record.result))
}

pub(super) fn write(database: &Path, deploy: i64, result: &State) -> Result<(), String> {
    let path = path(database);
    let temporary = path.with_extension("json.partial");
    let record = Record {
        deploy,
        result: result.clone(),
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
    std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(temporary, path).map_err(|e| e.to_string())
}

/// The rehearsal of `deploy`, to show; none for a rollback, or before it
/// began. One the deploy's end cut off is never shown as running.
pub(super) fn shown(database: &Path, deploy: i64, ended: bool) -> Option<State> {
    match read(database, deploy) {
        Ok(Some(State::Running)) if ended => Some(State::Stopped),
        Ok(state) => state,
        Err(error) => Some(State::no_answer(format!(
            "its record cannot be read: {error}"
        ))),
    }
}

/// `state` in one line.
pub(super) fn describe(state: &State) -> String {
    match state {
        State::Running => "Rehearsal running, on a copy of the newest backup".to_string(),
        State::Passed(measured) => format!("Rehearsal passed: {}", measured.line()),
        State::Failed {
            reason,
            detail,
            measured,
        } => {
            let measured = measured.as_ref().map(|it| format!(" ({})", it.line()));
            format!(
                "Rehearsal failed: {reason}: {detail}{}",
                measured.unwrap_or_default()
            )
        }
        State::Cannot => "not rehearsed: this build cannot".to_string(),
        State::Stopped => "Rehearsal stopped: the deploy ended while it ran".to_string(),
    }
}

impl Measured {
    fn line(&self) -> String {
        let seconds = |ms: u64| format!("{}.{} s", ms / 1000, ms % 1000 / 100);
        let migration = match self.migration_ms {
            Some(ms) => format!("migration {}", seconds(ms)),
            None => "no migration".to_string(),
        };
        let backup = match &self.backup {
            Some(backup) => format!("{}, {} min old", backup.name, backup.age_ms / 60_000),
            None => "no backup".to_string(),
        };
        format!("total {}, {migration}, {backup}", seconds(self.total_ms))
    }
}

/// A rehearsal on a thread of its own. Dropping it ends the rehearsal; the
/// thread goes on until the process is gone and its directory removed.
pub(super) struct Task {
    receive: mpsc::Receiver<State>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Task {
    /// Record that `deploy` rehearses, and begin.
    pub(super) fn start(
        database: &Path,
        deploy: i64,
        yardd: PathBuf,
        rehearse: Rehearse,
    ) -> Result<Task, String> {
        write(database, deploy, &State::Running)?;
        let (send, receive) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        std::thread::Builder::new()
            .name("deploy-rehearsal".into())
            .spawn(move || {
                let _ = send.send(rehearse(&yardd, &stop));
            })
            .map_err(|e| e.to_string())?;
        Ok(Task { receive, cancelled })
    }

    /// The result, once there is one.
    pub(super) fn poll(&self) -> Option<State> {
        match self.receive.try_recv() {
            Ok(state) => Some(state),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(State::no_answer("its thread ended without a result"))
            }
        }
    }
}

/// The rehearsal of a yardd that reads its config at `path`.
pub(super) fn command(config: Live, path: PathBuf) -> Rehearse {
    Arc::new(move |yardd, cancelled| {
        let state = run(yardd, &path, &LIMITS, cancelled);
        // Nothing is left unless the command was killed.
        rehearse::clear_left(&config.get().database);
        state
    })
}

/// Run the command, and again while another rehearsal holds the store.
fn run(yardd: &Path, config: &Path, limits: &Limits, cancelled: &AtomicBool) -> State {
    let began = Instant::now();
    loop {
        let state = once(yardd, config, limits, cancelled);
        if !state.busy() || began.elapsed() >= limits.busy {
            return state;
        }
        let again = Instant::now() + limits.again;
        while Instant::now() < again {
            if cancelled.load(Ordering::Acquire) {
                return State::Stopped;
            }
            std::thread::sleep(POLL.min(limits.again));
        }
    }
}

fn once(yardd: &Path, config: &Path, limits: &Limits, cancelled: &AtomicBool) -> State {
    if cancelled.load(Ordering::Acquire) {
        return State::Stopped;
    }
    let mut child = match spawn(yardd, config) {
        Ok(child) => child,
        Err(error) => return State::no_answer(format!("it did not start: {error}")),
    };
    let (out, err) = (reading(child.stdout.take()), reading(child.stderr.take()));
    let began = Instant::now();
    let mut told: Option<Instant> = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                kill(&mut child);
                return State::no_answer(format!("it could not be waited for: {error}"));
            }
        }
        match told {
            None if cancelled.load(Ordering::Acquire) || began.elapsed() >= limits.whole => {
                // SAFETY: a signal to the child, which is not yet waited for.
                unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                told = Some(Instant::now());
            }
            Some(at) if at.elapsed() >= limits.ending => {
                kill(&mut child);
                break ExitStatus::default();
            }
            _ => {}
        }
        std::thread::sleep(POLL);
    };
    if cancelled.load(Ordering::Acquire) {
        return State::Stopped;
    }
    if told.is_some() {
        let limit = limits.whole.as_secs();
        return State::no_answer(format!("it did not end by itself in {limit} seconds"));
    }
    answer(status, &text(out), &text(err))
}

/// Start the command at the lowest priority, in a process group of its own.
/// It ends with this thread, so with a yardd that is killed or restarted: the
/// service manager leaves a stopped yardd's children alone.
fn spawn(yardd: &Path, config: &Path) -> std::io::Result<Child> {
    let mut command = Command::new(yardd);
    command
        .arg(rehearse::ARG)
        .arg("--config")
        .arg(config)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: only async-signal-safe calls between the fork and the exec.
    unsafe {
        command.pre_exec(move || {
            // At its old priority it still works.
            libc::setpriority(libc::PRIO_PROCESS, 0, NICE);
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The parent may have ended before the call above.
            if libc::getppid() != parent {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    }
    command.spawn()
}

/// Kill the command. The start it rehearses then finds its pipe closed and
/// kills itself and all it started, for which it is given a moment.
fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
    std::thread::sleep(Duration::from_secs(1));
}

/// What a pipe held, without waiting on a process that kept it open.
fn text(thread: JoinHandle<Vec<u8>>) -> Vec<u8> {
    let until = Instant::now() + Duration::from_secs(5);
    while !thread.is_finished() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    match thread.is_finished() {
        true => thread.join().unwrap_or_default(),
        false => Vec::new(),
    }
}

/// What the ended command's exit and output mean.
fn answer(status: ExitStatus, out: &[u8], err: &[u8]) -> State {
    if status.code() == Some(UNKNOWN_COMMAND) && out.is_empty() {
        return State::Cannot;
    }
    match serde_json::from_slice::<Said>(out) {
        Ok(said) if said.passed && status.success() => State::Passed(said.measured),
        Ok(Said {
            passed: false,
            failure: Some(failure),
            measured,
        }) => State::Failed {
            reason: failure.reason,
            detail: failure.detail,
            measured: Some(measured),
        },
        _ => {
            let err = String::from_utf8_lossy(err);
            let last = err.lines().rev().find(|line| !line.trim().is_empty());
            State::no_answer(format!(
                "it ended without a report ({status}): {}",
                last.unwrap_or("it gave no reason")
            ))
        }
    }
}

#[cfg(test)]
#[path = "rehearsal_tests.rs"]
mod tests;
