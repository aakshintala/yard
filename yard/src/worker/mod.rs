//! `yard worker`: serves `yardd`'s job calls for lanes on its host, through
//! its runner (`yard runner`, [`runner`]). It connects out to `yardd`,
//! registers with its host's token, and forwards each call to the runner on
//! its own thread. It starts no job, check or git command itself and opens
//! no file of a worktree or a job dir, so on the box the runner and every job
//! run as another user, who cannot read the worker's token (worker.md
//! section 7). See `docs/design/worker.md`.
//!
//! The worker opens one connection to the runner per connection to yardd and
//! closes it when that one drops, so a `launch` or `git` call does nothing
//! once the connection that carried it is gone. The runner takes the
//! ticket's lock and checks the fences of section 5; the worker keeps the
//! lease, which the runner and each job read and cannot write.
//!
//! Holds: `yard worker` and its messages with `yardd` (`protocol.rs`).
//!
//! Edit it for: The worker protocol; `docs/design/worker.md`.

mod logs;
pub mod protocol;
pub(crate) mod rotate;
pub mod runner;
pub(crate) mod tools;

mod calls;
mod config;
mod link;
mod serve;
mod update;

pub use config::{WorkerConfig, WorkerError, bare_root, key_kind, key_ticket};
use link::{Ending, Link, ask_yardd, fetch_token_from, stop_named};

/// In a launch's error: the job's tools version is gone and was not
/// installed again, so the job fails rather than run other tools.
pub const TOOLS_GONE_AGAIN: &str = "could not be installed again";

use std::fs;
use std::io::{BufRead, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::ports::PortError;
use crate::ports::git::live::LiveGit;
use protocol::{FILES, Message, RERUN_LOG};

// What `tests` reaches through `use super::*`.
#[cfg(test)]
use protocol::JobDirState;
#[cfg(test)]
use std::os::unix::net::UnixStream;
#[cfg(test)]
use std::sync::mpsc::{self, Sender};

/// Where the runner listens when the config names no `runner`.
pub(crate) const RUNNER_SOCKET: &str = "/run/yard-runner/runner.sock";

/// How often the worker sends a heartbeat.
pub(crate) const HEARTBEAT: Duration = Duration::from_secs(15);

/// How long the worker waits for a line from yardd before it drops the
/// connection and reconnects: three heartbeats with no ack.
pub(crate) const SILENCE: Duration = Duration::from_secs(45);

/// How often the worker reads its jobs' session logs for new events.
pub(crate) const LOG_EVERY: Duration = Duration::from_secs(2);

/// About how many bytes of events one `log.append` carries.
pub(crate) const LOG_BATCH: u64 = 1 << 20;

/// How long a `log.append` waits for its `log.next` before it is sent
/// again: a reply lost on a connection that dropped.
pub(crate) const LOG_ANSWER: Duration = Duration::from_secs(30);

/// The first pause before a reconnect, doubled after each failed attempt up
/// to [`BACKOFF_MAX`].
pub(crate) const BACKOFF_MIN: Duration = Duration::from_secs(1);
pub(crate) const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// The pause after `last`, from `min` doubling to `max`: a connection
/// that registered resets it.
pub(crate) fn backoff(last: Option<Duration>, min: Duration, max: Duration) -> Duration {
    last.map_or(min, |last| (last * 2).min(max))
}

/// Milliseconds since the epoch at `at`.
fn epoch_ms(at: SystemTime) -> u128 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis())
}

/// The reload trigger of the process's worker, which `SIGHUP` raises. Each
/// [`Worker`] has its own, so workers sharing a process (tests) never take
/// each other's.
static HUP: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();

extern "C" fn on_hup(_: libc::c_int) {
    if let Some(hup) = HUP.get() {
        hup.store(true, Ordering::SeqCst);
    }
}

/// Whether `path` is a git clone: a work tree with a `.git`, or a bare repo.
fn is_clone(path: &Path) -> bool {
    path.join(".git").exists() || (path.join("HEAD").is_file() && path.join("objects").is_dir())
}

/// The `owner/name` of each clone under `clones`: each `<owner>/<name>` dir
/// that is a git clone.
pub(crate) fn repos(clones: &Path) -> Vec<String> {
    let dirs = |path: &Path| -> Vec<(String, PathBuf)> {
        let Ok(entries) = fs::read_dir(path) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| Some((entry.file_name().to_str()?.to_string(), entry.path())))
            .collect()
    };
    let mut repos: Vec<String> = dirs(clones)
        .into_iter()
        .flat_map(|(owner, path)| {
            dirs(&path)
                .into_iter()
                // One half made or half removed is not a clone to work in.
                .filter(|(name, _)| !name.contains(crate::ports::git::live::clones::UNFINISHED))
                .filter(|(_, clone)| is_clone(clone))
                .map(move |(name, _)| format!("{owner}/{name}"))
        })
        .collect();
    repos.sort();
    repos
}

/// The ceilings and `only_marked` a worker's `capacity` sends, and the
/// CPU ceiling and build threads, which a `SIGHUP` rereads with them.
#[derive(Debug, Clone, Copy)]
struct Ceiling {
    lanes: Option<u32>,
    builds: Option<u32>,
    jobs: Option<u32>,
    only_marked: bool,
    max_cpu_pressure: Option<u32>,
    build_threads: Option<u32>,
}

impl Ceiling {
    fn of(config: &WorkerConfig) -> Ceiling {
        Ceiling {
            lanes: config.lanes,
            builds: config.builds,
            jobs: config.jobs,
            only_marked: config.only_marked,
            max_cpu_pressure: config.max_cpu_pressure,
            build_threads: config.build_threads,
        }
    }
}

/// The order messages to one job were taken in: each waits its turn to be
/// written to the job's supervisor, so the session is given them as they
/// came (`docs/design/harness.md` section 2).
#[derive(Default)]
struct SendOrder {
    /// Per job key: tickets issued, and tickets written.
    jobs: Mutex<std::collections::HashMap<String, (u64, u64)>>,
    turn: std::sync::Condvar,
}

impl SendOrder {
    fn lock(&self) -> MutexGuard<'_, std::collections::HashMap<String, (u64, u64)>> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next ticket for `key`; call in the order messages arrive.
    fn ticket(&self, key: &str) -> u64 {
        let mut jobs = self.lock();
        let entry = jobs.entry(key.to_string()).or_default();
        entry.0 += 1;
        entry.0 - 1
    }

    /// Block until it is `ticket`'s turn for `key`.
    fn wait(&self, key: &str, ticket: u64) {
        let mut jobs = self.lock();
        while jobs.get(key).is_some_and(|(_, served)| *served != ticket) {
            jobs = self.turn.wait(jobs).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// `ticket` is written: the next one's turn.
    fn done(&self, key: &str) {
        let mut jobs = self.lock();
        if let Some(entry) = jobs.get_mut(key) {
            entry.1 += 1;
            if entry.0 == entry.1 {
                jobs.remove(key);
            }
        }
        self.turn.notify_all();
    }
}

/// One worker process: its config, token and which connection is live.
pub(crate) struct Worker {
    config: WorkerConfig,
    relay: calls::relay::Pending,
    sends: SendOrder,
    /// The file the config came from, reread on `SIGHUP`; none in tests.
    path: Option<PathBuf>,
    /// The ceilings and `only_marked` that `capacity` sends: the config's,
    /// as last read.
    ceiling: Mutex<Ceiling>,
    /// Raised by `SIGHUP`: the worker rereads its config's ceilings and sends
    /// a fresh `capacity`, at once or as its next connection's first.
    hup: Arc<AtomicBool>,
    /// The token the worker last registered with from `token_file`, or
    /// renamed there: what its pushes and the processes it starts use,
    /// never `<token_file>.next` before it is renamed.
    token: Mutex<String>,
    /// Pushes hold it while they use the token; a rotate takes it whole.
    gate: rotate::TokenGate,
    /// The last register with `.next` was refused as not proven: the next
    /// tries `token_file`, and the one after `.next` again.
    skip_next: AtomicBool,
    /// When the last rotate succeeded and was last tried, and whether one
    /// is under way.
    rotation: Mutex<Rotation>,
    /// How long after a rotate that ended in `registered` the worker
    /// rotates no more; a day but in tests.
    pub(crate) rotate_rest: Duration,
    /// The first pause after a rotate that failed, doubled after each that
    /// fails again up to [`BACKOFF_MAX`]; [`BACKOFF_MIN`] but in tests.
    pub(crate) rotate_pause: Duration,
    /// Tests: what asks yardd for the new token, and the steps made to fail.
    #[cfg(test)]
    pub(crate) rotate_with: Mutex<Option<RotateWith>>,
    #[cfg(test)]
    pub(crate) faults: Mutex<Vec<&'static str>>,
    /// Tests: how many steps a fault made fail, and a stop on `registered`
    /// held until a message comes.
    #[cfg(test)]
    pub(crate) fault_hits: AtomicU64,
    #[cfg(test)]
    pub(crate) stop_hold: Mutex<Option<mpsc::Receiver<()>>>,
    /// Tests: the token each push ran with.
    #[cfg(test)]
    pub(crate) pushed_with: Mutex<Vec<String>>,
    /// Tests: how many times a rotate was begun.
    #[cfg(test)]
    pub(crate) rotates_begun: AtomicU64,
    /// Tests: how many heartbeat acks were taken in.
    #[cfg(test)]
    pub(crate) acks_taken: AtomicU64,
    /// Completed session-log scans, for tests that need an observable look.
    #[cfg(test)]
    pub(crate) log_looks: AtomicU64,
    /// Held while an order for the update helper is carried out: the helper
    /// takes one request at a time.
    updating: Mutex<()>,
    /// The last order the helper never answered, until one is.
    unanswered: Mutex<Option<crate::update_helper::Answer>>,
    /// The version the worker registers with; [`protocol::VERSION`] but in
    /// tests.
    #[cfg(test)]
    pub(crate) version: Mutex<String>,
    /// The number of the live connection; 0 while none is.
    live: AtomicU64,
    connections: AtomicU64,
    /// The live connection's writer, by its number.
    writer: Mutex<Option<(u64, TcpStream)>>,
    /// Each `finished` for a job that ended while the connection was still
    /// registering: its `register` may have listed the job running, so it
    /// goes once the writer is in. Taken under `writer`'s lock, after it.
    unsent: Mutex<Vec<Message>>,
    /// The connection being registered, by its number, until it is the live
    /// one: a rotate that starts meanwhile hangs up on it.
    registering: Mutex<Option<(u64, TcpStream)>>,
    /// The runner link of the live connection: a push that waited out a
    /// rotate finds its own closed and takes this one.
    current_link: Mutex<Option<Arc<Link>>>,
    /// A directory sync after a rename failed: the next register syncs it
    /// before it serves.
    unsynced: AtomicBool,
    /// The number of the last connection yardd registered.
    registered: AtomicU64,
    /// Calls being answered on their own threads.
    in_flight: AtomicU64,
    /// yardd sent `restart`: [`Worker::run`] returns once the connection's
    /// calls have all answered, and [`cli`] re-execs.
    restart: AtomicBool,
    /// How many times a restart's drain found a call still in flight and
    /// waited: what a test reads to know the drain is at its boundary.
    drain_waits: AtomicU64,
    /// The `lease_secs` of the latest `registered`.
    lease_secs: AtomicU64,
    /// When each heartbeat of the live connection was sent, by `seq`: its
    /// ack renews the lease from that time.
    beats: Mutex<std::collections::HashMap<u64, SystemTime>>,
    /// Each job's session log as sent on the live connection, by key.
    logs: Mutex<std::collections::HashMap<String, logs::LogCursor>>,
    /// How often the session logs are read; [`LOG_EVERY`] but in tests.
    pub(crate) log_every: Duration,
    /// How often a heartbeat goes out, and how long a silent yardd is
    /// waited for; [`HEARTBEAT`] and [`SILENCE`] but in tests.
    pub(crate) heartbeat: Duration,
    pub(crate) silence: Duration,
    /// The first pause before a reconnect or a rotate tried again, and
    /// the most it doubles to; [`BACKOFF_MIN`] and [`BACKOFF_MAX`] but in
    /// tests.
    pub(crate) backoff_min: Duration,
    pub(crate) backoff_max: Duration,
    /// Whether this one-user host has said, once, that its jobs can change
    /// their tools.
    warned: AtomicBool,
    /// Held shared by each call that picks a tools version for a job (a
    /// `launch`, a `retool`), and exclusively by the GC from the moment it
    /// lists the jobs until it has removed what none names, so a version
    /// the GC found unused is not taken by a job started meanwhile.
    tools_gate: std::sync::RwLock<()>,
    /// The jobs this worker has sent `finished` for, held while a
    /// `finished` or a heartbeat is sent, so no heartbeat sent after a
    /// job's `finished` counts it (`docs/design/worker.md` section 2).
    finished: Mutex<Finished>,
    /// Held by a heartbeat from its read of the jobs to its send, so no
    /// older heartbeat, of a connection since replaced, is in flight when a
    /// newer one lets a finished job go.
    beat_gate: Mutex<()>,
    /// Tests: treat the runner as another user, as on the box.
    #[cfg(test)]
    pub(crate) pretend_split: AtomicBool,
    /// Tests: the next heartbeat whose jobs read counts a running job says
    /// so on the first sender and waits on the receiver before it is sent.
    #[cfg(test)]
    pub(crate) hold_beat: Mutex<Option<(Sender<()>, mpsc::Receiver<()>)>>,
}

/// The jobs a worker has sent `finished` for, each with the number of
/// `finished` it was: a heartbeat whose read of the jobs began after that
/// number and found the job no longer running lets it go, as it can never
/// run again.
#[derive(Default)]
struct Finished {
    count: u64,
    keys: std::collections::HashMap<String, u64>,
}

/// Where the worker stands with rotating its token.
#[derive(Debug, Default)]
struct Rotation {
    /// When a register with a rotated token was last answered `registered`.
    succeeded: Option<Instant>,
    /// When the last rotate that did not get that far failed, and the pause
    /// before the next, from [`Worker::rotate_pause`].
    failed: Option<(Instant, Duration)>,
    busy: bool,
    /// A rotate got its new token and is writing `.next` or has hung up, and
    /// the register that follows has not been answered yet: an ack still read from the old connection
    /// meanwhile, with the old token's expiry, begins no other rotate.
    registering: bool,
}

/// Tests: asks yardd to rotate the token given, and returns the new one.
#[cfg(test)]
pub(crate) type RotateWith = Box<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// How long after a rotate that ended in `registered` the worker rotates no
/// more.
pub(crate) const ROTATE_REST: Duration = Duration::from_secs(24 * 60 * 60);

/// Create the file `path` holding `contents`, and its missing directories,
/// then sync the
/// file and every directory above it, so the file survives a crash whichever
/// of those directories were just made, here or by an earlier call such as
/// [`ticket_lock`]. Returns the directories synced, innermost first.
pub(crate) fn write_tombstone(path: &Path, contents: &[u8]) -> std::io::Result<Vec<PathBuf>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::File::create(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    let mut synced = Vec::new();
    for dir in path.ancestors().skip(1) {
        if dir.as_os_str().is_empty() {
            break;
        }
        fs::File::open(dir)?.sync_all()?;
        synced.push(dir.to_path_buf());
    }
    Ok(synced)
}

/// Where the job file `name`, one of [`FILES`], of the job under `key` is.
pub(crate) fn job_file(state: &Path, key: &str, name: &str) -> Option<PathBuf> {
    let key = &files_key(state, key);
    let path = match name {
        "base/stdout" => state.join(format!("{key}-base")).join("stdout"),
        RERUN_LOG => rerun_log(state, key),
        name if FILES.contains(&name) => state.join(key).join(name),
        _ => return None,
    };
    if matches!(name, "stdout" | RERUN_LOG) {
        let combined = path.with_file_name(crate::ports::job_runner::live::MACHINE_LOG);
        if combined.is_file() {
            return Some(combined);
        }
    }
    Some(path)
}

/// The log of the rerun of the check whose files are under `key`.
fn rerun_log(state: &Path, key: &str) -> PathBuf {
    let suffix = crate::ports::job_runner::live::RERUN_SUFFIX;
    state.join(format!("{key}{suffix}")).join("stdout")
}

/// The key whose job dir holds the files of the job under `key`: the test
/// job's once a split check started it, since the check's result is its
/// test job's (D-874-1), and `key` itself otherwise.
pub(crate) fn files_key(state: &Path, key: &str) -> String {
    let test = crate::ports::job_runner::split::test_key(key);
    match state.join(&test).join("lock").exists() {
        true => test,
        false => key.to_string(),
    }
}

/// The lock file of `ticket` under the worker's state root.
pub(crate) fn ticket_lock(state: &Path, ticket: &str) -> Result<fs::File, PortError> {
    let dir = state.join(".locks");
    fs::create_dir_all(&dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
    let path = dir.join(ticket);
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| failed(format!("{}: {e}", path.display())))
}

pub(crate) fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "job_runner",
        message,
    }
}

/// Read one message; `None` at the end of the stream.
pub fn read(reader: &mut impl BufRead) -> std::io::Result<Option<Message>> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    serde_json::from_str(&line)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[derive(Debug, clap::Parser)]
#[command(
    name = "yard worker",
    bin_name = "yard worker",
    about = "Serve yardd's job calls for lanes on this host"
)]
struct Args {
    /// The worker config file.
    #[arg(long, env = "YARD_WORKER_CONFIG")]
    config: PathBuf,
}

/// `yard worker [--config <file>]`: load the config and serve until killed.
/// `args` starts with `worker`.
pub fn cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<(), WorkerError> {
    let args = <Args as clap::Parser>::parse_from(args);
    let version = std::process::Command::new("git")
        .arg("--version")
        .output()
        .map_err(|e| WorkerError::Git(format!("git --version: {e}")))?;
    git_new_enough(&String::from_utf8_lossy(&version.stdout)).map_err(WorkerError::Git)?;
    let config = WorkerConfig::load(&args.config)?;
    LiveGit::new(&config.clones, &config.worktrees)
        .check_host_identity()
        .map_err(|e| WorkerError::Git(e.to_string()))?;
    let mut worker = Worker::new(config)?;
    worker.path = Some(args.config);
    let _ = HUP.set(worker.hup.clone());
    // SAFETY: the handler only stores to an atomic.
    unsafe { libc::signal(libc::SIGHUP, on_hup as *const () as libc::sighandler_t) };
    Arc::new(worker).run()?;
    // yardd sent `restart`: the same binary with the same argv, which
    // carries nothing yardd sent. Jobs run in their own sessions and outlive
    // this process (worker.md, section 5).
    use std::os::unix::process::CommandExt;
    let mut argv = std::env::args_os();
    let program = argv.next().unwrap_or_default();
    Err(WorkerError::Restart(
        std::process::Command::new(program).args(argv).exec(),
    ))
}

/// The warnings a worker logs at startup about its own `worker.toml`: the
/// notes `yard doctor --worker` gives for it, in the same words, such as a
/// `clear_below_gb` under the lanes disk's `min_free_gb` (t-560, D-560-1).
/// The config loads and the worker starts either way.
pub(crate) fn start_notes(config: &WorkerConfig) -> Vec<String> {
    crate::cli::doctor::worker_checks(config)
        .into_iter()
        .filter_map(|check| check.note)
        .collect()
}

/// Write each of [`start_notes`] to `out` as a `yard worker: <note>` line;
/// `Worker::run` calls it with stderr before its first connection.
pub(crate) fn log_start_notes(config: &WorkerConfig, out: &mut impl Write) {
    for note in start_notes(config) {
        let _ = writeln!(out, "yard worker: {note}");
    }
}

/// The oldest git a worker runs on: `git merge-tree --write-tree` reads
/// `merge.*` config from 2.40 on, so its merge is the one `git merge` makes.
pub(crate) const GIT_MIN: (u32, u32) = (2, 40);

/// Whether `version`, the output of `git --version`, is [`GIT_MIN`] or later.
pub(crate) fn git_new_enough(version: &str) -> Result<(), String> {
    let number = version.split_whitespace().nth(2).unwrap_or_default();
    let mut parts = number.split('.').map(|part| part.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(major), Some(minor)) if (major, minor) >= GIT_MIN => Ok(()),
        _ => Err(format!(
            "a worker needs git {}.{} or later; found {:?}",
            GIT_MIN.0,
            GIT_MIN.1,
            version.trim()
        )),
    }
}

#[cfg(test)]
pub(crate) mod tests;
