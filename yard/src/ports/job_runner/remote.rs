//! The job runner for a host whose jobs run in its worker (`yard worker`):
//! each call goes over the worker's connection. Policy stays here: the
//! in-process [`LiveJobRunner`] picks the model and fills the brief
//! ([`LiveJobRunner::prepare`]); the worker launches the resulting order.

use crate::StoreConfig;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::live::{LiveJobRunner, Order, ReviewOrder, check_key, job_log};
use super::{
    JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState, NO_CHECK_LOG, Pick,
    SessionStop, UNSENT_CHECK_LOG, check_log_line,
};
use crate::ports::PortError;
use crate::store::{REVIEW_WORKER, ReceiptAnswer, Store};
use crate::types::{CommitSha, TicketId};
use crate::worker::key_kind;
use crate::worker::protocol::{
    Ended, FILES, Fetched, JobFile, JobTools, Message, TestCall, ToolsAt,
};

mod finished;

use finished::Finished;

const PORT: &str = "job_runner";

/// The most of a job file `yardd` keeps: the last 64 MiB.
pub(crate) const KEEP: u64 = 64 << 20;
/// The bytes one `fetch` asks for.
const CHUNK: u64 = 1 << 20;

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: PORT,
        message,
    }
}

/// One worker's connection, as `yardd` holds it.
pub struct Connection {
    pub(crate) host: String,
    writer: Mutex<TcpStream>,
    next: AtomicU64,
    alive: AtomicBool,
    /// Calls waiting on their reply, by id.
    pending: Mutex<HashMap<u64, Sender<Message>>>,
    /// Recent completion notifications, by key; full results stay on the worker.
    finished: Mutex<Finished>,
    changed: Condvar,
    /// The host's own ceiling from its latest `capacity`; `None` until one
    /// arrives.
    capacity: Mutex<Option<Capacity>>,
    /// What the worker said of its tools.
    tools: Mutex<HostTools>,
    /// The version the worker's `register` gave; empty until set.
    version: Mutex<String>,
    /// `tools_ok` and `tools_failed` not yet read by the deployer.
    answers: Mutex<Vec<Message>>,
    /// The `launch`, `find` and `result` calls waiting on their reply, by id,
    /// with the key each names: on the review worker's connection their
    /// answers are what a job's receipt is written from.
    asked: Mutex<HashMap<u64, (ReceiptAnswer, String)>>,
    /// Held while a line from the worker is taken or an order is written,
    /// and by [`Workers::revoking`] around a revoke's commit: what is in
    /// flight is whole before the commit, and nothing starts until the
    /// connection that holds a dead token is closed.
    gate: Mutex<()>,
    /// Whether the worker's token is still live; `None` checks nothing.
    token_live: Mutex<Option<TokenLive>>,
    /// Whether the worker registered while a deploy was not confirmed, so
    /// nothing was done for the jobs it listed: [`Workers::close_deferred`]
    /// closes the connection once the deploy ends.
    deferred: AtomicBool,
}

/// Whether a connection's token is still live (identities.md, amendment
/// 2026-12-06): read from the store at each line and each order.
pub(crate) type TokenLive = Arc<dyn Fn() -> bool + Send + Sync>;

/// A worker's tools (`docs/design/worker.md`, section 9): whether it keeps
/// versions, the newest it holds, and the deploy last sent to it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HostTools {
    pub(crate) pinned: bool,
    pub(crate) at: Option<ToolsAt>,
    pub(crate) sent: Option<u64>,
}

/// A worker's `capacity`: its ceilings (`None` is none) and the repos it
/// has clones of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Capacity {
    pub(crate) lanes: Option<u32>,
    pub(crate) builds: Option<u32>,
    /// The most model jobs at once (worker.md section 6a).
    pub(crate) jobs: Option<u32>,
    pub(crate) repos: Vec<String>,
    /// The host takes only tickets marked for it (identities.md section 3).
    pub(crate) only_marked: bool,
    /// The harnesses the host runs no job on.
    pub(crate) refuse_harness: Vec<String>,
    /// The host's `worker.toml` `check_env`, as configured.
    pub(crate) check_env: Vec<String>,
    /// The `RUST_TEST_THREADS` each model job gets (worker.md section 6c),
    /// 0 for none; `None` from an older worker.
    pub(crate) test_threads: Option<u32>,
    /// The host's OS as the worker reports it (`mac`, `linux`); `None`
    /// from an older worker.
    pub(crate) os: Option<String>,
}

impl Connection {
    pub fn new(host: &str, writer: TcpStream) -> Connection {
        Connection {
            host: host.to_string(),
            writer: Mutex::new(writer),
            next: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            pending: Mutex::new(HashMap::new()),
            finished: Mutex::new(Finished::default()),
            changed: Condvar::new(),
            capacity: Mutex::new(None),
            tools: Mutex::new(HostTools::default()),
            version: Mutex::new(String::new()),
            answers: Mutex::new(Vec::new()),
            asked: Mutex::new(HashMap::new()),
            gate: Mutex::new(()),
            token_live: Mutex::new(None),
            deferred: AtomicBool::new(false),
        }
    }

    fn lock_asked(&self) -> MutexGuard<'_, HashMap<u64, (ReceiptAnswer, String)>> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the call `id`, still waiting on its reply, asked: a `launch`, a
    /// `find` or a `result`, and the key it named. `None` for any other call
    /// or none.
    pub(crate) fn asked(&self, id: u64) -> Option<(ReceiptAnswer, String)> {
        self.lock_asked().get(&id).cloned()
    }

    /// Check `live` before each line taken and each order sent from now on.
    pub(crate) fn set_token_check(&self, live: TokenLive) {
        *self
            .token_live
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(live);
    }

    /// Run `take` while the token is live, under the gate. A dead token
    /// closes the connection, after a `refused`, and nothing runs: `None`.
    /// A revoke takes this gate before it commits ([`Workers::revoking`]), so
    /// what `take` does is whole before the revoke commits, or does not
    /// start.
    pub(crate) fn gated<T>(&self, take: impl FnOnce() -> T) -> Option<T> {
        let _gate = self.hold();
        match self.closed_if_dead() {
            true => None,
            false => Some(take()),
        }
    }

    /// The gate, held: no line is taken and no order written meanwhile.
    fn hold(&self) -> MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Close the connection, after a `refused`, if its token is no longer
    /// live. The caller holds the gate.
    fn closed_if_dead(&self) -> bool {
        if !self.alive() {
            return true;
        }
        let check = self
            .token_live
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if !check.is_some_and(|live| !live()) {
            return false;
        }
        eprintln!(
            "yardd: closing {}'s connection: its token is no longer live",
            self.host
        );
        let _ = self.send(&Message::Refused {
            reason: "the worker's token is no longer live".to_string(),
            update: None,
        });
        self.close();
        true
    }

    /// Whether the gate is held now: a test's proof that a commit runs under
    /// it.
    #[cfg(test)]
    pub(crate) fn gate_held(&self) -> bool {
        self.gate.try_lock().is_err()
    }

    /// Keep the version the worker's `register` gave.
    pub fn set_version(&self, version: &str) {
        *self.version.lock().unwrap_or_else(PoisonError::into_inner) = version.to_string();
    }

    /// The version the worker's `register` gave, `None` before it is set.
    pub(crate) fn version(&self) -> Option<String> {
        let version = self.version.lock().unwrap_or_else(PoisonError::into_inner);
        (!version.is_empty()).then(|| version.clone())
    }

    /// The address the worker connected from, without its port.
    pub(crate) fn peer_ip(&self) -> Option<String> {
        let writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        writer.peer_addr().ok().map(|addr| addr.ip().to_string())
    }

    fn lock_tools(&self) -> MutexGuard<'_, HostTools> {
        self.tools.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the worker's `register` said of its tools.
    pub(crate) fn set_tools(&self, pinned: bool, at: Option<ToolsAt>) {
        let mut tools = self.lock_tools();
        tools.pinned = pinned;
        tools.at = at;
    }

    pub(crate) fn tools(&self) -> HostTools {
        self.lock_tools().clone()
    }

    /// Send deploy `n` of the tools repo `repo` at `sha`.
    pub(crate) fn send_tools(
        &self,
        repo: &str,
        sha: &str,
        n: u64,
        forbid: &[String],
    ) -> Result<(), PortError> {
        let tools = Message::Tools {
            sha: sha.to_string(),
            n,
            repo: repo.to_string(),
            forbid: forbid.to_vec(),
        };
        self.gated(|| self.send(&tools))
            .ok_or_else(|| self.gone())??;
        self.lock_tools().sent = Some(n);
        Ok(())
    }

    /// The `tools_ok` and `tools_failed` the worker sent since the last call.
    pub(crate) fn take_answers(&self) -> Vec<Message> {
        std::mem::take(&mut *self.answers.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The host's latest `capacity`, if it sent one.
    pub(crate) fn capacity(&self) -> Option<Capacity> {
        self.capacity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Leave what the `register` listed for the registration after this one.
    pub(crate) fn defer(&self) {
        self.deferred.store(true, Ordering::SeqCst);
    }

    /// Whether a `finished` about `key` was taken in.
    #[cfg(test)]
    pub(crate) fn has_finished(&self, key: &str) -> bool {
        self.lock_finished().contains_key(key)
    }

    fn lock_finished(&self) -> MutexGuard<'_, Finished> {
        self.finished.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_pending(&self) -> MutexGuard<'_, HashMap<u64, Sender<Message>>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send a line that needs no reply.
    pub(crate) fn send(&self, message: &Message) -> Result<(), PortError> {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        writer
            .write_all(message.line().as_bytes())
            .map_err(|e| failed(format!("worker {}: {e}", self.host)))
    }

    /// A fresh call id, for a call whose reply is read by hand.
    pub(crate) fn next_id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst)
    }

    /// Send the call `make` builds with a fresh id and wait for its reply.
    pub(crate) fn call(&self, make: impl FnOnce(u64) -> Message) -> Result<Message, PortError> {
        self.call_for(PORT, make)
    }

    /// [`Connection::call`] for `port`: its errors name that port.
    pub(crate) fn call_for(
        &self,
        port: &'static str,
        make: impl FnOnce(u64) -> Message,
    ) -> Result<Message, PortError> {
        self.call_until(port, None, make)
    }

    /// [`Connection::call_for`], given up once `limit` has passed with no
    /// reply. The worker is not told: it may still finish the call.
    pub(crate) fn call_within(
        &self,
        port: &'static str,
        limit: Duration,
        make: impl FnOnce(u64) -> Message,
    ) -> Result<Message, PortError> {
        self.call_until(port, Some(limit), make)
    }

    fn call_until(
        &self,
        port: &'static str,
        limit: Option<Duration>,
        make: impl FnOnce(u64) -> Message,
    ) -> Result<Message, PortError> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (sent, received) = mpsc::channel();
        let call = make(id);
        let asked = match &call {
            Message::Launch { key, .. } => Some((ReceiptAnswer::Started, key.clone())),
            Message::Find { key, .. } => Some((ReceiptAnswer::Find, key.clone())),
            Message::Result { key, .. } => Some((ReceiptAnswer::Result, key.clone())),
            _ => None,
        };
        if let Some(asked) = asked {
            self.lock_asked().insert(id, asked);
        }
        self.lock_pending().insert(id, sent);
        let forget = || {
            self.lock_pending().remove(&id);
            self.lock_asked().remove(&id);
        };
        if !self.alive() {
            forget();
            return Err(self.gone());
        }
        // A write that fails means the connection is broken; a dead token
        // closes it and nothing is written.
        if !matches!(self.gated(|| self.send(&call)), Some(Ok(()))) {
            forget();
            return Err(self.gone());
        }
        let reply = match limit {
            None => received.recv().map_err(|_| self.gone()),
            Some(limit) => received.recv_timeout(limit).map_err(|error| match error {
                mpsc::RecvTimeoutError::Disconnected => self.gone(),
                mpsc::RecvTimeoutError::Timeout => PortError::Failed {
                    port,
                    message: format!("no answer within {} s", limit.as_secs()),
                },
            }),
        };
        forget();
        match reply {
            Ok(Message::Error { error, .. }) => Err(error.into_port(port)),
            Ok(reply) => Ok(reply),
            Err(error) => Err(error),
        }
    }

    fn gone(&self) -> PortError {
        PortError::HostDown {
            host: self.host.clone(),
        }
    }

    /// Take in a line the worker sent.
    pub fn receive(&self, message: Message) {
        let id = match &message {
            Message::Started { id, .. } | Message::Reply { id, .. } | Message::Error { id, .. } => {
                *id
            }
            Message::Finished { key, ended } => {
                self.lock_finished().insert(key, ended);
                self.changed.notify_all();
                return;
            }
            Message::ToolsOk { n, version } => {
                let mut tools = self.lock_tools();
                if tools.at.as_ref().is_none_or(|at| at.n < *n) {
                    tools.at = Some(ToolsAt {
                        version: version.clone(),
                        n: *n,
                    });
                }
                drop(tools);
                let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
                answers.push(message.clone());
                return;
            }
            Message::ToolsFailed { .. } => {
                let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
                answers.push(message.clone());
                return;
            }
            Message::Capacity {
                lanes,
                builds,
                jobs,
                repos,
                only_marked,
                refuse_harness,
                check_env,
                test_threads,
                os,
                ..
            } => {
                let capacity = Capacity {
                    lanes: *lanes,
                    builds: *builds,
                    jobs: *jobs,
                    repos: repos.clone(),
                    only_marked: *only_marked,
                    refuse_harness: refuse_harness.clone(),
                    check_env: check_env.clone(),
                    test_threads: *test_threads,
                    os: os.clone(),
                };
                *self.capacity.lock().unwrap_or_else(PoisonError::into_inner) = Some(capacity);
                return;
            }
            _ => return,
        };
        if let Some(sent) = self.lock_pending().remove(&id) {
            let _ = sent.send(message);
        }
    }

    /// The connection dropped: every call in flight fails.
    pub fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        // A token check may own a store; release it when the link closes.
        *self
            .token_live
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        self.lock_pending().clear();
        self.lock_asked().clear();
        self.changed.notify_all();
        let writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writer.shutdown(std::net::Shutdown::Both);
    }

    /// Wait up to `timeout` for a `finished` about `key`.
    fn wait_finished(
        &self,
        key: &str,
        timeout: Duration,
        mut generation: u64,
    ) -> Result<Option<JobState>, PortError> {
        let until = Instant::now() + timeout;
        let mut finished = self.lock_finished();
        loop {
            if let Some(ended) = finished.get(key) {
                return Ok(Some(ended.state));
            }
            if !self.alive() {
                return Ok(None);
            }
            // An evicted notification is not evidence that a job still runs.
            // Ask without holding the mutex: receive delivers the reply.
            if finished.generation != generation {
                generation = finished.generation;
                drop(finished);
                match self.asked_ended(key) {
                    Ok(Some(ended)) => return Ok(Some(ended.state)),
                    Ok(None) => {}
                    Err(_) if !self.alive() => return Ok(None),
                    Err(error) => return Err(error),
                }
                finished = self.lock_finished();
                continue;
            }
            let now = Instant::now();
            if now >= until || !self.alive() {
                return Ok(None);
            }
            finished = self
                .changed
                .wait_timeout(finished, until - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// How the job ended, preserving a recent notification's advertised files.
    /// Review receipts must instead come from a fresh worker answer.
    /// Its `result` answer also carries the nonce and head a review job's
    /// receipt is written from, including a job that ended while yardd was down.
    fn ended(&self, key: &str) -> Result<Option<Ended>, PortError> {
        if self.host != REVIEW_WORKER
            && let Some(ended) = self.lock_finished().get(key).cloned()
        {
            return Ok(Some(ended));
        }
        self.asked_ended(key)
    }

    /// How the job ended, asked of its worker now: the files it has now,
    /// not those its `finished` listed.
    fn asked_ended(&self, key: &str) -> Result<Option<Ended>, PortError> {
        let check = key_kind(key) == Some(JobKind::Check);
        let key = key.to_string();
        match self.call(|id| Message::Result { id, key })? {
            Message::Reply { ok, .. } if ok.is_null() => Ok(None),
            Message::Reply { ok, .. } => match serde_json::from_value(ok) {
                Ok(ended) => Ok(Some(ended)),
                // Another build's worker may answer what this one cannot
                // read: a check then counts as lost and runs again (t-2330).
                Err(error) if check => {
                    eprintln!("yardd: a check's result from {}: {error}", self.host);
                    Ok(Some(Ended::lost_check()))
                }
                Err(error) => Err(failed(format!("a result: {error}"))),
            },
            other => Err(failed(format!("unexpected reply to result: {other:?}"))),
        }
    }
}

/// The live connections, by host.
pub struct Workers {
    by_host: Mutex<HashMap<String, Arc<Connection>>>,
    /// When each host's last connection dropped, in ms since the epoch;
    /// cleared when one connects.
    down: Mutex<HashMap<String, i64>>,
    /// When yardd last asked each host's worker to restart, in ms since the
    /// epoch; cleared when one connects.
    restarting: Mutex<HashMap<String, i64>>,
    /// Signalled when a connection is inserted.
    connected: Condvar,
    /// When yardd last answered each host's `register` or heartbeat, in ms
    /// since the epoch: the host's lease runs `worker_lease_secs` from it.
    acked: Mutex<HashMap<String, i64>>,
    /// When this run of yardd started, in ms since the epoch.
    started: i64,
    /// Held by a registration from the check that no worker is connected to
    /// its connection's insertion, and by `yard host forget` throughout.
    registration: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Whether `[tools]` is set: a host that keeps tools launches nothing
    /// until it holds a version.
    pinning: AtomicBool,
    /// The tools each job started through a worker runs with, by key.
    job_tools: Mutex<HashMap<String, JobTools>>,
    /// The address each host's worker last connected from, kept after it
    /// drops: a `yard wait` from there is on that host.
    addrs: Mutex<HashMap<String, String>>,
    /// When each host's live connection was inserted, in ms since the epoch.
    up: Mutex<HashMap<String, i64>>,
    /// What each host's worker last sent of itself in this run, kept after
    /// it drops: `worker` on `GET /api/system`.
    sent: Mutex<HashMap<String, WorkerSent>>,
    /// Each host's latest `split` in this run, kept after its worker drops:
    /// a stop while it is down reads it (worker.md section 5).
    split: Mutex<HashMap<String, bool>>,
    /// Where connect and disconnect times come from; the wall clock unless a
    /// test sets one.
    stamp: Mutex<Option<Arc<dyn Fn() -> i64 + Send + Sync>>>,
    /// Connections in their registration, not yet in `by_host`: a revoke
    /// reaches them too.
    registering_conns: Mutex<Vec<Arc<Connection>>>,
    /// Run once by the next registration after its token's use is recorded.
    #[cfg(test)]
    pub(crate) after_token_use: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// A worker's version, from its `register`, and its `test_threads`, from
/// its latest `capacity` (`None` until one gives it).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkerSent {
    pub version: String,
    pub threads: Option<u32>,
    /// The commit its `register` named (t-719); `None` where only the
    /// version is known.
    pub build: Option<String>,
    /// Why `yardd` refused its last `register`, once its token was proven:
    /// the host is not connected, and this says why.
    pub refused: Option<String>,
}

impl Default for Workers {
    fn default() -> Workers {
        Workers {
            by_host: Mutex::default(),
            down: Mutex::default(),
            restarting: Mutex::default(),
            connected: Condvar::new(),
            acked: Mutex::default(),
            started: now_ms(),
            registration: Mutex::default(),
            addrs: Mutex::default(),
            up: Mutex::default(),
            sent: Mutex::default(),
            split: Mutex::default(),
            #[cfg(test)]
            after_token_use: Mutex::default(),
            stamp: Mutex::new(None),
            pinning: AtomicBool::new(false),
            job_tools: Mutex::default(),
            registering_conns: Mutex::default(),
        }
    }
}

/// Keeps a connection in its registration where [`Workers::revoking`] finds
/// it, until dropped.
pub(crate) struct Registering<'a> {
    workers: &'a Workers,
    connection: Arc<Connection>,
}

impl Drop for Registering<'_> {
    fn drop(&mut self) {
        self.workers
            .lock_registering()
            .retain(|c| !Arc::ptr_eq(c, &self.connection));
    }
}

/// Milliseconds since the epoch, now.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

impl Workers {
    /// Take connect and disconnect times from `clock` (ms since the epoch).
    #[cfg(test)]
    pub(crate) fn set_clock(&self, clock: Arc<dyn Fn() -> i64 + Send + Sync>) {
        *self.stamp.lock().unwrap_or_else(PoisonError::into_inner) = Some(clock);
    }

    #[cfg(test)]
    pub(crate) fn pause_after_token_use(&self) {
        let pause = self.after_token_use.lock().unwrap().take();
        if let Some(pause) = pause {
            pause();
        }
    }

    fn stamp_now(&self) -> i64 {
        match &*self.stamp.lock().unwrap_or_else(PoisonError::into_inner) {
            Some(clock) => clock(),
            None => now_ms(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<Connection>>> {
        self.by_host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_down(&self) -> MutexGuard<'_, HashMap<String, i64>> {
        self.down.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// When `host`'s worker last disconnected, in ms since the epoch; `None`
    /// while connected or if it never connected in this run of yardd.
    pub(crate) fn down_since(&self, host: &str) -> Option<i64> {
        match self.get(host) {
            Some(_) => None,
            None => self.lock_down().get(host).copied(),
        }
    }

    fn lock_restarting(&self) -> MutexGuard<'_, HashMap<String, i64>> {
        self.restarting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Ask `host`'s worker to restart: whether the message went. Noted before
    /// it goes, so the drop it causes is already known as planned.
    pub(crate) fn restart(&self, host: &str) -> bool {
        let Some(connection) = self.get(host) else {
            return false;
        };
        self.lock_restarting()
            .insert(host.to_owned(), self.stamp_now());
        let sent = connection.send(&Message::Restart).is_ok();
        if !sent {
            self.lock_restarting().remove(host);
        }
        sent
    }

    /// When `host`'s worker was asked to restart, in ms since the epoch;
    /// `None` once it connected again.
    pub(crate) fn restarting_since(&self, host: &str) -> Option<i64> {
        self.lock_restarting().get(host).copied()
    }

    /// When `host`'s live connection was inserted, in ms since the epoch;
    /// `None` while it is not connected.
    pub(crate) fn connected_since(&self, host: &str) -> Option<i64> {
        self.get(host)?;
        self.up
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(host)
            .copied()
    }

    fn lock_sent(&self) -> MutexGuard<'_, HashMap<String, WorkerSent>> {
        self.sent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Note the version `host`'s worker gave in its `register`. A new
    /// registration is a new worker: the threads of the last one are dropped
    /// until this one sends its `capacity`.
    #[cfg(test)]
    pub(crate) fn note_version(&self, host: &str, version: &str) {
        self.note_sent(
            host,
            WorkerSent {
                version: version.to_string(),
                ..WorkerSent::default()
            },
        );
    }

    /// Note what `host`'s worker gave in its `register`, accepted or refused
    /// as `sent.refused` says. A refused worker's note never stands over a
    /// connected one's: that one is still what the host runs.
    pub fn note_sent(&self, host: &str, sent: WorkerSent) {
        if sent.refused.is_some() && self.get(host).is_some() {
            return;
        }
        self.lock_sent().insert(host.to_string(), sent);
    }

    /// `note_capacity` of `message`, if it is a `capacity` from `host`.
    pub(crate) fn heard(&self, host: &str, message: &Message) {
        if let Message::Capacity {
            test_threads,
            split,
            ..
        } = *message
        {
            self.note_capacity(host, test_threads, split);
        }
    }

    /// Note the `test_threads` and `split` of `host`'s worker's latest
    /// `capacity`.
    pub fn note_capacity(&self, host: &str, threads: Option<u32>, split: bool) {
        if let Some(entry) = self.lock_sent().get_mut(host) {
            entry.threads = threads;
        }
        self.split
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(host.to_string(), split);
    }

    /// The `split` of `host`'s worker's latest `capacity` in this run,
    /// connected or not: whether its jobs run as a user other than the
    /// worker's. `None` if none was heard.
    pub(crate) fn split(&self, host: &str) -> Option<bool> {
        self.split
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(host)
            .copied()
    }

    /// What `host`'s worker last sent of itself in this run, connected or
    /// not; `None` if it never registered.
    pub(crate) fn sent(&self, host: &str) -> Option<WorkerSent> {
        self.lock_sent().get(host).cloned()
    }

    /// The lock that orders a worker's registration (its stop list, its
    /// lease renewal, its connection's insertion) against `yard host forget`:
    /// whichever takes it first finishes before the other starts, so a forget
    /// never acts on a host whose worker is registering, and a registration
    /// never reads a host's tickets half-forgotten.
    pub(crate) fn registering(&self, host: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .registration
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        locks.entry(host.to_owned()).or_default().clone()
    }

    /// When this run of yardd started, in ms since the epoch.
    pub fn started(&self) -> i64 {
        self.started
    }

    /// Note that yardd just answered `host`'s `register` or heartbeat.
    pub(crate) fn ack(&self, host: &str) {
        self.acked_at(host, now_ms());
    }

    /// Note that yardd answered `host`'s worker at `at`, in ms since the
    /// epoch: a test sets a lease that has already ended.
    pub(crate) fn acked_at(&self, host: &str, at: i64) {
        let mut acked = self.acked.lock().unwrap_or_else(PoisonError::into_inner);
        acked.insert(host.to_string(), at);
    }

    /// When yardd last answered `host`'s worker in this run, in ms since
    /// the epoch.
    pub(crate) fn last_ack(&self, host: &str) -> Option<i64> {
        let acked = self.acked.lock().unwrap_or_else(PoisonError::into_inner);
        acked.get(host).copied()
    }

    /// Set whether `[tools]` is set.
    pub(crate) fn set_pinning(&self, pinning: bool) {
        self.pinning.store(pinning, Ordering::SeqCst);
    }

    pub(crate) fn pinning(&self) -> bool {
        self.pinning.load(Ordering::SeqCst)
    }

    /// Every live connection.
    pub(crate) fn connections(&self) -> Vec<Arc<Connection>> {
        self.lock()
            .values()
            .filter(|c| c.alive())
            .cloned()
            .collect()
    }

    fn lock_registering(&self) -> MutexGuard<'_, Vec<Arc<Connection>>> {
        self.registering_conns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Make `connection`, still in its registration, visible to
    /// [`Workers::revoking`] until the guard drops.
    pub(crate) fn register_pending(&self, connection: &Arc<Connection>) -> Registering<'_> {
        self.lock_registering().push(connection.clone());
        Registering {
            workers: self,
            connection: connection.clone(),
        }
    }

    /// Run `commit`, a change to tokens, with every connection's gate held,
    /// then close each connection whose token it killed before the gates are
    /// given up. A line or an order in flight is whole before `commit` runs,
    /// and nothing starts until the dead connection is closed: the effect of
    /// a line precedes a revoke that returns, or is not made
    /// (identities.md, amendment 2026-12-06).
    ///
    /// The list of connections in their registration is held from the
    /// snapshot to the close, so a registration cannot join between them:
    /// one that starts meanwhile waits, then checks its token after the
    /// commit, and one that started earlier is in the snapshot. Every
    /// connection is in that list from before its token is checked to the
    /// end of its registration, and the table is only inserted into from
    /// there.
    pub(crate) fn revoking<T>(&self, commit: impl FnOnce() -> T) -> T {
        let pending = self.lock_registering();
        let mut all = self.connections();
        for registering in pending.iter() {
            if !all.iter().any(|c| Arc::ptr_eq(c, registering)) {
                all.push(registering.clone());
            }
        }
        // One order for every revoke, so two never wait on each other.
        all.sort_by_key(|c| Arc::as_ptr(c) as usize);
        let gates: Vec<_> = all.iter().map(|c| c.hold()).collect();
        let done = commit();
        for connection in &all {
            connection.closed_if_dead();
        }
        drop(gates);
        drop(pending);
        done
    }

    fn lock_job_tools(&self) -> MutexGuard<'_, HashMap<String, JobTools>> {
        self.job_tools
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The address `host`'s worker last connected from, if one has in
    /// this run.
    pub(crate) fn addr(&self, host: &str) -> Option<String> {
        self.addrs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(host)
            .cloned()
    }

    pub fn get(&self, host: &str) -> Option<Arc<Connection>> {
        self.lock().get(host).filter(|c| c.alive()).cloned()
    }

    /// Close each connection whose worker registered while a deploy was not
    /// confirmed: the worker registers again within seconds, listing its jobs
    /// as they are then, and is taken as at any start of yardd
    /// (docs/design/worker.md, section 9a). Called once no deploy is
    /// unconfirmed.
    pub(crate) fn close_deferred(&self) {
        let deferred: Vec<Arc<Connection>> = self
            .lock()
            .values()
            .filter(|c| c.alive() && c.deferred.load(Ordering::SeqCst))
            .cloned()
            .collect();
        for connection in deferred {
            eprintln!(
                "yardd: closing {}'s connection: the deploy it registered in has ended",
                connection.host
            );
            connection.close();
        }
    }

    /// Hold `connection` as its host's; `false` when another live one is.
    pub fn insert(&self, connection: Arc<Connection>) -> bool {
        let mut by_host = self.lock();
        if by_host.get(&connection.host).is_some_and(|c| c.alive()) {
            return false;
        }
        self.lock_down().remove(&connection.host);
        self.lock_restarting().remove(&connection.host);
        self.up
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(connection.host.clone(), self.stamp_now());
        if let Some(addr) = connection.peer_ip() {
            self.addrs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(connection.host.clone(), addr);
        }
        by_host.insert(connection.host.clone(), connection);
        self.connected.notify_all();
        true
    }

    /// Wait up to `timeout` for a live connection to `host`: `true` once one
    /// is there.
    fn wait_connected(&self, host: &str, timeout: Duration) -> bool {
        let until = Instant::now() + timeout;
        let mut by_host = self.lock();
        loop {
            if by_host.get(host).is_some_and(|c| c.alive()) {
                return true;
            }
            let now = Instant::now();
            if now >= until {
                return false;
            }
            by_host = self
                .connected
                .wait_timeout(by_host, until - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Drop `connection`, if it is still its host's.
    /// Whether it was the host's live connection (and so went away now).
    pub fn remove(&self, connection: &Arc<Connection>) -> bool {
        connection.close();
        let mut by_host = self.lock();
        if by_host
            .get(&connection.host)
            .is_some_and(|held| Arc::ptr_eq(held, connection))
        {
            by_host.remove(&connection.host);
            self.lock_down()
                .insert(connection.host.clone(), self.stamp_now());
            return true;
        }
        false
    }
}

/// A ticket's lane token: `None` when it has no live claim to issue one
/// under, and an error when the store cannot be read or the token cannot be
/// issued, which stops the launch or git call it was for.
pub(crate) type LaneToken =
    Arc<dyn Fn(TicketId) -> Result<Option<String>, PortError> + Send + Sync>;

/// Makes the nonce of a launch to the review worker and keeps it on the job
/// row under the key with the head the order names, returning it
/// ([`Store::order_review`]).
pub(crate) type OrderReview =
    Arc<dyn Fn(&str, &CommitSha) -> Result<String, PortError> + Send + Sync>;

/// An [`OrderReview`] on the store the config names, opened for each call.
pub(crate) fn order_review_in(config: &crate::config::Config) -> OrderReview {
    let config = config.clone();
    Arc::new(move |key, head| {
        let store = Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock))
            .map_err(|error| failed(format!("ordering {key} from the review worker: {error}")))?;
        store
            .order_review(key, head)
            .map_err(|error| failed(format!("ordering {key} from the review worker: {error}")))
    })
}

/// A [`LaneToken`] that issues none.
pub fn no_lane_token() -> LaneToken {
    Arc::new(|_| Ok(None))
}

/// [`JobRunner`] over a host's worker connection.
pub struct RemoteJobRunner {
    pub workers: Arc<Workers>,
    pub host: String,
    /// The token each launch carries, for the job's `YARD_TOKEN`.
    pub lane_token: LaneToken,
    /// Picks models and fills briefs; never launches.
    pub policy: LiveJobRunner,
    /// For the review worker (identities.md ticket 6): the repo whose
    /// pushed head each order names, for its runner to fetch into a
    /// checkout of its own. `None` for a lane host's worker.
    pub review: Option<String>,
    /// For the review worker: makes each launch's nonce and keeps it on the
    /// job's row, after a `find` found no job and before the launch goes out
    /// (identities.md, the amendment of 2026-12-06). `None` sends no nonce,
    /// and no answer then matches a row.
    pub order_review: Option<OrderReview>,
    /// `[hosts.<name>] send_mid_run`: false answers every `send` `ended`
    /// without asking the worker, so a decision or a note reaches the next
    /// brief (`docs/design/harness.md` section 2, "The path").
    pub send_mid_run: bool,
}

/// Whether a job of `kind` is the review worker's once trust is on: a
/// review, behaviour or verify job.
pub(crate) fn reviews(kind: JobKind) -> bool {
    matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify)
}

/// The message of the refusal a [`ReviewRouter`] gives a launch whose caller
/// counted its slot on a route other than the one trust reads now.
pub(crate) const REROUTED: &str = "review trust changed while the job's slot was taken, so the job waits to be counted on its host";

/// A pass's jobs: review, behaviour and verify jobs go to the review worker
/// once review trust is on, every other job to the ticket's host.
///
/// The store decides each call, so a `trust-on` that runs during a pass takes
/// effect at its next launch with no drain: a new review or verify is sent to
/// the review worker, while a job started before it is found, waited on and
/// stopped where it runs (identities.md ticket 6, D-63-1).
pub(crate) struct ReviewRouter<'a, R = RemoteJobRunner> {
    pub(crate) lanes: &'a dyn JobRunner,
    pub(crate) review: R,
    pub(crate) store: &'a Store,
}

impl<R: JobRunner> ReviewRouter<'_, R> {
    /// Whether review trust is on. A store that cannot be read answers as
    /// on, which never runs a review where a lane could shape it.
    fn trusted(&self) -> bool {
        self.store.review_trusted().unwrap_or(true)
    }

    /// Where a new `kind` job goes.
    fn by_kind(&self, kind: Option<JobKind>) -> &dyn JobRunner {
        match kind {
            Some(kind) if reviews(kind) && self.trusted() => &self.review,
            _ => self.lanes,
        }
    }

    /// Send the launch of a `kind` job under `key` through `send`, to the
    /// review worker when trust is on and the job is one it runs. Nothing is
    /// written here: the review worker's runner writes the launch's nonce
    /// once a `find` found no job, and the job's receipt is written only from
    /// the review worker's answer (identities.md, the amendment of
    /// 2026-12-06).
    ///
    /// `expect` is the route the caller counted the job's slot on (`Some(true)`
    /// the review worker). Trust is read here once; when it reads the other
    /// route the launch is refused with [`REROUTED`] and nothing is sent, so
    /// the caller's slot is never on a host the job does not run on.
    fn launch(
        &self,
        kind: JobKind,
        expect: Option<bool>,
        send: impl FnOnce(&dyn JobRunner) -> Result<JobHandle, PortError>,
    ) -> Result<JobHandle, PortError> {
        let review = reviews(kind) && self.trusted();
        if expect.is_some_and(|expected| expected != review) {
            return Err(PortError::RateLimited {
                port: "yardd",
                wait: Duration::ZERO,
                message: REROUTED.to_string(),
                held_by: crate::ports::HeldBy::Port,
            });
        }
        match review {
            true => send(&self.review),
            false => send(self.lanes),
        }
    }

    /// Where the job under `key` runs: the review worker when its row
    /// carries a launch's nonce, else where it started. Where a call goes,
    /// never a grant.
    fn by_key(&self, key: &str) -> &dyn JobRunner {
        match at_review_worker(self.store, key) {
            true => &self.review,
            false => self.lanes,
        }
    }
}

/// Whether the job under `key` runs on the review worker.
pub(crate) fn at_review_worker(store: &Store, key: &str) -> bool {
    key_kind(key).is_some_and(|kind| reviews(kind) && store.to_review_worker(key).unwrap_or(true))
}

impl<R: JobRunner> JobRunner for ReviewRouter<'_, R> {
    fn scrub_handoff(&self, key: &str, form: &str) -> Result<String, PortError> {
        self.by_key(key).scrub_handoff(key, form)
    }
    fn ended_session_events(
        &self,
        key: &str,
        from: u64,
    ) -> Result<Option<(Vec<serde_json::Value>, bool)>, PortError> {
        self.by_key(key).ended_session_events(key, from)
    }
    fn await_stop(&self, ticket: crate::types::TicketId) {
        self.lanes.await_stop(ticket);
    }

    /// Whether a model job ends through `yard job end` is the lane runner's
    /// to say: the conductor's no-result retry for a build depends on it,
    /// and the trait's default would turn it off for every pass.
    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.lanes.ends_through_tool(kind)
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.lanes.reads_result(kind)
    }

    /// A check runs on the ticket's host, so its receipt key is the lane
    /// runner's: isolating reviews leaves check receipts as they were.
    fn check_command(&self) -> Option<Vec<String>> {
        self.lanes.check_command()
    }

    /// A check runs on the lane runner, which says whether it splits.
    fn splits_checks(&self) -> bool {
        self.lanes.splits_checks()
    }

    fn awaits_test(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0).awaits_test(job)
    }

    fn test_slot_of(&self, job: &JobHandle) -> Option<u32> {
        self.by_key(&job.0).test_slot_of(job)
    }

    fn start_test(
        &self,
        job: &JobHandle,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        self.by_key(&job.0).start_test(job, slot, threads)
    }

    fn needs_token(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0).needs_token(job)
    }

    fn give_token(&self, job: &JobHandle, token: super::LaneToken) -> Result<(), PortError> {
        self.by_key(&job.0).give_token(job, token)
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.by_kind(Some(spec.kind)).pick(spec)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.launch(spec.kind, None, |runner| runner.start(key, spec))
    }

    fn rerun_check(
        &self,
        key: &str,
        spec: &JobSpec,
        first: &super::CheckRerun,
    ) -> Result<JobHandle, PortError> {
        self.lanes.rerun_check(key, spec, first)
    }

    fn start_routed(
        &self,
        key: &str,
        spec: &JobSpec,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.launch(spec.kind, review, |runner| runner.start(key, spec))
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.by_key(key).find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.by_key(key).stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.by_key(&job.0).wait(job)
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.by_key(&job.0).wait_for(job, timeout)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.by_key(&job.0).result(job)
    }

    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        self.by_key(&job.0).reported_tokens(job)
    }

    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        self.by_key(&job.0).hub_answers(job, within)
    }

    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        self.by_key(&job.0).stop_session(job, session, within)
    }

    fn compactions_confirmed(
        &self,
        job: &JobHandle,
        ended: bool,
    ) -> Result<Option<u32>, PortError> {
        self.by_key(&job.0).compactions_confirmed(job, ended)
    }

    fn send_durable(
        &self,
        job: &JobHandle,
        delivery: i64,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        self.by_key(&job.0).send_durable(job, delivery, text)
    }

    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        self.by_key(&job.0).send(job, text)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0).can_resume(job)
    }

    fn recorded_lost(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0).recorded_lost(job)
    }

    fn supervisor_gone(&self, key: &str) -> bool {
        self.by_key(key).supervisor_gone(key)
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        self.by_key(&job.0).same_harness(job, model)
    }

    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        self.by_key(&job.0).finished_at(job)
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        self.by_kind(Some(kind)).recorded_by(kind)
    }

    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.launch(spec.kind, None, |runner| {
            runner.resume(key, from, spec, prompt)
        })
    }

    fn resume_routed(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.launch(spec.kind, review, |runner| {
            runner.resume(key, from, spec, prompt)
        })
    }
}

impl RemoteJobRunner {
    fn connection(&self) -> Result<Arc<Connection>, PortError> {
        self.workers
            .get(&self.host)
            .ok_or_else(|| PortError::HostDown {
                host: self.host.clone(),
            })
    }

    /// `order` as the review worker takes it: the head it fetches, the
    /// launch's nonce, and no lane token or lane worktree. Unchanged for a
    /// lane host's worker. Called after a `find` found no job under `key`,
    /// so an earlier launch's nonce is replaced only by a launch that goes
    /// out.
    pub(crate) fn for_review(
        &self,
        order: &mut Order,
        spec: &JobSpec,
        key: &str,
    ) -> Result<(), PortError> {
        let Some(repo) = &self.review else {
            return Ok(());
        };
        let commit = spec.head.clone().ok_or_else(|| {
            failed(format!(
                "a {:?} job of {} names no head to fetch",
                spec.kind, spec.ticket
            ))
        })?;
        let bundle = if !spec.lane.head_published && spec.lane.head_kept {
            let branch = format!("yard/{}", spec.ticket);
            let reference = crate::ports::git::kept_ref(&branch);
            let git = self.policy.home_git();
            if !git.keeps(repo, &branch, &commit)? {
                return Err(failed(format!(
                    "review of {commit}: kept ref {reference} no longer holds the head"
                )));
            }
            Some(git.bundle_save(repo, spec.ticket, &commit)?)
        } else {
            None
        };
        let nonce = match &self.order_review {
            Some(order_review) => Some(order_review(key, &commit)?),
            None => None,
        };
        order.token = None;
        order.worktree = std::path::PathBuf::new();
        order.review = Some(ReviewOrder {
            repo: repo.clone(),
            commit,
            base_branch: self.policy.check_order().base_branch,
            wip_ref: Some(crate::ports::git::wip_ref(&format!("yard/{}", spec.ticket))),
            bundle,
            published: spec.lane.head_published,
            fetch_token: None,
            nonce,
        });
        Ok(())
    }

    /// The lane token a launch carries: none to the review worker, whose
    /// jobs write nothing as the lane.
    /// Otherwise the job's own token, which names it, when the gate minted
    /// one, and the ticket's lane token when it did not.
    fn launch_token(&self, spec: &JobSpec) -> Result<Option<String>, PortError> {
        if self.review.is_some() {
            return Ok(None);
        }
        match &spec.token {
            Some(token) => Ok(Some(token.0.clone())),
            None => (self.lane_token)(spec.ticket),
        }
    }

    /// The harnesses the host refuses, as its latest `capacity` said; none
    /// while it is down or has sent none.
    fn refused(&self) -> Vec<String> {
        self.connection().map(|c| refused(&c)).unwrap_or_default()
    }

    /// `yardd`'s paths to a failed check's log name nothing on the host. The
    /// first log that can be read goes in the order for the host to write and
    /// name in place of [`UNSENT_CHECK_LOG`] (`Order::check_log`), the
    /// repair's before the group's. Any other is not available.
    fn send_check_log(&self, order: &mut Order, spec: &JobSpec) {
        let repair = spec.repair.as_ref().map(|failure| failure.log.as_str());
        for path in repair.into_iter().chain(spec.check_log.as_deref()) {
            let Some(prompt) = order.prompt.as_mut() else {
                return;
            };
            if path.is_empty() || !prompt.contains(path) {
                continue;
            }
            let log = match order.check_log {
                Some(_) => None,
                None => job_log(self.policy.state(), path)
                    .and_then(|log| whole(&log, SENT_LOG))
                    .ok(),
            };
            let named = match log {
                Some(_) => UNSENT_CHECK_LOG,
                None => NO_CHECK_LOG,
            };
            // A repo's own brief may word the path its own way.
            *prompt = prompt
                .replace(&check_log_line(path), named)
                .replace(path, "(not available)");
            order.check_log = order.check_log.take().or(log);
        }
    }

    /// The connection to launch a job on. Until yardd has read this
    /// connection's first `capacity`, the host's own ceiling is unknown: a
    /// build slot taken on the caps of a moment before (the host down, or
    /// an earlier connection) may be over it. So the host launches nothing
    /// and fails as a down host does, and the pass waits and asks again on
    /// the caps the `capacity` sets. A worker sends `capacity` as its first
    /// line after `registered`, so the wait is short.
    fn ready(&self) -> Result<Arc<Connection>, PortError> {
        let connection = self.connection()?;
        if connection.capacity().is_none() {
            return Err(PortError::HostDown {
                host: self.host.clone(),
            });
        }
        // With `[tools]` set, a host that keeps tools and holds none yet
        // would start the job unpinned: it waits for a deploy.
        let tools = connection.tools();
        if self.workers.pinning() && tools.pinned && tools.at.is_none() {
            return Err(PortError::NoTools {
                host: self.host.clone(),
            });
        }
        Ok(connection)
    }

    /// The handle of a job the worker started, its tools noted.
    fn started(&self, reply: Message) -> Result<JobHandle, PortError> {
        match reply {
            Message::Started { handle, tools, .. } => {
                if let Some(tools) = tools {
                    self.workers.lock_job_tools().insert(handle.clone(), tools);
                }
                Ok(JobHandle(handle))
            }
            other => Err(failed(format!("unexpected reply to launch: {other:?}"))),
        }
    }
}

/// The largest check log sent to another host. A larger one is not cut: the
/// brief says it is not available. A worker reads `yardd`'s lines whole, so
/// this bounds what one `launch` holds the link for.
const SENT_LOG: u64 = 16 << 20;

/// The whole file at `path`, or an error when it is over `most` bytes.
fn whole(path: &Path, most: u64) -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(most + 1)
        .read_to_end(&mut bytes)?;
    match bytes.len() as u64 > most {
        true => Err(std::io::Error::other("it is too large to send")),
        false => Ok(String::from_utf8_lossy(&bytes).into_owned()),
    }
}

/// The harnesses `connection`'s host refuses.
fn refused(connection: &Connection) -> Vec<String> {
    connection
        .capacity()
        .map(|capacity| capacity.refuse_harness)
        .unwrap_or_default()
}

impl RemoteJobRunner {
    /// One call on the test half of the split check `job`; the reply's value.
    fn test_call(&self, job: &JobHandle, call: TestCall) -> Result<serde_json::Value, PortError> {
        let key = job.0.clone();
        check_key(&key)?;
        match self
            .connection()?
            .call(|id| Message::Test { id, key, call })?
        {
            Message::Reply { ok, .. } => Ok(ok),
            other => Err(failed(format!("unexpected reply to test: {other:?}"))),
        }
    }

    /// Forget the `finished` this side took in for `job`, which goes on.
    fn goes_on(&self, job: &JobHandle) -> Result<(), PortError> {
        let connection = self.connection()?;
        connection.lock_finished().remove(&job.0);
        connection.changed.notify_all();
        Ok(())
    }
}

impl JobRunner for RemoteJobRunner {
    fn scrub_handoff(&self, key: &str, form: &str) -> Result<String, PortError> {
        let reply = self.connection()?.call(|id| Message::ScrubHandoff {
            id,
            key: key.into(),
            form: crate::worker::protocol::HandoffForm(form.into()),
        })?;
        match reply {
            Message::Reply {
                ok: serde_json::Value::String(clean),
                ..
            } => Ok(clean),
            _ => Err(failed(
                "the job's supervisor cannot scrub its handoff".into(),
            )),
        }
    }
    fn ended_session_events(
        &self,
        key: &str,
        from: u64,
    ) -> Result<Option<(Vec<serde_json::Value>, bool)>, PortError> {
        let reply = self.connection()?.call(|id| Message::Events {
            id,
            key: key.into(),
            from,
            max: crate::worker::LOG_BATCH,
        })?;
        let Message::Reply { ok, .. } = reply else {
            return Err(failed("unexpected session log reply".into()));
        };
        let batch: crate::worker::protocol::EventLines =
            serde_json::from_value(ok).map_err(|_| failed("invalid session log reply".into()))?;
        Ok(Some((
            batch.lines,
            batch.ended && batch.eof && !batch.partial,
        )))
    }
    /// The pick as the host's latest `capacity` allows: no entry on a
    /// harness the host refuses.
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.policy.pick_refusing(spec, &self.refused())
    }

    /// yardd's check settings, then the host's own `check_env`, which the
    /// worker appends to each check it runs. Unknown until the worker's
    /// first `capacity`.
    fn check_command(&self) -> Option<Vec<String>> {
        let host = self.connection().ok()?.capacity()?.check_env;
        let mut command = self.policy.check_command()?;
        // The worker appends only the entries the repo's list lacks
        // (`Runner::with_host_env`), so a repeat is not part of what runs.
        for entry in host {
            if !command[1..].contains(&entry) {
                command.push(entry);
            }
        }
        Some(command)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let connection = self.ready()?;
        if let Some(handle) = self.find(key)? {
            return Ok(handle);
        }
        let mut order = self.policy.prepare_refusing(spec, &refused(&connection))?;
        order.pin_tools = self.workers.pinning();
        self.for_review(&mut order, spec, key)?;
        self.send_check_log(&mut order, spec);
        let key = key.to_string();
        let token = self.launch_token(spec)?;
        self.started(connection.call(|id| Message::Launch {
            id,
            key,
            order: Box::new(order),
            token,
        })?)
    }

    fn rerun_check(
        &self,
        key: &str,
        spec: &JobSpec,
        first: &super::CheckRerun,
    ) -> Result<JobHandle, PortError> {
        let connection = self.ready()?;
        if let Some(handle) = self.find(key)? {
            return Ok(handle);
        }
        let mut order = self.policy.prepare_refusing(spec, &refused(&connection))?;
        order.pin_tools = self.workers.pinning();
        if let Some(check) = &mut order.check {
            check.first = Some(first.clone());
            check.phase = None;
        }
        let key = key.to_string();
        let token = self.launch_token(spec)?;
        self.started(connection.call(|id| Message::Launch {
            id,
            key,
            order: Box::new(order),
            token,
        })?)
    }

    /// The tools a started job runs with: what its `started` said, or, for a
    /// job found after `yardd` stopped before it recorded them, what the
    /// worker reads from the job's link.
    fn tools(&self, job: &JobHandle) -> Option<JobTools> {
        if let Some(tools) = self.workers.lock_job_tools().remove(&job.0) {
            return Some(tools);
        }
        let key = job.0.clone();
        match self
            .connection()
            .ok()?
            .call(|id| Message::ToolsOf { id, key })
            .ok()?
        {
            Message::Reply { ok, .. } => serde_json::from_value(ok).ok().flatten(),
            _ => None,
        }
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        (self.review.is_some() && reviews(kind)).then(|| REVIEW_WORKER.to_string())
    }

    /// A model job's session lives on its worker, which says at launch
    /// whether it can be resumed: a resume it cannot start is an error, and
    /// the caller starts the job fresh.
    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.policy.ends_through_tool(kind)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        key_kind(&job.0).is_some_and(|kind| kind != JobKind::Check)
    }

    /// The copy of the job's `exit` says `lost`: `result` writes it last.
    fn recorded_lost(&self, job: &JobHandle) -> bool {
        let exit = self.policy.state().join(&job.0).join("exit");
        fs::read_to_string(exit).is_ok_and(|exit| exit.trim() == super::supervise::LOST)
    }

    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        let connection = self.ready()?;
        if let Some(handle) = self.find(key)? {
            return Ok(handle);
        }
        let mut order = self.policy.prepare_refusing(spec, &refused(&connection))?;
        order.pin_tools = self.workers.pinning();
        // A lane's resume has its prompt from `prepare`.
        if spec.lane.news.is_none() {
            order.prompt = Some(prompt.to_string());
        }
        order.resume = Some(from.0.clone());
        self.for_review(&mut order, spec, key)?;
        self.send_check_log(&mut order, spec);
        let key = key.to_string();
        let token = self.launch_token(spec)?;
        self.started(connection.call(|id| Message::Launch {
            id,
            key,
            order: Box::new(order),
            token,
        })?)
    }

    /// The review worker answers a job it has with `{handle, nonce, head}`,
    /// a lane host's worker with the handle alone.
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        let key = key.to_string();
        match self.connection()?.call(|id| Message::Find { id, key })? {
            Message::Reply { ok, .. } => Ok(ok
                .as_str()
                .or_else(|| ok.get("handle").and_then(serde_json::Value::as_str))
                .map(|h| JobHandle(h.to_string()))),
            other => Err(failed(format!("unexpected reply to find: {other:?}"))),
        }
    }

    /// The kind goes with the call, read from the store's key, so a key with
    /// no job dir yet can be tombstoned (and a check's base key with it).
    fn stop(&self, key: &str) -> Result<(), PortError> {
        let kind = key_kind(key).ok_or_else(|| failed(format!("key {key} names no job kind")))?;
        let key = key.to_string();
        match self
            .connection()?
            .call(|id| Message::Cancel { id, key, kind })?
        {
            Message::Reply { .. } => Ok(()),
            other => Err(failed(format!("unexpected reply to cancel: {other:?}"))),
        }
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        loop {
            if let Some(state) = self.wait_for(job, Duration::from_secs(3600))? {
                return Ok(state);
            }
        }
    }

    /// `finished` ends the wait; a job that ended before this connection was
    /// made is asked for with `result`. While no worker is connected this
    /// waits out `timeout`, or until one connects, and returns `None`.
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let Some(connection) = self.workers.get(&self.host) else {
            self.workers.wait_connected(&self.host, timeout);
            return Ok(None);
        };
        let generation = {
            let finished = connection.lock_finished();
            if connection.host != REVIEW_WORKER
                && let Some(ended) = finished.get(&job.0)
            {
                return Ok(Some(ended.state));
            }
            finished.generation
        };
        match connection.ended(&job.0) {
            Ok(Some(ended)) => return Ok(Some(ended.state)),
            Ok(None) => {}
            // The connection dropped under the call: wait for the next one.
            Err(_) if !connection.alive() => {
                self.workers.wait_connected(&self.host, timeout);
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
        connection.wait_finished(&job.0, timeout, generation)
    }

    /// Whether the check's build can run alone on this host: the repo's
    /// `check_build` and `check_test` are set, as for a check whole on the
    /// host. The hand-off runs on the worker, inside the gate (D-874-1).
    fn splits_checks(&self) -> bool {
        self.policy.splits_checks()
    }

    fn awaits_test(&self, job: &JobHandle) -> bool {
        self.test_call(job, TestCall::Awaits)
            .ok()
            .and_then(|ok| ok.as_bool())
            .unwrap_or(false)
    }

    fn test_slot_of(&self, job: &JobHandle) -> Option<u32> {
        let slot = self.test_call(job, TestCall::SlotOf).ok()?.as_u64()?;
        u32::try_from(slot).ok()
    }

    /// The worker starts the test job and waits on the check again. What
    /// this side took in as the check's `finished`, the build's, no longer
    /// is: the check ends with its test job.
    fn start_test(
        &self,
        job: &JobHandle,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        self.test_call(job, TestCall::Start { slot, threads })?;
        self.goes_on(job)
    }

    /// A worker that predates the call says no: its check ends failed with
    /// `token_lost`, and runs again as a new job.
    fn needs_token(&self, job: &JobHandle) -> bool {
        self.test_call(job, TestCall::NeedsToken)
            .ok()
            .and_then(|ok| ok.as_bool())
            .unwrap_or(false)
    }

    /// The worker waits on the check again, as after [`Self::start_test`].
    fn give_token(&self, job: &JobHandle, token: super::LaneToken) -> Result<(), PortError> {
        self.test_call(job, TestCall::GiveToken { token })?;
        self.goes_on(job)
    }

    /// The worker writes the message to the job's supervisor and answers
    /// with its word. A host with `send_mid_run` false, or a job seen to end,
    /// is answered `ended` here.
    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        if !self.send_mid_run {
            return Ok(harness::Sent::Ended);
        }
        let connection = self.connection()?;
        if connection.lock_finished().contains_key(key) {
            return Ok(harness::Sent::Ended);
        }
        let (key, text) = (key.to_string(), text.to_string());
        match connection.call(|id| Message::Send { id, key, text })? {
            Message::Reply { ok, .. } => match ok.as_str() {
                Some("sent") => Ok(harness::Sent::Sent),
                Some("held") => Ok(harness::Sent::Held),
                Some("ended") => Ok(harness::Sent::Ended),
                _ => Err(failed(format!("unexpected answer to send: {ok}"))),
            },
            Message::Error { error, .. } => Err(error.into_port(PORT)),
            other => Err(failed(format!("unexpected reply to send: {other:?}"))),
        }
    }

    /// What the job has reported so far, asked of its worker: a job that
    /// ended is read from its `finished`. `None` while no worker is
    /// connected or the job has reported none.
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let connection = self.connection()?;
        if let Some(ended) = connection.lock_finished().get(key) {
            return Ok(ended.tokens);
        }
        let key = key.to_string();
        match connection.call(|id| Message::Tokens { id, key })? {
            Message::Reply { ok, .. } => Ok(ok.as_u64()),
            other => Err(failed(format!("unexpected reply to tokens: {other:?}"))),
        }
    }

    /// Asked of the job's worker, whose runner connects as the job did.
    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let connection = self.connection()?;
        let key = key.to_string();
        let within_ms = u64::try_from(within.as_millis()).unwrap_or(u64::MAX);
        let ask = |id| Message::HubAnswers { id, key, within_ms };
        match connection.call(ask)? {
            Message::Reply { ok, .. } => ok
                .as_bool()
                .ok_or_else(|| failed(format!("unexpected reply to hub_answers: {ok}"))),
            other => Err(failed(format!(
                "unexpected reply to hub_answers: {other:?}"
            ))),
        }
    }

    /// Done by the job's worker, on the hub the job connected to.
    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let connection = self.connection()?;
        let (key, session) = (key.to_string(), session.to_string());
        let within_ms = u64::try_from(within.as_millis()).unwrap_or(u64::MAX);
        let ask = |id| Message::StopSession {
            id,
            key,
            session,
            within_ms,
        };
        match connection.call(ask)? {
            Message::Reply { ok, .. } => serde_json::from_value(ok)
                .map_err(|e| failed(format!("unexpected reply to stop_session: {e}"))),
            other => Err(failed(format!(
                "unexpected reply to stop_session: {other:?}"
            ))),
        }
    }

    /// Copies the job's files from the worker into this side's job dir,
    /// `<jobs.state>/<key>/`, and returns the copy of its log.
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let connection = self.connection()?;
        let unended = || failed(format!("job {key} has not ended"));
        let ended = connection.ended(key)?.ok_or_else(unended)?;
        take_result(
            &|call| connection.call(|id| call.with_id(id)),
            self.policy.state(),
            &format!("worker {}", self.host),
            key,
            ended,
            &|| connection.asked_ended(key),
        )
    }
}

/// How a runner that is not in this process is asked: the reply to one
/// call, whose id is the asker's to set. An error reply is an `Err`.
pub(super) type Ask<'a> = &'a dyn Fn(Message) -> Result<Message, PortError>;

/// The result of the job `key`, which `ended` on the runner `ask` reaches:
/// its files are copied into this side's job dir under `state`. `from` names
/// the runner, and `again` asks it once more how the job ended.
pub(super) fn take_result(
    ask: Ask,
    state: &Path,
    from: &str,
    key: &str,
    ended: Ended,
    again: &dyn Fn() -> Result<Option<Ended>, PortError>,
) -> Result<JobResult, PortError> {
    let ended = match collect(ask, state, from, key, &ended) {
        Ok(()) => ended,
        // `finished` listed the files the job had as it ended; one gone
        // since, as a job dir emptied while yardd was down, fails every
        // copy of that list (t-1003). The worker's list now copies, but
        // only a list that dropped files: a file that is still there with
        // another size was cut short, and that stays an error. The rest
        // of `finished` (its output, tokens, cut) is kept as it was.
        Err(error) => {
            let now = again()?.ok_or_else(|| failed(format!("job {key} has not ended")))?;
            let old_outputs = ended
                .manifest
                .as_ref()
                .map(|m| m.kept.as_slice())
                .unwrap_or(&[]);
            let new_outputs = now
                .manifest
                .as_ref()
                .map(|m| m.kept.as_slice())
                .unwrap_or(&[]);
            let only_dropped = now.files.iter().all(|file| ended.files.contains(file))
                && new_outputs.iter().all(|entry| old_outputs.contains(entry))
                && (now.files.len() < ended.files.len() || new_outputs.len() < old_outputs.len());
            if !only_dropped {
                return Err(error);
            }
            let kept = Ended {
                files: now.files,
                manifest: now.manifest,
                ..ended
            };
            collect(ask, state, from, key, &kept)?;
            kept
        }
    };
    // A worker that predates the check's `exit` still sends it here.
    let dir = state.join(key);
    let mut output = ended.output;
    if let JobOutput::Check { exit, .. } = &mut output
        && exit.is_empty()
    {
        exit.clone_from(&ended.exit);
    }
    let errors = ended
        .files
        .iter()
        .any(|file| file.name == "stderr")
        .then(|| dir.join("stderr").display().to_string());
    Ok(JobResult {
        log: dir.join(&ended.log).display().to_string(),
        tokens: ended.tokens,
        usage: ended.usage,
        output,
        errors,
        cut: ended.cut || ended.exit.trim() == super::supervise::LOST,
    })
}

/// Copy the files `ended` lists from the runner `ask` reaches into this
/// side's job dir under `state`, then write its `exit`.
fn collect(ask: Ask, state: &Path, from: &str, key: &str, ended: &Ended) -> Result<(), PortError> {
    let named = |name: &str| FILES.contains(&name);
    if let Some(bad) = ended
        .files
        .iter()
        .map(|f| f.name.as_str())
        .find(|n| !named(n))
    {
        return Err(failed(format!("job {key}: {bad:?} is not a job file")));
    }
    if !named(&ended.log) {
        return Err(failed(format!(
            "job {key}: {:?} is not a job file",
            ended.log
        )));
    }
    // A job its worker ended before it wrote anything, `lost`, `stopped`
    // or any other end, has no files to copy: it is collected all the
    // same, and its copy of `exit` says how it ended (D-883-1, t-967, t-920).
    // An error here would leave its job `running`, failing every pass
    // and every stop the same way.
    let dir = state.join(key);
    for file in &ended.files {
        copy(ask, key, file, &dir, false)?;
    }
    if let Some(manifest) = &ended.manifest {
        let outputs = dir.join("outputs");
        let files_dir = outputs.join("files");
        fs::create_dir_all(&files_dir).map_err(|e| failed(format!("output directory: {e}")))?;
        for entry in &manifest.kept {
            if !crate::ports::job_runner::live::outputs::safe_output_name(&entry.name) {
                return Err(failed(format!("invalid output name {:?}", entry.name)));
            }
            copy(
                ask,
                key,
                &JobFile {
                    name: entry.name.clone(),
                    bytes: entry.size,
                },
                &files_dir,
                true,
            )?;
        }
        let bytes = serde_json::to_vec(manifest).map_err(|e| failed(e.to_string()))?;
        let temp = outputs.join(format!(".outputs.{}.tmp", std::process::id()));
        fs::write(&temp, bytes)
            .and_then(|()| fs::rename(&temp, outputs.join("outputs.json")))
            .map_err(|e| failed(format!("output manifest: {e}")))?;
    }
    // Last, so a copy made in part is not taken as whole: the mark that
    // the job ended, as its own dir has one, which the tick's removal of
    // a closed ticket's job dirs reads (D21).
    // A job that left no files has no dir here yet.
    let exit = dir.join("exit");
    fs::create_dir_all(&dir)
        .and_then(|()| fs::write(&exit, &ended.exit))
        .map_err(|e| {
            failed(format!(
                "copy of job {key} from {from}: {}: {e}",
                exit.display()
            ))
        })
}
/// Copy the worker's job file `file` to `dir`, through a temp file renamed
/// into place. A file over [`KEEP`] keeps its last `KEEP` bytes, after a line
/// saying so. A file that ends before the size `finished` gave fails the
/// copy, so a short report is never taken for the whole one.
fn copy(ask: Ask, key: &str, file: &JobFile, dir: &Path, output: bool) -> Result<(), PortError> {
    let to = dir.join(&file.name);
    let parent = to.parent().unwrap_or(dir);
    let io = |path: &Path, e: std::io::Error| failed(format!("{}: {e}", path.display()));
    fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let staging = if output {
        parent.parent().unwrap_or(parent)
    } else {
        parent
    };
    let temp = staging.join(format!(
        ".yard-copy-{}-{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let mut out = fs::File::create(&temp).map_err(|e| io(&temp, e))?;
    let mut offset = if output {
        0
    } else {
        file.bytes.saturating_sub(KEEP)
    };
    if offset > 0 {
        let note = format!(
            "yard: {} is {} bytes; the first {offset} are dropped and the last {KEEP} follow\n",
            file.name, file.bytes
        );
        out.write_all(note.as_bytes()).map_err(|e| io(&temp, e))?;
    }
    while offset < file.bytes {
        let (asked, name) = (key.to_string(), file.name.clone());
        let max = CHUNK.min(file.bytes - offset);
        let reply = ask(Message::Fetch {
            id: 0,
            key: asked,
            file: (!output).then_some(name.clone()),
            output: output.then_some(name),
            offset,
            max,
        })?;
        let Message::Reply { ok, .. } = reply else {
            return Err(failed(format!("unexpected reply to fetch: {reply:?}")));
        };
        let fetched: Fetched =
            serde_json::from_value(ok).map_err(|e| failed(format!("a fetch reply: {e}")))?;
        let data = STANDARD
            .decode(&fetched.data)
            .map_err(|e| failed(format!("a fetch reply: {e}")))?;
        if data.len() as u64 > max {
            return Err(failed(format!(
                "fetch {key} {}: reply exceeds requested size",
                file.name
            )));
        }
        out.write_all(&data).map_err(|e| io(&temp, e))?;
        offset += data.len() as u64;
        if offset < file.bytes && (fetched.eof || data.is_empty()) {
            return Err(failed(format!(
                "fetch {key} {}: the file ended at {offset} of {} bytes",
                file.name, file.bytes
            )));
        }
    }
    drop(out);
    fs::rename(&temp, &to).map_err(|e| io(&to, e))
}
