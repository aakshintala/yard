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
use crate::ports::job_runner::live::kill_tree;
use crate::service::rehearse::progress::{CEILING_FACTOR, Over, Patience, tree};
use crate::service::rehearse::{self, Backup};

/// Runs the rehearsal of the `yardd` at the path until it ends or the flag
/// is set.
pub(super) type Rehearse = Arc<dyn Fn(&Path, &AtomicBool) -> State + Send + Sync>;

/// How often a running rehearsal is looked at.
const POLL: Duration = Duration::from_millis(100);

/// The exit code of a build that refuses its arguments.
const BAD_ARGUMENTS: i32 = 2;

/// What a build from before the command says of it on stderr. A build that has
/// the command never calls its name unexpected, only what follows it.
const UNKNOWN_COMMAND: &str = "error: unexpected argument 'rehearse' found";

/// The lowest priority a process can have.
const NICE: libc::c_int = 19;

/// How long each part may take.
struct Limits {
    /// How long the command may go without moving before it and all it started
    /// are killed: no process of it came or went, or used the processor. The
    /// command ends itself a little sooner, so this is for one that hangs. Its
    /// ceiling on the clock is [`CEILING_FACTOR`] times this, however it moves.
    whole: Duration,
    /// From a stop, which tells the command to end, until it is killed.
    ending: Duration,
    /// How long another rehearsal on this store is waited for: one that a
    /// stopped deploy or an ended yardd left is still cleaning up.
    busy: Duration,
    /// Between two tries while another runs.
    again: Duration,
}

const LIMITS: Limits = Limits {
    whole: rehearse::WHOLE,
    ending: Duration::from_secs(25),
    busy: rehearse::WHOLE.saturating_add(Duration::from_secs(30)),
    again: Duration::from_secs(2),
};

/// What is known of a deploy's rehearsal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum State {
    Running,
    Passed(Measured),
    Failed {
        /// The command's own word for it, `timed-out` when it had to be killed
        /// at the limit, or `no-answer`.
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
    let mut patience = Patience::new(limits.whole, Instant::now());
    let (out, err) = (reading(child.stdout.take()), reading(child.stderr.take()));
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
        let over = patience.over(Instant::now(), || tree(child.id() as i32, true));
        if over.is_some() || told.is_some_and(|at| at.elapsed() >= limits.ending) {
            kill(&mut child);
            if cancelled.load(Ordering::Acquire) {
                return State::Stopped;
            }
            let whole = limits.whole.as_secs();
            let detail = match over {
                Some(Over::Stalled) => {
                    format!(
                        "it made no progress for {whole} s, so it and all it started were killed"
                    )
                }
                Some(Over::TooLong) => format!(
                    "it still ran after {} s, so it and all it started were killed",
                    (limits.whole * CEILING_FACTOR).as_secs()
                ),
                None => format!(
                    "it still ran {} s after its stop, so it and all it started were killed",
                    limits.ending.as_secs()
                ),
            };
            return State::Failed {
                reason: "timed-out".to_string(),
                detail,
                measured: None,
            };
        }
        if told.is_none() && cancelled.load(Ordering::Acquire) {
            // SAFETY: a signal to the child, which is not yet waited for.
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
            told = Some(Instant::now());
        }
        std::thread::sleep(POLL);
    };
    if cancelled.load(Ordering::Acquire) {
        return State::Stopped;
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

/// Kill the command and all it started, and give them a moment to be gone, so
/// that their directory can be removed. One the disk holds may stay longer.
fn kill(child: &mut Child) {
    let tree = kill_tree(child.id() as i32);
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        let ended = !matches!(child.try_wait(), Ok(None));
        // SAFETY: signal 0 only asks whether the process is there.
        if ended && tree.iter().all(|pid| unsafe { libc::kill(*pid, 0) } != 0) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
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
    let err = String::from_utf8_lossy(err);
    let unknown = err.lines().any(|line| line.trim() == UNKNOWN_COMMAND);
    if status.code() == Some(BAD_ARGUMENTS) && out.is_empty() && unknown {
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
            // Refused arguments are named first, before the usage.
            let mut said = err.lines().filter(|line| !line.trim().is_empty());
            let last = match status.code() {
                Some(BAD_ARGUMENTS) => said.next(),
                _ => said.next_back(),
            };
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
