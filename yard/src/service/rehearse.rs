//! `yardd rehearse`: this build's start, run on a private copy of the newest
//! hourly backup (`docs/contracts.md`, Migrations). It never opens the live
//! store and never builds the parts of `yardd` that act outside it.
//!
//! Holds: The command and its answer, the choice and size of the copy, the
//! space check, the time limit, and the removal of everything it made. The
//! start itself is [`child`], in a process of its own that can be killed.
//!
//! Edit it for: What a rehearsal needs before it starts, how it is stopped,
//! or what it reports.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use clap::Parser;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::ports::clock::{Clock, SystemClock};

mod child;
pub(crate) mod progress;

use progress::{Over, Patience};

pub use child::main as child_main;

/// The first argument that has `yardd` rehearse its start.
pub const ARG: &str = "rehearse";
/// The first argument of the process a rehearsal starts.
pub const CHILD_ARG: &str = "rehearse-start";

/// How long a whole rehearsal may go without moving, unpacking and clean-up
/// included: a process came or went, or used the processor. A deploy kills one
/// that is still for this long, with all it started. Its ceiling on the clock
/// is [`progress::CEILING_FACTOR`] times this.
pub(crate) const WHOLE: Duration = Duration::from_secs(300);

/// When a rehearsal ends itself: a little before [`WHOLE`] without moving, so
/// that its own report of what took so long is still read.
pub const LIMIT: Duration = WHOLE.saturating_sub(Duration::from_secs(5));

/// How long a rehearsal that is over may still take to end its processes, and
/// then to remove its directory. A disk that stalls for longer is reported.
const GRACE: Duration = Duration::from_secs(10);

/// The free space asked for, in sizes of the unpacked store: the copy, its
/// write-ahead log while a migration rewrites it, and the copy taken before
/// a migration.
const SPACE: u64 = 3;

/// The rehearsal's directory, beside the store. One name, so that a rehearsal
/// or a starting `yardd` removes what a killed one left.
const DIR: &str = "yard-rehearsal";

/// How often a running rehearsal looks at its limit and at signals.
const POLL: Duration = Duration::from_millis(50);

#[derive(Debug, Parser)]
#[command(
    name = "yardd rehearse",
    about = "Start this build on a private copy of the newest hourly backup; \
             prints one JSON object, exits 0 when it passed and 1 when it did not"
)]
struct Args {
    /// The config file.
    #[arg(long, env = "YARD_CONFIG")]
    config: PathBuf,
    /// Pass though the configured pipelines would park open tickets, as
    /// `yardd` starts with the same flag.
    #[arg(long)]
    accept_pipeline_parks: bool,
}

/// Why a rehearsal failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// The config file does not load.
    Config,
    /// Another rehearsal runs on this store.
    Busy,
    /// `backup_dir` holds no hourly copy.
    NoBackup,
    /// The copy is cut off or damaged, or fails `quick_check`.
    BadBackup,
    /// The store's disk has too little space.
    NoSpace,
    /// A migration, or the copy taken before it, failed.
    Migration,
    /// The schema is this build's, but the kept state was not filled or the
    /// store did not open.
    DataStep,
    /// `yardd` would refuse to start on the migrated store.
    Start,
    /// `integrity_check` or `foreign_key_check` found something.
    DatabaseCheck,
    /// The filled ticket state is not what the events give.
    KeptState,
    /// The server did not answer a normal read.
    Reads,
    /// The limit passed: no progress for it, or the ceiling on the clock.
    TimedOut,
    /// The rehearsal was told to stop.
    Stopped,
    /// The rehearsed start ended without an answer.
    Crashed,
    /// The rehearsal could not be set up, or its directory not be removed.
    Setup,
}

/// A failure: its kind, and what happened in one line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub reason: Reason,
    pub detail: String,
}

impl Failure {
    fn new(reason: Reason, detail: impl std::fmt::Display) -> Failure {
        Failure {
            reason,
            detail: detail.to_string(),
        }
    }

    /// An error of the disk: [`Reason::NoSpace`] when it is full.
    fn io(otherwise: Reason, what: &str, error: &std::io::Error) -> Failure {
        let reason = match error.kind() {
            std::io::ErrorKind::StorageFull => Reason::NoSpace,
            _ => otherwise,
        };
        Failure::new(reason, format!("{what}: {error}"))
    }
}

/// The parts of a rehearsed start, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    Unpack,
    QuickCheck,
    /// The open of a real start: the copy before a migration, the migrations
    /// with their data steps, and the fill of the kept state.
    Migrate,
    Start,
    DatabaseCheck,
    KeptState,
    Reads,
}

impl Step {
    /// The name the answer gives it.
    fn name(self) -> &'static str {
        match self {
            Step::Unpack => "unpack",
            Step::QuickCheck => "quick-check",
            Step::Migrate => "migrate",
            Step::Start => "start",
            Step::DatabaseCheck => "database-check",
            Step::KeptState => "kept-state",
            Step::Reads => "reads",
        }
    }
}

/// One line the rehearsed start prints.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Line {
    /// The step that begins now.
    Step(Step),
    Failed(Failure),
    Passed,
}

/// The copy a rehearsal ran on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    pub name: String,
    pub age_ms: i64,
}

/// How long one step took, or ran before the rehearsal ended in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timing {
    pub step: Step,
    pub ms: u64,
}

/// What a rehearsal answers, printed as one JSON object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub passed: bool,
    /// Absent when it passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    pub total_ms: u64,
    /// The time of [`Step::Migrate`]; absent when it never began.
    pub migration_ms: Option<u64>,
    pub steps: Vec<Timing>,
    /// Absent when no copy was found.
    pub backup: Option<Backup>,
}

/// One rehearsal, not yet run.
#[derive(Clone)]
pub struct Rehearsal {
    pub config: PathBuf,
    pub accept_pipeline_parks: bool,
    /// The `yardd` whose start is rehearsed.
    pub yardd: PathBuf,
    /// [`LIMIT`] outside tests.
    pub limit: Duration,
    /// [`GRACE`] outside tests.
    pub grace: Duration,
    /// The free bytes of the disk a path is on.
    pub free: fn(&Path) -> Option<u64>,
    /// Removes the rehearsal's directory; none is fine.
    pub remove: fn(&Path) -> std::io::Result<()>,
    /// Reads the progress of one thread of this process, as
    /// [`progress::thread`] does; a test puts its own in its place.
    pub watch_thread: fn(i32, i32) -> Vec<(i32, u64)>,
    /// The ceiling on preparation, in place of [`progress::CEILING_FACTOR`]
    /// times the limit; none outside tests. A test puts a longer one here so a
    /// slow disk is judged by the stall rule alone. The ceiling on the start and
    /// the clean-up is always the real one, and the message still gives four
    /// times the limit.
    pub preparing_ceiling: Option<Duration>,
    /// The time the limit and the ceiling are judged by: [`Instant::now`]
    /// outside tests. A test moves it on with what it has seen happen.
    pub now: fn() -> Instant,
}

/// What is known of a rehearsal while it runs.
#[derive(Default)]
struct Progress {
    backup: Option<Backup>,
    steps: Vec<(Step, Instant)>,
}

/// A start that runs, and what goes with it.
struct Ready {
    start: Child,
    dir: PathBuf,
    lock: std::fs::File,
}

impl Rehearsal {
    /// A rehearsal of the start of `yardd` with the config file `config`.
    pub fn new(config: PathBuf, yardd: PathBuf) -> Rehearsal {
        Rehearsal {
            config,
            accept_pipeline_parks: false,
            yardd,
            limit: LIMIT,
            grace: GRACE,
            free: |path| crate::local_effects::free_bytes(path),
            remove,
            watch_thread: progress::thread,
            preparing_ceiling: None,
            now: Instant::now,
        }
    }

    /// Run it, until `stop` is set or the limit passes. Whatever it answers,
    /// what it started is dead and what it wrote is gone, unless it says so.
    pub fn run(&self, stop: &AtomicBool) -> Report {
        let began = Instant::now();
        let mut progress = Progress::default();
        let ended = self.rehearse(stop, &mut progress);
        let end = Instant::now();
        let after = progress.steps.iter().skip(1).map(|(_, at)| *at);
        let steps: Vec<Timing> = progress
            .steps
            .iter()
            .zip(after.chain([ended.at.unwrap_or(end)]))
            .map(|((step, from), to)| Timing {
                step: *step,
                ms: ms(to.saturating_duration_since(*from)),
            })
            .collect();
        Report {
            passed: ended.failure.is_none(),
            failure: ended.failure,
            total_ms: ms(end - began),
            migration_ms: steps
                .iter()
                .find(|timing| timing.step == Step::Migrate)
                .map(|timing| timing.ms),
            steps,
            backup: progress.backup,
        }
    }

    /// Whatever touches a disk runs on a thread of its own, so that one that
    /// stalls holds back neither the limit nor a stop.
    fn rehearse(&self, stop: &AtomicBool, progress: &mut Progress) -> Ended {
        let backup = Arc::new(Mutex::new(None));
        let (job, found) = (self.clone(), backup.clone());
        let late = self.remove;
        let worker = Arc::new(AtomicI32::new(0));
        let known = worker.clone();
        let preparing = aside(
            move || {
                known.store(progress::this_thread(), Ordering::SeqCst);
                job.prepare(&found)
            },
            move |ready| {
                if let Ok(mut ready) = ready {
                    kill_group(&ready.start);
                    let _ = ready.start.wait();
                    let _ = late(&ready.dir);
                }
            },
        );
        let mut patience = Patience::new(self.limit, (self.now)());
        if let Some(ceiling) = self.preparing_ceiling {
            patience = patience.with_ceiling(ceiling);
        }
        let prepared = loop {
            match preparing.recv_timeout(POLL) {
                Ok(prepared) => break prepared,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    break Err(Failure::new(Reason::Setup, "the preparation broke off"));
                }
            }
            if let Some(failure) = self.watch(
                &mut patience,
                stop,
                worker.load(Ordering::SeqCst),
                "while the start was prepared",
            ) {
                break Err(failure);
            }
        };
        progress.backup = backup
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Ready { start, dir, lock } = match prepared {
            Ok(ready) => ready,
            Err(failure) => return Ended::before(failure),
        };
        let failure = self.supervise(start, stop, progress);
        let at = Some(Instant::now());
        let failure = self.tidy(dir, lock, failure, stop);
        Ended { failure, at }
    }

    /// Remove the directory, then let go of the lock. The limit and a stop
    /// hold here too: once the rehearsal is over, there is [`Self::grace`].
    fn tidy(
        &self,
        dir: PathBuf,
        lock: std::fs::File,
        mut failure: Option<Failure>,
        stop: &AtomicBool,
    ) -> Option<Failure> {
        let (remove, gone) = (self.remove, dir.clone());
        let worker = Arc::new(AtomicI32::new(0));
        let known = worker.clone();
        let removing = aside(
            move || {
                known.store(progress::this_thread(), Ordering::SeqCst);
                let removed = remove(&gone);
                drop(lock);
                removed
            },
            |_| (),
        );
        let mut patience = Patience::new(self.limit, (self.now)());
        let mut until = failure.as_ref().map(|_| Instant::now() + self.grace);
        let removed = loop {
            match removing.recv_timeout(POLL) {
                Ok(removed) => break removed.map_err(|error| error.to_string()),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break Err("it broke off".to_string()),
            }
            if until.is_none()
                && let Some(cut) = self.watch(
                    &mut patience,
                    stop,
                    worker.load(Ordering::SeqCst),
                    "during the clean-up",
                )
            {
                failure = Some(cut);
                until = Some(Instant::now() + self.grace);
            }
            if until.is_some_and(|until| Instant::now() >= until) {
                break Err("the disk does not answer".to_string());
            }
        };
        let Err(why) = removed else {
            return failure;
        };
        let left = format!("{} was not removed: {why}", dir.display());
        let detail = match failure {
            Some(first) => format!("{}; {left}", first.detail),
            None => left,
        };
        Some(Failure::new(Reason::Setup, detail))
    }

    /// The failure of a rehearsal ended by its limit or a stop.
    fn cut_off(&self, reason: Reason, during: &str) -> Failure {
        let detail = match reason {
            Reason::Stopped => format!("the rehearsal was stopped {during}"),
            _ => format!("the limit of {} s passed {during}", self.limit.as_secs()),
        };
        Failure::new(reason, detail)
    }

    /// What ends a step of this rehearsal's own work on thread `tid`, if
    /// anything: a stop, or that thread stopped moving or ran past its
    /// ceiling.
    fn watch(
        &self,
        patience: &mut Patience,
        stop: &AtomicBool,
        tid: i32,
        during: &str,
    ) -> Option<Failure> {
        if stop.load(Ordering::SeqCst) {
            return Some(self.cut_off(Reason::Stopped, during));
        }
        let pid = std::process::id() as i32;
        let over = patience.over((self.now)(), || (self.watch_thread)(pid, tid));
        over.map(|over| self.stuck_off(over, during, patience))
    }

    /// The failure of work that stopped moving, or ran past its ceiling, with
    /// the last reading its watch took.
    fn stuck_off(&self, over: Over, during: &str, patience: &Patience) -> Failure {
        let why = match over {
            Over::Stalled => format!("no progress for {} s {during}", self.limit.as_secs()),
            Over::TooLong => format!(
                "the limit of {} s passed {during}",
                (self.limit * progress::CEILING_FACTOR).as_secs()
            ),
        };
        let last = patience.last();
        let detail = format!("{why}; last reading (id, count): {last:?}");
        Failure::new(Reason::TimedOut, detail)
    }

    /// Everything before the start: the lock, the copy to use, the space and
    /// the empty private directory. Ends with the start running, in a process
    /// group of its own.
    fn prepare(&self, found: &Mutex<Option<Backup>>) -> Result<Ready, Failure> {
        let setup = |what: &str, error| Failure::io(Reason::Setup, what, &error);
        let path = std::path::absolute(&self.config).map_err(|e| setup("the config's path", e))?;
        let config = Config::load(&path).map_err(|e| Failure::new(Reason::Config, e))?;
        let beside = config.database.parent().unwrap_or(Path::new("/"));
        let lock = lock(beside)?;
        let dir = beside.join(DIR);
        (self.remove)(&dir).map_err(|e| setup("removing an earlier rehearsal's directory", e))?;

        let backups = &config.service.backup_dir;
        let (name, taken) = newest(backups)?;
        *found.lock().unwrap_or_else(PoisonError::into_inner) = Some(Backup {
            name: name.clone(),
            age_ms: SystemClock.now().0.saturating_sub(taken),
        });
        let copy = backups.join(&name);
        let size = child::unpacked_size(&copy)
            .map_err(|e| Failure::io(Reason::BadBackup, &format!("the backup {name}"), &e))?;
        let need = size.saturating_mul(SPACE);
        let free = (self.free)(beside).ok_or_else(|| {
            let what = format!("the free space of {} cannot be read", beside.display());
            Failure::new(Reason::Setup, what)
        })?;
        if free < need {
            let what = format!(
                "a rehearsal of {name} needs {} MB free on the store's disk, which has {} MB",
                need.div_ceil(1_000_000),
                free / 1_000_000
            );
            return Err(Failure::new(Reason::NoSpace, what));
        }
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| setup("making the rehearsal's directory", e))?;

        let mut order = Command::new(&self.yardd);
        order
            .arg(CHILD_ARG)
            .arg("--config")
            .arg(&path)
            .arg("--backup")
            .arg(&copy)
            .arg("--size")
            .arg(size.to_string())
            .current_dir(&dir)
            // SQLite's and every other temporary file hold the store's data.
            .env("SQLITE_TMPDIR", &dir)
            .env("TMPDIR", &dir)
            // Held open: the start ends itself when this process is gone.
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .process_group(0);
        if self.accept_pipeline_parks {
            order.arg("--accept-pipeline-parks");
        }
        match order.spawn() {
            Ok(start) => Ok(Ready { start, dir, lock }),
            Err(error) => {
                let _ = (self.remove)(&dir);
                Err(setup("starting the build", error))
            }
        }
    }

    /// Read the lines of the start and end its group. When this returns,
    /// nothing of the group runs, unless the failure says so. `None` when it
    /// passed. The start ends when it stops moving for [`Self::limit`], or runs
    /// past its ceiling; see [`progress`].
    fn supervise(
        &self,
        mut start: Child,
        stop: &AtomicBool,
        progress: &mut Progress,
    ) -> Option<Failure> {
        let (said, lines) = mpsc::channel();
        let reader = start.stdout.take().map(|out| {
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if let Ok(line) = serde_json::from_str::<Line>(&line) {
                        let _ = said.send((line, Instant::now()));
                    }
                }
            })
        });

        let mut answer = None;
        let mut hear = |(line, at), progress: &mut Progress| match line {
            Line::Step(step) => progress.steps.push((step, at)),
            Line::Failed(failure) => answer = Some(Some(failure)),
            Line::Passed => answer = Some(None),
        };
        let mut patience = Patience::new(self.limit, (self.now)());
        let mut over = None;
        let cut = loop {
            if stop.load(Ordering::SeqCst) {
                break Some(Reason::Stopped);
            }
            let root = start.id() as i32;
            over = patience.over((self.now)(), || progress::tree(root, false));
            if over.is_some() {
                break Some(Reason::TimedOut);
            }
            match lines.recv_timeout(POLL) {
                Ok(said) => {
                    hear(said, progress);
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(POLL),
            }
            if !matches!(start.try_wait(), Ok(None)) {
                break None;
            }
        };
        kill_group(&start);
        // Its output ends with the group. A process the disk holds may stay.
        let until = Instant::now() + self.grace;
        let status = loop {
            let status = start.try_wait();
            let read = reader.as_ref().is_none_or(|reader| reader.is_finished());
            if (read && !matches!(status, Ok(None))) || Instant::now() >= until {
                break status;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        lines.try_iter().for_each(|said| hear(said, progress));

        let during = match progress.steps.last() {
            Some((step, _)) => format!("during {}", step.name()),
            None => "before its first step".to_string(),
        };
        let failure = match (cut, answer) {
            (Some(_), _) if over.is_some() => {
                over.map(|over| self.stuck_off(over, &during, &patience))
            }
            (Some(reason), _) => Some(self.cut_off(reason, &during)),
            (None, Some(answer)) => answer,
            (None, None) => {
                let how = match &status {
                    Ok(Some(status)) => status.to_string(),
                    Ok(None) => "it does not end".to_string(),
                    Err(error) => error.to_string(),
                };
                let what = format!("the start ended {during} without an answer: {how}");
                Some(Failure::new(Reason::Crashed, what))
            }
        };
        match (failure, status) {
            (Some(first), Ok(None)) => Some(Failure::new(
                first.reason,
                format!("{}; its process, though killed, still runs", first.detail),
            )),
            (failure, _) => failure,
        }
    }
}

/// Run `work` on a thread of its own. When its result comes after the
/// receiver was dropped, `late` is given it.
fn aside<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    late: impl FnOnce(T) + Send + 'static,
) -> Receiver<T> {
    // No buffer: a result is taken or comes back, never left in between.
    let (done, result) = mpsc::sync_channel(0);
    std::thread::spawn(move || {
        if let Err(mpsc::SendError(unwanted)) = done.send(work()) {
            late(unwanted);
        }
    });
    result
}

/// Kill the process group `start` leads.
fn kill_group(start: &Child) {
    // SAFETY: kill has no memory effects; the group is the child's own.
    unsafe { libc::kill(-(start.id() as libc::pid_t), libc::SIGKILL) };
}

/// How a rehearsal ended, and when its last step did.
struct Ended {
    failure: Option<Failure>,
    at: Option<Instant>,
}

impl Ended {
    fn before(failure: Failure) -> Ended {
        Ended {
            failure: Some(failure),
            at: None,
        }
    }
}

fn ms(span: Duration) -> u64 {
    u64::try_from(span.as_millis()).unwrap_or(u64::MAX)
}

/// Hold the store's directory against another rehearsal: a lock on the
/// directory itself, which leaves no file.
fn lock(dir: &Path) -> Result<std::fs::File, Failure> {
    let what = "locking the store's directory";
    let file = std::fs::File::open(dir).map_err(|e| Failure::io(Reason::Setup, what, &e))?;
    // SAFETY: flock is called on a descriptor `file` keeps open.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(file);
    }
    let error = std::io::Error::last_os_error();
    Err(match error.kind() {
        std::io::ErrorKind::WouldBlock => {
            Failure::new(Reason::Busy, "another rehearsal runs on this store")
        }
        _ => Failure::io(Reason::Setup, what, &error),
    })
}

/// The newest whole hourly copy in `dir`, and the time in its name.
fn newest(dir: &Path) -> Result<(String, i64), Failure> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(Failure::io(Reason::Setup, "reading backup_dir", &error)),
    };
    entries
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let taken = crate::store::hourly_copy_time(&name)?;
            Some((name, taken))
        })
        .max_by_key(|(_, taken)| *taken)
        .ok_or_else(|| {
            let what = "backup_dir holds no hourly backup: make one with `yard backup now`";
            Failure::new(Reason::NoBackup, what)
        })
}

/// Remove a rehearsal's directory and all in it; none is fine. Tried again
/// for a moment, as a killed process may still be going.
fn remove(dir: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::remove_dir_all(dir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if tries < 20 => tries += 1,
            ended => return ended,
        }
        std::thread::sleep(POLL);
    }
}

/// Remove what a killed rehearsal left beside the store `database`, as `yardd`
/// starts. One that still runs holds the lock, and is left alone.
pub(crate) fn clear_left(database: &Path) {
    let beside = database.parent().unwrap_or(Path::new("/"));
    let dir = beside.join(DIR);
    if dir.symlink_metadata().is_err() {
        return;
    }
    let removed = match lock(beside) {
        Ok(_lock) => remove(&dir).map_err(|error| error.to_string()),
        Err(failure) if failure.reason == Reason::Busy => return,
        Err(failure) => Err(failure.detail),
    };
    // It costs space and nothing else, so the start goes on.
    if let Err(why) = removed {
        eprintln!("yardd: {} was not removed: {why}", dir.display());
    }
}

/// Set by a signal that ends the command.
static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_stop(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// `yardd rehearse`: run one and print its [`Report`]. Returns the exit code,
/// 0 or 1. A build without the command ends on its arguments instead, with 2
/// and nothing on stdout.
pub fn main(args: &[std::ffi::OsString]) -> u8 {
    let args = Args::parse_from([ARG.into()].iter().chain(args));
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: the handler only stores an atomic.
        unsafe { libc::signal(signal, on_stop as *const () as libc::sighandler_t) };
    }
    let report = match crate::store::own_binary() {
        Ok(yardd) => Rehearsal {
            accept_pipeline_parks: args.accept_pipeline_parks,
            ..Rehearsal::new(args.config, yardd)
        }
        .run(&STOP),
        Err(error) => Report {
            passed: false,
            failure: Some(Failure::io(Reason::Setup, "finding this binary", &error)),
            total_ms: 0,
            migration_ms: None,
            steps: Vec::new(),
            backup: None,
        },
    };
    let mut out = std::io::stdout();
    let printed = serde_json::to_writer(&mut out, &report)
        .map_err(std::io::Error::from)
        .and_then(|()| out.write_all(b"\n"));
    u8::from(!report.passed || printed.is_err())
}

/// Wait on the pipe the rehearsal holds and, when it closes, kill this
/// process and all it started: the rehearsal is gone and cannot.
fn die_with_the_rehearsal() {
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    // SAFETY: neither call has memory effects. Only a group of its own is
    // killed, never the shell of someone who ran the child by hand.
    unsafe {
        if libc::getpgrp() == libc::getpid() {
            libc::kill(0, libc::SIGKILL);
        }
    }
    std::process::exit(1);
}
