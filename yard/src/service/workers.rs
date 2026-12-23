//! The worker listener: `yardd` accepts each worker's connection on
//! `[service] worker_listen`, checks its `register` and then routes the
//! worker's lines to its [`Connection`]. See `docs/design/worker.md`.
//!
//! Until `register` proves a token the peer is anyone on the network: yardd
//! reads at most [`MAX_REGISTER`] bytes of its line before the token is
//! proven, the line must arrive within
//! [`REGISTER_TIMEOUT`], at most [`MAX_UNREGISTERED`] such connections are
//! open at once, and a refusal says only `refused`. A registered worker's
//! lines are at most [`MAX_LINE`] bytes, and one silent for [`SILENCE`] is
//! dropped.

use std::io::{BufRead, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::dead_holds::Heard;
use super::drops::tcp_peer;
use super::lines::{Deadline, read_line_max};
use super::{ServiceError, Shared, reserve_unfinished};
use crate::cli::live_ports;
use crate::config::Config;
use crate::dispatcher;
use crate::ports::clock::SystemClock;
use crate::ports::github::live::TokenCache;
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::remote::{Connection, RemoteJobRunner, TokenLive, WorkerSent};

use crate::store::{REVIEW_WORKER, ReceiptAnswer, ReviewAnswer, Store, StoreError, TicketState};
use crate::types::TicketId;
use crate::update_helper::UpdateOrder;
use crate::worker::protocol::{
    BUILD, GitCall, JobDirState, JobEntry, Message, UNKNOWN_BUILD, VERSION,
};
use crate::worker::{key_kind, key_ticket};

/// How long a failed reservation waits before it tries again.
const RESERVE_RETRY: Duration = Duration::from_secs(2);

/// The most yardd reads of the first line before its token is checked. A
/// `register` lists every job dir the worker holds, so a busy host's line
/// passes this (t-538): `jobs` comes last, and when the line is longer its
/// first `MAX_REGISTER` bytes must hold everything before `jobs` and prove
/// the token. Only then is the rest read, at most [`MAX_LINE`] in all.
pub const MAX_REGISTER: u64 = 64 * 1024;

/// The longest line from a registered worker. A `fetch` reply carries up to
/// 4 MiB, which is about 5.6 MiB as base64.
pub const MAX_LINE: u64 = 16 << 20;

/// How long a peer has to send its whole `register`.
pub const REGISTER_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a registered worker may stay silent. It sends a heartbeat every
/// 15 s.
pub const SILENCE: Duration = Duration::from_secs(45);

/// The most connections open at once that have not registered.
pub const MAX_UNREGISTERED: usize = 16;

/// The shortest worker token yardd accepts, after trimming.
pub const MIN_TOKEN: usize = 32;

/// What a peer whose token is not proven is told, whatever the reason.
pub const REFUSED: &str = "refused";

/// The token in the file `path`, trimmed, or why it cannot be used.
pub fn expected_token(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("worker token file {}: {e}", path.display()))?;
    let token = text.trim();
    if token.len() < MIN_TOKEN {
        return Err(format!(
            "worker token file {} holds {} bytes; a token needs at least {MIN_TOKEN}",
            path.display(),
            token.len()
        ));
    }
    Ok(token.to_string())
}

/// Check the worker token file of each host that has no `worker:<host>` row
/// in `store`, as yardd starts: once a row exists the file is not read for
/// that host again (identities.md, amendment 2026-12-06). A missing file is
/// no error: its host registers with a token `yard token issue` gave it.
pub fn check_tokens(config: &Config, store: &Store) -> Result<(), String> {
    for (name, host) in &config.hosts {
        let issued = store
            .tokens_of(&format!("worker:{name}"))
            .map_err(|e| format!("host {name}: reading the store: {e}"))?;
        if let Some(path) = &host.worker_token
            && issued.is_empty()
            && path.exists()
        {
            expected_token(path).map_err(|e| format!("host {name}: {e}"))?;
        }
    }
    Ok(())
}

/// The days left at which a worker token is shown as expiring and the
/// worker rotates it.
pub const WARN_DAYS: i64 = 7;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// What `yard status`, `yard doctor` and the console say of a lane host's
/// worker token. `None` from [`token_state`] is a token issued with more
/// than [`WARN_DAYS`] left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenState {
    /// No `worker:<host>` row: the worker registers with the file, if
    /// yardd's host holds one.
    NotIssued,
    /// The live token expiring last has `days` whole days left. A
    /// replacement not yet used does not count.
    ExpiresSoon { days: i64 },
    /// Rows, none of them live.
    Expired,
}

/// The state of `host`'s worker token, or `None` when nothing needs saying.
pub fn token_state(store: &Store, host: &str) -> Result<Option<TokenState>, StoreError> {
    let rows = store.tokens_of(&format!("worker:{host}"))?;
    if rows.is_empty() {
        return Ok(Some(TokenState::NotIssued));
    }
    let now = store.now();
    // A replacement no one has used yet is not what the worker holds: its
    // reply may be lost or its `.next` unwritten, and the token the worker
    // does hold says when it stops working. When that one is dead the host
    // is expired, however many days the unused replacement has.
    let live: Vec<_> = rows
        .iter()
        .filter(|row| row.live(now))
        .filter(|row| row.replaces.is_none() || row.last_used_at.is_some())
        .collect();
    if live.is_empty() {
        return Ok(Some(TokenState::Expired));
    }
    if live.iter().any(|row| row.expires_at.is_none()) {
        return Ok(None);
    }
    let last = live
        .iter()
        .filter_map(|row| row.expires_at)
        .map(|at| at.0)
        .max()
        .unwrap_or(now.0);
    let days = (last - now.0) / DAY_MS;
    Ok((days < WARN_DAYS).then_some(TokenState::ExpiresSoon { days }))
}

impl TokenState {
    /// The line for `host`, as `yard status` and `yard doctor` print it.
    pub fn line(self, host: &str) -> String {
        match self {
            TokenState::NotIssued => "worker token not issued: its pushes are refused".to_string(),
            TokenState::ExpiresSoon { days } => format!("worker token expires in {days} days"),
            TokenState::Expired => format!(
                "worker token expired: issue a new one with `yard token issue --identity \
                 worker:{host}` and write it to the worker's `token_file`"
            ),
        }
    }

    /// The `worker_token` value of `GET /api/system` and `yard status`.
    pub fn json(state: Option<TokenState>) -> serde_json::Value {
        match state {
            None => serde_json::Value::Null,
            Some(TokenState::NotIssued) => serde_json::json!({"state": "not_issued"}),
            Some(TokenState::ExpiresSoon { days }) => {
                serde_json::json!({"state": "expires_soon", "days": days})
            }
            Some(TokenState::Expired) => serde_json::json!({"state": "expired"}),
        }
    }
}

/// How a registered worker proved itself.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Proof {
    /// The file `[hosts.<name>] worker_token` names, while the store holds
    /// no `worker:<host>` row.
    File,
    /// A live `worker:<host>` token (`identity` is the review worker's own
    /// for it) from the tokens table.
    Issued {
        id: i64,
        hash: String,
        identity: String,
        expires_at: Option<i64>,
    },
}

/// Why a `register` was refused: `detail` goes to yardd's log, and to the
/// peer only once it has proven its token.
struct Refusal {
    detail: String,
    proven: bool,
    /// For a worker of another build: what brings its host to yardd's.
    update: Option<UpdateOrder>,
}

impl Refusal {
    fn unproven(detail: String) -> Refusal {
        Refusal {
            detail,
            proven: false,
            update: None,
        }
    }

    fn proven(detail: String) -> Refusal {
        Refusal {
            detail,
            proven: true,
            update: None,
        }
    }
}

/// Holds one of the [`MAX_UNREGISTERED`] places until dropped. Unless the
/// peer registered, dropping it shuts the connection down first, so a place
/// is never free while its peer is still connected.
struct Unregistered {
    open: Arc<AtomicUsize>,
    stream: Option<TcpStream>,
}

impl Unregistered {
    /// The peer registered: give the place up and keep the connection.
    fn registered(mut self) {
        self.stream = None;
    }
}

impl Drop for Unregistered {
    fn drop(&mut self) {
        if let Some(stream) = &self.stream {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The listener and what it needs to accept and serve workers.
pub struct Listener {
    pub config: crate::config::Live,
    pub yard: PathBuf,
    pub shared: Arc<Shared>,
    /// How long a registered worker may send nothing before it is dropped.
    pub silence: Duration,
    /// How long a peer has to send its whole `register`: [`REGISTER_TIMEOUT`].
    pub register_timeout: Duration,
}

/// A connection's log store, receipt store and the guards its worker last named.
type Stores = (Option<Store>, Option<Store>, Option<Heard>);

impl Listener {
    /// Accept workers until the listener fails, one thread each. A
    /// connection over [`MAX_UNREGISTERED`] is closed unanswered.
    pub fn serve(self, listener: TcpListener) {
        self.serve_counting(listener, Arc::new(AtomicUsize::new(0)));
    }

    /// [`Listener::serve`], with the count of places taken in `unregistered`
    /// where a test can watch it.
    fn serve_counting(self, listener: TcpListener, unregistered: Arc<AtomicUsize>) {
        let me = Arc::new(self);
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(error) => {
                    eprintln!("yardd: worker accept: {error}");
                    continue;
                }
            };
            let peer = tcp_peer(&stream);
            // Every drop here and in `connection`, OS failures too, logs through `Drops::note` (tested in drops.rs).
            let dropped = |reason: String| me.shared.drops.note(&peer, &reason);
            if unregistered.fetch_add(1, Ordering::SeqCst) >= MAX_UNREGISTERED {
                unregistered.fetch_sub(1, Ordering::SeqCst);
                dropped(format!(
                    "{MAX_UNREGISTERED} connections are open unregistered"
                ));
                continue;
            }
            let clone = match stream.try_clone() {
                Ok(clone) => clone,
                Err(error) => {
                    unregistered.fetch_sub(1, Ordering::SeqCst);
                    dropped(format!("its socket could not be cloned: {error}"));
                    continue;
                }
            };
            let place = Unregistered {
                open: unregistered.clone(),
                stream: Some(clone),
            };
            let us = me.clone();
            // No thread for it: the closure drops with its place; the loop goes on.
            let spawned = std::thread::Builder::new().spawn(move || us.connection(stream, place));
            if let Err(error) = spawned {
                dropped(format!("no thread for its connection: {error}"));
            }
        }
    }

    fn connection(&self, stream: TcpStream, place: Unregistered) {
        let peer = tcp_peer(&stream);
        let dropped = |peer: &str, reason: &str| self.shared.drops.note(peer, reason);
        let writer = match stream.try_clone() {
            Ok(writer) => writer,
            Err(error) => {
                return dropped(&peer, &format!("its socket could not be cloned: {error}"));
            }
        };
        let mut reader = BufReader::new(Deadline {
            stream: &stream,
            until: Some(Instant::now() + self.register_timeout),
        });
        // The place is held until the token is proven or the peer is
        // refused and closed.
        let (host, proof, jobs, guards, pinned, tools, sent) = match self.read_register(&mut reader)
        {
            Ok(Some(message)) => match self.check(&message) {
                Ok((host, proof)) => match message {
                    Message::Register {
                        jobs,
                        guards,
                        pinned,
                        tools,
                        version,
                        build,
                        ..
                    } => {
                        let sent = sent_of(version, &build, None);
                        (host, proof, jobs, guards, pinned, tools, sent)
                    }
                    _ => (
                        host,
                        proof,
                        Vec::new(),
                        None,
                        false,
                        None,
                        WorkerSent::default(),
                    ),
                },
                Err(refusal) => {
                    let named = match &message {
                        Message::Register { host, .. } => format!("{peer} ({host})"),
                        _ => peer.clone(),
                    };
                    dropped(&named, &refusal.detail);
                    let reason = match refusal.proven {
                        true => refusal.detail,
                        false => REFUSED.to_string(),
                    };
                    let update = refusal.update;
                    let connection = Connection::new("", writer);
                    let _ = connection.send(&Message::Refused { reason, update });
                    connection.close();
                    return;
                }
            },
            Ok(None) => return dropped(&peer, "closed before sending a register"),
            Err(Unread::Quiet(detail)) => return dropped(&peer, &detail),
            Err(Unread::Refused {
                detail,
                reason,
                update,
            }) => {
                dropped(&peer, &detail);
                let connection = Connection::new("", writer);
                let _ = connection.send(&Message::Refused {
                    reason: reason.unwrap_or_else(|| REFUSED.to_string()),
                    update: update.map(|order| *order),
                });
                connection.close();
                return;
            }
        };
        place.registered();
        reader.get_mut().until = None;
        let peer = format!("{peer} ({host})");
        if let Err(error) = stream.set_read_timeout(Some(self.silence)) {
            let reason = format!("its read timeout could not be set: {error}");
            return dropped(&peer, &reason);
        }
        let connection = Arc::new(Connection::new(&host, writer));
        // The deployer sends a worker that registers behind the newest deploy.
        connection.set_tools(pinned, tools);
        // What `yard settings` prints of the host (settings.md, "Worker
        // files").
        connection.set_version(&sent.version);
        let refuse = |reason: String| {
            dropped(&peer, &reason);
            let _ = connection.send(&Message::Refused {
                reason,
                update: None,
            });
            connection.close();
        };
        // A revoke reaches the connection from here, not only once it is in
        // the table.
        let _pending = self.shared.workers.register_pending(&connection);
        // From the check that no worker is connected to the connection's
        // insertion, `yard host forget` waits: the stop list and the
        // forgotten-worktree scan are read after any forget that ran first,
        // and a forget that comes later sees this worker connected.
        let registering = self.shared.workers.registering();
        if self.shared.workers.get(&host).is_some() {
            return refuse(format!("a worker for {host} is already connected"));
        }
        // An issued token's first use completes a rotate: the token it
        // replaces is revoked, so the connection that still holds it closes.
        let mut expires_at = None;
        if let Proof::Issued {
            id, expires_at: at, ..
        } = &proof
        {
            let peer = connection.peer_ip().unwrap_or_default();
            // The use revokes the token this one replaces, with every gate
            // held.
            let used = self.shared.workers.revoking(|| {
                Store::open_configured(&self.config.get(), Arc::new(SystemClock))
                    .and_then(|store| store.token_used(*id, &format!("net:{peer}")))
            });
            match used {
                Ok(true) => {}
                Ok(false) => return refuse("the worker's token is no longer live".to_string()),
                Err(error) => return refuse(format!("yardd could not read its store: {error}")),
            }
            expires_at = *at;
        }
        if let Some(check) = self.token_check(&proof) {
            connection.set_token_check(check);
        }
        // The review worker holds no lane's work: no ticket is placed on
        // it, it has no build slots and no worktrees to forget, and a pass
        // that waits on one of its jobs ends that job when it must.
        let review = host == REVIEW_WORKER;
        // While a deploy is not confirmed, no job is stopped, ended or read
        // and no worktree is removed: a store restored from before it would
        // not know. The jobs listed are left for the registration after it
        // (docs/design/worker.md, section 9a).
        let deferred = match review {
            true => Ok(false),
            false => Store::open_configured(&self.config.get(), Arc::new(SystemClock))
                .and_then(|store| Ok(store.unconfirmed_deploy()?.is_some())),
        };
        let deferred = match deferred {
            Ok(deferred) => deferred,
            Err(error) => return refuse(format!("yardd could not read its store: {error}")),
        };
        if deferred {
            connection.defer();
        }
        // Whether what the host's jobs left behind is settled now.
        let settle = !review && !deferred;
        let stop = match settle {
            true => self.stop_list(&host, &jobs),
            false => Ok(Vec::new()),
        };
        let stop = match stop {
            Ok(stop) => stop,
            Err(error) => {
                eprintln!("yardd: reading which of {host}'s jobs to stop: {error}");
                return refuse(format!("yardd could not read its store: {error}"));
            }
        };
        // Until its first `capacity` the host has no caps: close its build
        // slots before the worker hears it is registered, so a pass that
        // applied the older caps takes none.
        if !review {
            self.shared.slots(&host).set_cap(0);
            self.shared.slots(&host).await_gauges();
        }
        let registered = Message::Registered {
            lease_secs: self.config.get().service.worker_lease_secs,
            stop,
            token_expires_at: expires_at,
        };
        if let Err(error) = connection.send(&registered) {
            dropped(&peer, &format!("`registered` could not be sent: {error}"));
            connection.close();
            return;
        }
        self.shared.workers.ack(&host);
        // The guards the register named, then those of each heartbeat the
        // cleanup takes: what the next heartbeat's guards are judged against.
        let mut named = guards.clone().map(|keys| Heard {
            keys,
            at_ms: crate::ports::job_runner::remote::now_ms(),
        });
        // Before the connection is anyone's to call through.
        let early = match settle {
            false => Ok(Vec::new()),
            true => self.clean_forgotten(
                &host,
                &connection,
                &mut reader,
                expires_at,
                &proof,
                &mut named,
            ),
        };
        let early = match early {
            Ok(early) => early,
            Err(error) => {
                dropped(&peer, &format!("removing its forgotten worktrees: {error}"));
                connection.close();
                return;
            }
        };
        // Before the connection is anyone's to call through: the job slots of
        // what the worker holds, so no job is admitted beside one it runs.
        if !deferred && let Err(error) = self.hold_jobs(&host, &jobs, guards.as_deref()) {
            eprintln!("yardd: holding {host}'s job slots: {error}");
            return refuse(format!("yardd could not read its store: {error}"));
        }
        if !self.shared.workers.insert(connection.clone()) {
            return refuse(format!("a worker for {host} is already connected"));
        }
        let version = sent.version.clone();
        self.shared.workers.note_sent(&host, sent);
        self.keep_worker(|store| store.worker_registered(&host, &version));
        drop(registering);
        // Lines read during the cleanup are taken now, each while the token
        // is live.
        for message in early {
            if connection
                .gated(|| {
                    if let Message::Capacity { test_threads, .. } = &message {
                        self.shared.workers.heard(&host, &message);
                        self.keep_worker(|store| store.worker_threads(&host, *test_threads));
                    }
                    let finished = matches!(message, Message::Finished { .. });
                    connection.receive(message);
                    if finished {
                        self.shared.wake.raise();
                    }
                })
                .is_none()
            {
                dropped(&peer, "its token was revoked or has expired");
                self.lost(&host, &connection);
                return;
            }
        }
        if !review {
            self.apply_ceiling(&host);
        }
        if settle {
            // A hold kept while the guards were unknown is checked each time
            // the worker names them.
            if let Some(named) = &guards {
                let freed = Store::open_configured(&self.config.get(), Arc::new(SystemClock))
                    .map_err(ServiceError::from)
                    .and_then(|store| {
                        super::dead_holds::drop_dead_holds(
                            &store,
                            &self.shared,
                            &self.config.get(),
                            &host,
                            named,
                            (&[], store.now().0),
                        )
                        .map_err(ServiceError::from)
                    });
                if let Err(error) = freed {
                    eprintln!("yardd: freeing {host}'s dead holds: {error}");
                }
            }
            self.reserve(&host, connection.clone(), jobs, guards);
        }
        // Opened at the first `log.append` or heartbeat that names guards, and
        // kept for the connection. Opened at the review worker's first answer,
        // and kept for the connection: what its receipts are written to. Then
        // the guards the worker last named on this connection.
        let mut stores: Stores = (None, None, named);
        // Each way out says why in yardd's log (t-719): a line it cannot
        // read, silence, the worker's own close, or its token.
        loop {
            let message = match read_message(&mut reader, MAX_LINE) {
                Ok(Some(message)) => message,
                Ok(None) => {
                    eprintln!("yardd: {host}'s worker closed its connection");
                    break;
                }
                Err(error) => {
                    dropped(&peer, &closed_by(&error));
                    break;
                }
            };
            // A worker registered with the file is closed at its first
            // heartbeat once a `worker:<host>` token is issued.
            if self.superseded(&proof, &host, &message) {
                refuse("a worker token was issued for this host: register with it".to_string());
                break;
            }
            // The token is checked at every line: once it is revoked or
            // expired, nothing the worker sends is taken, and the connection
            // closes (identities.md, amendment 2026-12-06).
            let taken = connection
                .gated(|| self.take(&connection, &host, review, expires_at, message, &mut stores));
            if taken.is_none() {
                dropped(&peer, "its token was revoked or has expired");
                break;
            }
        }
        self.lost(&host, &connection);
    }

    /// Keep what a worker sent, or when it went, so a restart of yardd still
    /// has it. A store that cannot be written is logged, not fatal.
    fn keep_worker(&self, write: impl FnOnce(&Store) -> Result<(), crate::store::StoreError>) {
        let result = Store::open_configured(&self.config.get(), Arc::new(SystemClock))
            .and_then(|store| write(&store));
        if let Err(error) = result {
            eprintln!("yardd: keeping a worker's state: {error}");
        }
    }

    /// Drop `connection` from the registry and note when the worker went,
    /// under the registration lock.
    fn lost(&self, host: &str, connection: &Arc<Connection>) {
        let _registering = self.shared.workers.registering();
        if self.shared.workers.remove(connection) {
            let at = crate::ports::job_runner::remote::now_ms();
            self.keep_worker(|store| store.worker_gone(host, at));
        }
    }

    /// Take one line from `host`'s registered worker.
    fn take(
        &self,
        connection: &Arc<Connection>,
        host: &str,
        review: bool,
        expires_at: Option<i64>,
        message: Message,
        stores: &mut Stores,
    ) {
        let (log_store, receipt_store, named) = stores;
        match message {
            Message::Heartbeat {
                seq,
                gauges,
                guards,
                ..
            } => {
                let ack = Message::HeartbeatAck {
                    seq,
                    token_expires_at: expires_at,
                };
                if connection.send(&ack).is_ok() {
                    self.shared.workers.ack(host);
                }
                // The host's guards and the builds waiting on memory or
                // disk read this reading until the next.
                if gauges.is_some() && !review {
                    self.shared.slots(host).set_gauges(gauges);
                }
                if !review {
                    let config = self.config.get();
                    super::dead_holds::beat(&config, &self.shared, host, guards, log_store, named);
                }
            }
            Message::LogAppend { job, from, events } => {
                match self.log_append(log_store, host, &job, from, &events) {
                    Ok((next, closed)) => {
                        let _ = connection.send(&Message::LogNext { job, next, closed });
                    }
                    Err(error) => {
                        eprintln!("yardd: storing {host}'s session log of {job}: {error}")
                    }
                }
            }
            message => {
                let capacity = matches!(message, Message::Capacity { .. });
                if let Message::Capacity { test_threads, .. } = &message {
                    self.shared.workers.heard(host, &message);
                    self.keep_worker(|store| store.worker_threads(host, *test_threads));
                }
                // Before the answer reaches the call that waits on it, so a
                // start that returns has its receipt written.
                if review {
                    self.receipt(receipt_store, connection, &message);
                }
                let finished = matches!(message, Message::Finished { .. });
                connection.receive(message);
                // A job's end frees what it held: the dispatcher looks at
                // once (worker.md section 1, `finished`).
                if finished {
                    self.shared.wake.raise();
                }
                if capacity && !review {
                    self.apply_ceiling(host);
                }
                // The review worker's job cap is known now.
                if capacity && review {
                    crate::dispatcher::apply_review_job_cap(&self.shared);
                }
            }
        }
    }

    /// Write the receipt the review worker's `message` gives, if it is one
    /// (identities.md, the amendment of 2026-12-06): a `started` answering a
    /// `launch`, a `find` answer with a handle, or a `result` answer, each
    /// carrying the nonce and head of the order the job dir keeps. Called
    /// only for a connection whose token resolved to [`REVIEW_WORKER`]. A
    /// `started` that answers no `launch` of this connection is for a job
    /// `yardd` never ordered on it, and is refused as one. A store that
    /// cannot be written writes no receipt, and the job gets no token and no
    /// count.
    fn receipt(&self, store: &mut Option<Store>, connection: &Connection, message: &Message) {
        let (id, asked) = match message {
            Message::Started { id, .. } | Message::Reply { id, .. } => (*id, connection.asked(*id)),
            _ => return,
        };
        let answer = match (message, &asked) {
            (
                Message::Started {
                    key, nonce, head, ..
                },
                asked,
            ) => {
                let ordered = asked
                    .as_ref()
                    .is_some_and(|(how, asked)| *how == ReceiptAnswer::Started && asked == key);
                if !ordered {
                    // No launch of this key waits on this connection: a job
                    // yardd did not order here, or a `started` replayed.
                    let why = format!("{key}: no launch of it waits on this connection");
                    eprintln!("yardd: refused a receipt from the review worker: {why}");
                    let refused = self
                        .receipt_store(store)
                        .map(|s| s.refuse_receipt(key, id, &why));
                    if let Some(Err(error)) = refused {
                        eprintln!("yardd: recording the refused receipt of {key}: {error}");
                    }
                    return;
                }
                let answer = ReviewAnswer {
                    key: key.clone(),
                    nonce: nonce.clone().unwrap_or_default(),
                    head: head.clone().unwrap_or_default(),
                };
                (ReceiptAnswer::Started, answer)
            }
            (Message::Reply { ok, .. }, Some((how, key)))
                if matches!(how, ReceiptAnswer::Find | ReceiptAnswer::Result) =>
            {
                let field = |name: &str| ok.get(name).and_then(serde_json::Value::as_str);
                let (Some(nonce), Some(head)) = (field("nonce"), field("head")) else {
                    return;
                };
                // A `find` that reports no job is not the positive answer a
                // receipt needs: the runner's `find` reads the handle as a
                // string, so only a string handle is a job found.
                if *how == ReceiptAnswer::Find && field("handle").is_none() {
                    return;
                }
                let answer = ReviewAnswer {
                    key: key.clone(),
                    nonce: nonce.to_string(),
                    head: head.to_string(),
                };
                (*how, answer)
            }
            _ => return,
        };
        let (how, answer) = answer;
        let Some(store) = self.receipt_store(store) else {
            return;
        };
        let label = format!(
            "{REVIEW_WORKER}@{}",
            connection
                .peer_ip()
                .unwrap_or_else(|| "unknown".to_string())
        );
        match store.record_receipt(&answer, how, &label, id) {
            Ok(Ok(_)) => {}
            Ok(Err(why)) => {
                if how == ReceiptAnswer::Started {
                    eprintln!("yardd: refused a receipt from the review worker: {why}");
                }
            }
            Err(error) => eprintln!("yardd: writing the receipt of {}: {error}", answer.key),
        }
    }

    /// The store receipts are written to, opened once for the connection;
    /// `None` when it cannot be opened.
    fn receipt_store<'s>(&self, store: &'s mut Option<Store>) -> Option<&'s Store> {
        if store.is_none() {
            match Store::open_configured(&self.config.get(), Arc::new(SystemClock)) {
                Ok(opened) => *store = Some(opened),
                Err(error) => {
                    eprintln!("yardd: no receipt can be written: {error}");
                    return None;
                }
            }
        }
        store.as_ref()
    }

    /// Store a `log.append` from `host`'s worker (`docs/design/harness.md`,
    /// section 3) and return the number its next batch for `job` must start
    /// at. A batch with no events only asks for that number. A job the store
    /// records on another host is refused: one worker never writes another
    /// host's log. The review worker's jobs are recorded on the lane's host,
    /// so it may write the log of a review side job only. An activation and
    /// its helper jobs have no host in the store: they are the service
    /// host's.
    fn log_append(
        &self,
        store: &mut Option<Store>,
        host: &str,
        job: &str,
        from: u64,
        events: &[serde_json::Value],
    ) -> Result<(u64, bool), String> {
        if store.is_none() {
            let opened = Store::open_configured(&self.config.get(), Arc::new(SystemClock))
                .map_err(|e| e.to_string())?;
            *store = Some(opened);
        }
        let Some(store) = store.as_ref() else {
            return Err("no store".to_string());
        };
        let kind = key_kind(job).ok_or_else(|| format!("{job} is not a job's key"))?;
        let review_side = matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
        let ran_on = store.job_host(job).map_err(|e| e.to_string())?;
        let theirs =
            if kind == JobKind::Helper && store.job_is_helper(job).map_err(|e| e.to_string())? {
                // Helpers have no run_id; their logs may arrive from their build host.
                true
            } else {
                match (host == REVIEW_WORKER, ran_on) {
                    (true, _) => review_side,
                    (false, Some(ran_on)) => ran_on == host,
                    // An activation, and the helper jobs it started (their rows
                    // have no run, t-1220), run on `[service] host`; any other job
                    // the store does not know is not this worker's to write.
                    (false, None) => {
                        host == self.config.get().service.host
                            && (kind == JobKind::Activation
                                || (kind == JobKind::Helper
                                    && store.job_is_helper(job).map_err(|e| e.to_string())?))
                    }
                }
            };
        if !theirs {
            return Err(format!("{job} did not run on {host}"));
        }
        let stored = match events.is_empty() {
            true => store.log_next(job),
            false => store.log_append(job, from, events),
        };
        let closed = stored.and_then(|next| Ok((next, store.job_ticket_closed(job)?)));
        closed.map_err(|e| e.to_string())
    }

    /// The keys of `jobs`, as a `register` lists them, that the worker must
    /// stop before it serves a call: each `running` or `pending` one whose
    /// ticket is closed, is being closed, or is not placed on `host` (a
    /// ticket `yard host forget` took from it is placed nowhere).
    fn stop_list(&self, host: &str, jobs: &[JobEntry]) -> Result<Vec<String>, StoreError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let closing = store.close_requested()?;
        let mut stop = Vec::new();
        for job in jobs {
            if !matches!(job.state, JobDirState::Running | JobDirState::Pending) {
                continue;
            }
            // An activation or a summary belongs to no ticket: its engine
            // ends it, at its limit or on a stop, so a register never stops
            // it for ticket 0. Nor a helper job, which the engine stops with
            // its activation.
            if matches!(
                key_kind(&job.key),
                Some(JobKind::Activation | JobKind::Summarise | JobKind::Helper)
            ) {
                continue;
            }
            let ticket = key_ticket(&job.key).and_then(|ticket| ticket.parse::<TicketId>().ok());
            let keep = match ticket {
                Some(ticket) => match store.ticket(ticket) {
                    Ok(row) => {
                        row.state == TicketState::Open
                            && !closing.contains(&ticket)
                            && dispatcher::placed(&store.events(ticket)?) == Some(host)
                    }
                    Err(StoreError::NoTicket(_)) => false,
                    Err(error) => return Err(error),
                },
                None => false,
            };
            if !keep {
                stop.push(job.key.clone());
            }
        }
        Ok(stop)
    }

    /// Send `remove_worktree` for each ticket `yard host forget` took from
    /// `host`, each that `yard ticket mark` moved off it and each closed one's
    /// host check worktrees ([`super::hosts::left_on`]), each answered before
    /// the next, ahead of any other call. A
    /// heartbeat is acked; any other line is returned, for the connection
    /// once it is in place. A failed removal ends the registration, so the
    /// worker connects again and the removal is retried: the connection is
    /// not anyone's to call through while a forgotten worktree remains.
    ///
    /// Each order and each line is under the connection's gate, as once it
    /// is in the table: a token revoked or expired meanwhile ends the
    /// registration, and a worker that registered with the file is closed at
    /// its heartbeat once a token is issued.
    fn clean_forgotten(
        &self,
        host: &str,
        connection: &Connection,
        reader: &mut impl BufRead,
        expires_at: Option<i64>,
        proof: &Proof,
        named: &mut Option<Heard>,
    ) -> Result<Vec<Message>, String> {
        let dead = || "the worker's token is no longer live".to_string();
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))
            .map_err(|e| e.to_string())?;
        let (tickets, checked) =
            super::hosts::left_on(&store, &self.config.get(), host).map_err(|e| e.to_string())?;
        let mut early = Vec::new();
        let mut beats_store = None;
        for ticket in tickets {
            let repo = store.ticket(ticket).map_err(|e| e.to_string())?.repo;
            // A returned ticket keeps its worktree here: its scratch
            // checkout alone goes.
            let call = match checked.contains(&ticket)
                && super::hosts::keeps_worktree_on(&store, ticket, host)
                    .map_err(|e| e.to_string())?
            {
                true => GitCall::RemoveScratchCheckout { repo },
                false => GitCall::RemoveWorktree { repo },
            };
            let id = connection.next_id();
            let call = Message::Git {
                id,
                ticket,
                base_branch: "main".to_string(),
                call,
                token: None,
            };
            connection
                .gated(|| connection.send(&call))
                .ok_or_else(dead)?
                .map_err(|e| e.to_string())?;
            loop {
                let message = match read_message(reader, MAX_LINE).map_err(|e| e.to_string())? {
                    None => return Err("the worker closed the connection".to_string()),
                    Some(message) => message,
                };
                if self.superseded(proof, host, &message) {
                    return Err("a worker token was issued for this host: register with it".into());
                }
                let step = connection
                    .gated(|| -> Result<bool, String> {
                        match message {
                            Message::Heartbeat {
                                seq,
                                gauges,
                                guards,
                                ..
                            } => {
                                connection
                                    .send(&Message::HeartbeatAck {
                                        seq,
                                        token_expires_at: expires_at,
                                    })
                                    .map_err(|e| e.to_string())?;
                                self.shared.workers.ack(host);
                                // As the main loop does: the worker's first
                                // reading often comes now, and the host takes
                                // no work until it is read.
                                if gauges.is_some() {
                                    self.shared.slots(host).set_gauges(gauges);
                                }
                                // And its guards, so the hold of one that
                                // ends meanwhile is freed at this heartbeat or
                                // the next.
                                let config = self.config.get();
                                super::dead_holds::beat(
                                    &config,
                                    &self.shared,
                                    host,
                                    guards,
                                    &mut beats_store,
                                    named,
                                );
                                Ok(false)
                            }
                            Message::Reply { id: got, .. } if got == id => Ok(true),
                            Message::Error { id: got, error } if got == id => Err(format!(
                                "removing {ticket}'s left worktree on {host}: {}",
                                error.message
                            )),
                            other => {
                                early.push(other);
                                Ok(false)
                            }
                        }
                    })
                    .ok_or_else(dead)??;
                if step {
                    break;
                }
            }
            super::hosts::note_removed(&store, &checked, ticket, host)
                .map_err(|e| e.to_string())?;
        }
        Ok(early)
    }

    /// Set the host's build slots to its caps now that its worker's ceiling
    /// changed, so builds already waiting or starting before the next tick
    /// see the new cap.
    fn apply_ceiling(&self, host: &str) {
        let applied =
            Store::open_configured(&self.config.get(), Arc::new(SystemClock)).and_then(|store| {
                dispatcher::apply_caps(&store, &self.config.get(), &self.shared, host)
            });
        if let Err(error) = applied {
            eprintln!("yardd: reading {host}'s caps: {error}");
        }
    }

    /// The host a `register` proves and how, or why it is refused. A lane
    /// host's worker proves a live `worker:<host>` token from the tokens
    /// table; while the store holds no row of that identity, the token in
    /// the file `[hosts.<name>] worker_token` names is taken instead
    /// (identities.md, amendment 2026-12-06).
    /// The first line, which should be a `register`; `None` at the end of
    /// the stream. A line over [`MAX_REGISTER`] is read whole only once the
    /// part before its `jobs` proves the token, and [`check`](Self::check)
    /// then checks the whole line as it does a short one.
    fn read_register(
        &self,
        reader: &mut BufReader<Deadline<'_, TcpStream>>,
    ) -> Result<Option<Message>, Unread> {
        let quiet = |error: std::io::Error| {
            Unread::Quiet(match error.kind() {
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => format!(
                    "sent no whole register within {} s",
                    self.register_timeout.as_secs_f64()
                ),
                _ => format!("reading its register failed: {error}"),
            })
        };
        let mut line = Vec::new();
        reader
            .by_ref()
            .take(MAX_REGISTER)
            .read_until(b'\n', &mut line)
            .map_err(quiet)?;
        // End of stream mid-line is no register: closed unanswered.
        if line.is_empty() || (!line.ends_with(b"\n") && (line.len() as u64) < MAX_REGISTER) {
            return Ok(None);
        }
        if !line.ends_with(b"\n") {
            let too_long = |reader: &mut dyn BufRead, why: &str| {
                let size = match drain_line(reader) {
                    Ok(more) => format!("{} bytes", MAX_REGISTER + more),
                    Err(_) => format!("over {MAX_REGISTER} bytes, how far over unknown"),
                };
                Unread::bare(format!(
                    "register line too long: {size}, the limit before its token is proven \
                     is {MAX_REGISTER}, and {why}"
                ))
            };
            let Some(head) = register_head(&line) else {
                return Err(too_long(reader, "its first part is not a register's head"));
            };
            if let Err(refusal) = self.check(&head) {
                let mut unread =
                    too_long(reader, &format!("its head is refused: {}", refusal.detail));
                // A refusal after the token is proven names its reason, as
                // it does for a short register.
                if let (true, Unread::Refused { reason, update, .. }) =
                    (refusal.proven, &mut unread)
                {
                    *reason = Some(refusal.detail);
                    *update = refusal.update.map(Box::new);
                }
                return Err(unread);
            }
            // The head proved the token: the rest has its own deadline, so
            // the time the check took is not the peer's.
            reader.get_mut().until = Some(Instant::now() + self.register_timeout);
            let mut rest = Vec::new();
            reader
                .by_ref()
                .take(MAX_LINE - MAX_REGISTER)
                .read_until(b'\n', &mut rest)
                .map_err(quiet)?;
            line.extend_from_slice(&rest);
            if !line.ends_with(b"\n") && line.len() as u64 >= MAX_LINE {
                return Err(Unread::bare(format!(
                    "register line too long: over the limit of {MAX_LINE} bytes"
                )));
            }
        }
        serde_json::from_slice(&line).map(Some).map_err(|error| {
            // The line is no JSON, so nothing in it can be a token: the
            // peer is told why (contracts.md, "Dropped connections").
            let detail = format!("malformed register: {error}");
            Unread::Refused {
                reason: Some(detail.clone()),
                detail,
                update: None,
            }
        })
    }

    fn check(&self, message: &Message) -> Result<(String, Proof), Refusal> {
        let Message::Register {
            host,
            token,
            version,
            build,
            scope,
            update,
            ..
        } = message
        else {
            return Err(Refusal::unproven(format!(
                "the first line was not register: {message:?}"
            )));
        };
        // Once the token is proven, a worker that cannot read yardd's
        // messages is told why, and the host shows it (t-719).
        let speaks = |host: &str, named: &dyn Fn() -> (Option<UpdateOrder>, Option<String>)| {
            let Some(reason) = skew(version, build) else {
                return Ok(());
            };
            let (update, says) = named();
            let reason = match says {
                Some(says) => format!("{reason}; {says}"),
                None => reason,
            };
            let sent = sent_of(version.clone(), build, Some(reason.clone()));
            self.shared.workers.note_sent(host, sent);
            Err(Refusal {
                update,
                ..Refusal::proven(reason)
            })
        };
        if scope.review {
            return self.check_review(token, || speaks(REVIEW_WORKER, &|| (None, None)));
        }
        let config = self.config.get();
        let Some(configured) = config.hosts.get(host) else {
            return Err(Refusal::unproven(format!(
                "host {host} is not in yard.toml"
            )));
        };
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))
            .map_err(|error| Refusal::unproven(format!("reading the store: {error}")))?;
        let unread = |error: StoreError| Refusal::unproven(format!("reading the store: {error}"));
        let identity = format!("worker:{host}");
        let hash = super::actor::hash(token);
        let proof = match store.token_by_hash(&hash).map_err(unread)? {
            Some(row) if row.identity == identity && row.live(store.now()) => Proof::Issued {
                id: row.id,
                hash,
                identity,
                expires_at: row.expires_at.map(|at| at.0),
            },
            Some(row) => {
                return Err(Refusal::unproven(format!(
                    "a token of {} that is not a live token of {identity}",
                    row.identity
                )));
            }
            None if !store.tokens_of(&identity).map_err(unread)?.is_empty() => {
                return Err(Refusal::unproven(format!(
                    "{identity} has issued tokens: its file's token is not taken"
                )));
            }
            None => {
                let Some(path) = configured.worker_token.as_ref() else {
                    return Err(Refusal::unproven(format!(
                        "host {host} has no issued token and no worker_token in yard.toml"
                    )));
                };
                let expected = expected_token(path).map_err(Refusal::unproven)?;
                if !same(expected.as_bytes(), token.as_bytes()) {
                    return Err(Refusal::unproven(format!("wrong token for host {host}")));
                }
                Proof::File
            }
        };
        speaks(host, &|| {
            let (helpers, tokens) = (&self.shared.helpers, &self.shared.tokens);
            helpers.refusing(&config, &store, tokens, host, update.as_ref())
        })?;
        Ok((host.clone(), proof))
    }

    /// The review worker's `register` (identities.md ticket 6): its token
    /// is a store token of [`REVIEW_WORKER`] with `scope.review`, and it is
    /// taken only once `yard review trust-on` has run. It connects as the
    /// host [`REVIEW_WORKER`].
    fn check_review(
        &self,
        token: &str,
        speaks: impl FnOnce() -> Result<(), Refusal>,
    ) -> Result<(String, Proof), Refusal> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))
            .map_err(|error| Refusal::unproven(format!("reading the store: {error}")))?;
        let hash = super::actor::hash(token);
        let Some(row) = token_live(&store, &hash, REVIEW_WORKER)
            .map_err(|error| Refusal::unproven(format!("reading the store: {error}")))?
        else {
            return Err(Refusal::unproven(
                "no live review worker token with review scope".to_string(),
            ));
        };
        speaks()?;
        if !store
            .review_trusted()
            .map_err(|e| Refusal::proven(e.to_string()))?
        {
            return Err(Refusal::proven(
                "review trust is off: run `yard review trust-on` first".to_string(),
            ));
        }
        let proof = Proof::Issued {
            id: row.id,
            hash,
            identity: REVIEW_WORKER.to_string(),
            expires_at: row.expires_at.map(|at| at.0),
        };
        Ok((REVIEW_WORKER.to_string(), proof))
    }

    /// The check a connection proven by `proof` runs at each line and each
    /// order: the token is still a live token of its identity. A store that
    /// cannot be read keeps nothing live.
    fn token_check(&self, proof: &Proof) -> Option<TokenLive> {
        let Proof::Issued { hash, identity, .. } = proof else {
            return None;
        };
        let (config, hash, identity) = (self.config.clone(), hash.clone(), identity.clone());
        Some(Arc::new(move || {
            Store::open_configured(&config.get(), Arc::new(SystemClock))
                .and_then(|store| token_live(&store, &hash, &identity))
                .is_ok_and(|row| row.is_some())
        }))
    }

    /// Whether `message` is a heartbeat of a worker that registered with the
    /// file once the store holds a `worker:<host>` row: it is closed there.
    fn superseded(&self, proof: &Proof, host: &str, message: &Message) -> bool {
        *proof == Proof::File
            && matches!(message, Message::Heartbeat { .. })
            && self.issued_since(host)
    }

    /// Whether the store now holds a `worker:<host>` row, so a worker that
    /// registered with the file is closed at its next heartbeat.
    fn issued_since(&self, host: &str) -> bool {
        Store::open_configured(&self.config.get(), Arc::new(SystemClock))
            .and_then(|store| store.tokens_of(&format!("worker:{host}")))
            .is_ok_and(|rows| !rows.is_empty())
    }

    /// On every registration of `host`, which lists its jobs as `listed`:
    /// settle the job slots of launches whose call failed with the connection
    /// (a job the worker lists is a job and keeps its slot; one it does not
    /// list never started), and, for the review worker, hold a slot for each
    /// unfinished job sent to it that it lists, running or pending, as
    /// `reserve_unfinished` does for a lane host's own. Nothing is admitted
    /// on the review worker before this, since no call goes through the
    /// connection until it is inserted (worker.md section 6a).
    fn hold_jobs(
        &self,
        host: &str,
        listed: &[JobEntry],
        guards: Option<&[String]>,
    ) -> Result<(), ServiceError> {
        let slots = self.shared.slots(host);
        let pending = |entry: &JobEntry| entry.state == JobDirState::Pending;
        // A lost job holds no slot: its supervisor died, and nothing runs.
        let keys: Vec<(String, bool)> = listed
            .iter()
            .filter(|entry| entry.state != JobDirState::Lost)
            .map(|entry| (entry.key.clone(), pending(entry)))
            .collect();
        slots.reconcile_jobs(&keys);
        if host != REVIEW_WORKER {
            // A registration after the first: a job it no longer has is lost.
            return super::pass::end_lost(&self.config.get(), host, &self.shared, listed)
                .map_err(ServiceError::from);
        }
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        super::pass::hold_review_jobs(&store, &self.config.get(), &slots, listed, guards)
    }

    /// On a host's first registration, hold its unfinished jobs' build slots
    /// as its `register` listed them, and the slots of the guards it named
    /// still running, then let passes launch there. Runs on its own
    /// thread: its calls need this connection's reader running. A failure is
    /// retried while `connection` lives; a new connection starts it again.
    fn reserve(
        &self,
        host: &str,
        connection: Arc<Connection>,
        listed: Vec<JobEntry>,
        guards: Option<Vec<String>>,
    ) {
        if !self.shared.lock().awaiting.contains(host) {
            return;
        }
        let (config, yard) = (self.config.get(), self.yard.clone());
        let (shared, workers, host) = (
            self.shared.clone(),
            self.shared.workers.clone(),
            host.to_string(),
        );
        std::thread::spawn(move || {
            let attempt = || -> Result<(), ServiceError> {
                let store = Store::open_configured(&config, Arc::new(SystemClock))?;
                let policy = live_ports(&config, &yard, None, &TokenCache::default())?.jobs;
                let jobs = RemoteJobRunner {
                    workers: workers.clone(),
                    host: host.clone(),
                    lane_token: crate::ports::job_runner::remote::no_lane_token(),
                    policy,
                    review: None,
                    order_review: None,
                    send_mid_run: crate::config::Host::sends_mid_run(&config, &host),
                };
                reserve_unfinished(
                    &store,
                    &config,
                    &host,
                    &shared,
                    &jobs,
                    Some(&listed),
                    guards.as_deref(),
                )
            };
            let what = format!("reserving jobs on {host}");
            if retry_while(|| connection.alive(), RESERVE_RETRY, &what, attempt) {
                shared.lock().awaiting.remove(&host);
            }
        });
    }
}

/// The live token of `identity` whose hash is `hash`, if the store holds
/// one: not revoked, not expired, and for the review worker of review
/// scope.
fn token_live(
    store: &Store,
    hash: &str,
    identity: &str,
) -> Result<Option<crate::store::Token>, StoreError> {
    let now = store.now();
    Ok(store.token_by_hash(hash)?.filter(|row| {
        row.live(now)
            && row.identity == identity
            && (identity != REVIEW_WORKER || row.scope["review"] == true)
    }))
}

/// Why a first line was not taken: `Quiet` closes the connection unanswered
/// (the peer sent nothing whole in time), `Refused` answers `refused`. Each
/// detail goes to yardd's log.
enum Unread {
    Quiet(String),
    /// `reason` is what the peer is told: none says only `refused`, as
    /// before its token is proven.
    Refused {
        detail: String,
        reason: Option<String>,
        update: Option<Box<UpdateOrder>>,
    },
}

impl Unread {
    fn bare(detail: String) -> Unread {
        Unread::Refused {
            detail,
            reason: None,
            update: None,
        }
    }
}

/// What a `register` line cut short in its `jobs` says before them: the
/// `register` with no jobs, or `None` when `prefix` is not that. `jobs` is
/// the last field a worker writes, and `,"jobs":[` cannot occur inside a
/// JSON string, whose quotes are escaped.
fn register_head(prefix: &[u8]) -> Option<Message> {
    const JOBS: &[u8] = b",\"jobs\":[";
    let at = prefix.windows(JOBS.len()).position(|w| w == JOBS)?;
    let mut head = prefix[..at].to_vec();
    head.extend_from_slice(b",\"jobs\":[]}");
    match serde_json::from_slice(&head).ok()? {
        message @ Message::Register { .. } => Some(message),
        _ => None,
    }
}

/// Read and drop the rest of a line, by the reader's deadline and at most
/// to [`MAX_LINE`] in all, so the size can be logged: how many bytes it
/// held, its newline included. A rest longer than that is an error.
fn drain_line(reader: &mut dyn BufRead) -> std::io::Result<u64> {
    let mut count = 0u64;
    loop {
        if count > MAX_LINE - MAX_REGISTER {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(count);
        }
        let (used, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(at) => (at + 1, true),
            None => (buf.len(), false),
        };
        reader.consume(used);
        count += used as u64;
        if done {
            return Ok(count);
        }
    }
}

/// Read one message of at most `max` bytes; `None` at the end of the
/// stream.
fn read_message(reader: &mut impl BufRead, max: u64) -> std::io::Result<Option<Message>> {
    let line = read_line_max(reader, max)?;
    if line.is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&line).map(Some).map_err(|error| {
        let kind = serde_json::from_str::<serde_json::Value>(&line)
            .ok()
            .and_then(|value| value.get("type")?.as_str().map(str::to_string));
        let what = match kind {
            Some(kind) => format!("a `{kind}` message it could not read"),
            None => "a line that is no message".to_string(),
        };
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{what} ({} bytes): {error}", line.len()),
        )
    })
}

/// Why a worker that sent `version` and `build` cannot be served, or `None`
/// when it runs yardd's version. The version names the commit built, and
/// workers deploy at yardd's commit, so it is the only gate (t-960): a
/// `protocol` an older worker still sends is ignored.
fn skew(version: &str, build: &str) -> Option<String> {
    let build = match build {
        "" => UNKNOWN_BUILD,
        build => build,
    };
    (version != VERSION).then(|| {
        format!("worker build {build} ({version}) is not yardd's {BUILD} ({VERSION}): upgrade the worker")
    })
}

/// What a worker's `register` says of itself, as `GET /api/system` and
/// `yard status` show it.
fn sent_of(version: String, build: &str, refused: Option<String>) -> WorkerSent {
    WorkerSent {
        version,
        threads: None,
        build: Some(match build {
            "" => UNKNOWN_BUILD.to_string(),
            build => build.to_string(),
        }),
        refused,
    }
}

/// Why reading a registered worker's next line failed, for yardd's log.
fn closed_by(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
            "the worker was silent past the heartbeat timeout".to_string()
        }
        std::io::ErrorKind::InvalidData => error.to_string(),
        _ => format!("reading from it failed: {error}"),
    }
}

/// Run `attempt` until it succeeds (`true`), pausing `pause` after each
/// failure, or until `alive` is false (`false`).
fn retry_while<E: std::fmt::Display>(
    alive: impl Fn() -> bool,
    pause: Duration,
    what: &str,
    mut attempt: impl FnMut() -> Result<(), E>,
) -> bool {
    while alive() {
        match attempt() {
            Ok(()) => return true,
            Err(error) => eprintln!("yardd: {what}: {error}"),
        }
        std::thread::sleep(pause);
    }
    false
}

/// Whether two byte strings are equal, in time that depends only on their
/// lengths.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::wait::{self, wait_until};

    mod dead_holds;
    mod drops;
    mod review_run_hold;
    use std::cell::Cell;
    use std::io::{Read, Write};

    #[test]
    fn a_placed_helpers_log_is_accepted_from_a_remote_build_host() {
        let (store, _) = crate::store::testing::as_running_activation(
            crate::store::testing::store().0,
            "coordinator",
        );
        let helper = store.new_helper("model-a").unwrap();
        store
            .place_helper(helper.id, "example/widgets", "build-host")
            .unwrap();
        let dir = crate::testing::TempDir::new("worker-log", "slot-helper");
        let config = config(dir.path(), "127.0.0.1:0", TOKEN);
        let service_host = config.service.host.clone();
        let listener = serving(config.into(), Arc::new(Shared::new(1)));
        let mut store = Some(store);
        let events = [serde_json::json!({"kind": "said", "text": "hello"})];
        assert_eq!(
            listener
                .log_append(&mut store, "build-host", &helper.key, 0, &events)
                .unwrap(),
            (1, false)
        );
        assert_eq!(store.as_ref().unwrap().log_next(&helper.key).unwrap(), 1);
        assert_eq!(
            listener
                .log_append(&mut store, &service_host, &helper.key, 1, &[])
                .unwrap(),
            (1, false)
        );
    }

    const TOKEN: &str = "a-worker-token-of-thirty-two-byt";

    /// A listener on `config` and `shared`, with the production timeouts.
    fn serving(config: crate::config::Live, shared: Arc<Shared>) -> Listener {
        let (yard, silence) = (PathBuf::from("yard"), SILENCE);
        let register_timeout = REGISTER_TIMEOUT;
        Listener {
            config,
            yard,
            shared,
            silence,
            register_timeout,
        }
    }

    /// A connection to the listener at `addr` whose reads give up after the
    /// shared test wait bound ([`wait::bound`]). A reply that never comes
    /// still fails the test, through [`reply`].
    fn connect(addr: &str) -> TcpStream {
        let stream = TcpStream::connect(addr).unwrap();
        stream.set_read_timeout(Some(wait::bound())).unwrap();
        stream
    }

    /// The next line yardd sends on `reader`: `what` names it in the panic
    /// when it does not arrive.
    fn reply(reader: &mut impl BufRead, what: &str) -> String {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => panic!("yardd closed the connection before the {what}"),
            Ok(_) => line,
            Err(error) => panic!("no {what} from yardd within {:?}: {error}", wait::bound()),
        }
    }

    /// A listener on a fresh loopback port whose lane-host token file holds
    /// `token`, and its address.
    fn listening(name: &str, token: &str) -> (PathBuf, String) {
        let (dir, addr, _) = listening_counted(name, token);
        (dir, addr)
    }

    /// [`listening`], and the count of unregistered places the listener holds.
    fn listening_counted(name: &str, token: &str) -> (PathBuf, String, Arc<AtomicUsize>) {
        let dir = crate::testing::temp_path(&format!("listen-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let config = config(&dir, &addr, token);
        let listener = serving(config.into(), Arc::new(Shared::new(1)));
        let open = Arc::new(AtomicUsize::new(0));
        let counting = open.clone();
        std::thread::spawn(move || listener.serve_counting(tcp, counting));
        (dir, addr, open)
    }

    fn config(dir: &Path, listen: &str, token: &str) -> Config {
        let file = dir.join("yardd.token");
        std::fs::write(&file, token).unwrap();
        let text = crate::config::testing::text("yard.db")
            .replacen(
                "builds = 1\n",
                &format!("builds = 1\nworker_token = {file:?}\n"),
                1,
            )
            .replacen(
                "backup_keep = 6\n",
                &format!("backup_keep = 6\nworker_listen = \"{listen}\"\n"),
                1,
            );
        Config::parse(&text, dir).unwrap()
    }

    /// Send a `register` for `host` with `token` from a worker of this build
    /// and return yardd's answer line.
    fn register_now(addr: &str, host: &str, token: &str) -> String {
        register_as(addr, host, token, VERSION, BUILD)
    }

    /// Send the `register` of a worker from before t-960, at yardd's
    /// version: it still sends a `protocol` and no `build`. Return yardd's
    /// answer line.
    fn register(addr: &str, host: &str, token: &str) -> String {
        let line = register_line(host, token, VERSION, "").replacen(
            "\"type\":\"register\",",
            "\"type\":\"register\",\"protocol\":20,",
            1,
        );
        assert!(line.contains("\"protocol\":20"), "{line}");
        send_register(addr, &line)
    }

    /// Send a `register` for `host` with `token` from a worker at `version`
    /// and `build`, and return yardd's answer line.
    fn register_as(addr: &str, host: &str, token: &str, version: &str, build: &str) -> String {
        send_register(addr, &register_line(host, token, version, build))
    }

    fn register_line(host: &str, token: &str, version: &str, build: &str) -> String {
        Message::Register {
            host: host.to_string(),
            token: token.to_string(),
            version: version.to_string(),
            build: build.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
            guards: Some(Vec::new()),
            update: None,
            jobs: Vec::new(),
            pinned: false,
            tools: None,
            scope: Default::default(),
        }
        .line()
    }

    fn send_register(addr: &str, line: &str) -> String {
        let mut stream = connect(addr);
        stream.write_all(line.as_bytes()).unwrap();
        reply(&mut BufReader::new(stream), "answer to the register")
    }

    /// A register naming guards, made by `guards`, of `host` over a new
    /// connection; its answer is read, and the stream returned to keep open.
    fn register_with(addr: &str, guards: Option<Vec<String>>) -> TcpStream {
        let mut stream = connect(addr);
        let message = Message::Register {
            host: "lane-host".to_string(),
            token: TOKEN.to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
            guards,
            update: None,
            jobs: Vec::new(),
            pinned: false,
            tools: None,
            scope: Default::default(),
        };
        stream.write_all(message.line().as_bytes()).unwrap();
        let answer = reply(&mut BufReader::new(stream.try_clone().unwrap()), "answer");
        assert!(answer.contains("registered"), "{answer}");
        stream
    }

    /// A worker holding many finished job dirs still registers: its register
    /// line passes `MAX_REGISTER`.
    #[test]
    fn a_register_over_the_line_limit_still_registers() {
        let (dir, addr) = listening("long-register", TOKEN);
        let message = Message::Register {
            host: "lane-host".to_string(),
            token: TOKEN.to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
            guards: Some(Vec::new()),
            update: None,
            jobs: (0..2000)
                .map(|n| JobEntry {
                    key: format!("job-directory-key-{n:08}"),
                    state: JobDirState::Ended,
                    tools: None,
                })
                .collect(),
            pinned: false,
            tools: None,
            scope: Default::default(),
        };
        let line = message.line();
        assert!(line.len() as u64 > MAX_REGISTER, "{}", line.len());
        let mut stream = connect(&addr);
        stream.write_all(line.as_bytes()).unwrap();
        let answer = reply(&mut BufReader::new(stream), "answer to the long register");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(answer.contains("registered"), "{answer}");
    }

    /// A register of `jobs` ended job dirs signed with `token`.
    fn long_register(token: &str, jobs: usize) -> String {
        Message::Register {
            host: "lane-host".to_string(),
            token: token.to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
            guards: Some(Vec::new()),
            update: None,
            jobs: (0..jobs)
                .map(|n| JobEntry {
                    key: format!("job-directory-key-{n:08}"),
                    state: JobDirState::Ended,
                    tools: None,
                })
                .collect(),
            pinned: false,
            tools: None,
            scope: Default::default(),
        }
        .line()
    }

    /// A line over `MAX_REGISTER` whose head does not prove the token is
    /// answered `refused`, not closed in silence, and its rest is not
    /// kept.
    #[test]
    fn a_long_register_with_a_wrong_token_is_refused() {
        let (dir, addr) = listening("long-wrong-token", TOKEN);
        let line = long_register("not-the-worker-token-of-32-bytes", 2000);
        assert!(line.len() as u64 > MAX_REGISTER, "{}", line.len());
        let mut stream = connect(&addr);
        stream.write_all(line.as_bytes()).unwrap();
        refused_and_closed(&mut BufReader::new(stream), "refusal of the long register");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A long register whose token is proven but whose version is skewed
    /// is told the version, as a short one is.
    #[test]
    fn a_long_register_with_a_skewed_version_is_told_why() {
        let (dir, addr) = listening("long-skew", TOKEN);
        let line = long_register(TOKEN, 2000).replacen(
            &format!("\"version\":\"{VERSION}\""),
            "\"version\":\"0.0.0-skew\"",
            1,
        );
        assert!(line.contains("0.0.0-skew"));
        assert!(line.len() as u64 > MAX_REGISTER, "{}", line.len());
        let mut stream = connect(&addr);
        stream.write_all(line.as_bytes()).unwrap();
        let answer = reply(
            &mut BufReader::new(stream),
            "refusal of the skewed register",
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(answer.contains("\"type\":\"refused\""), "{answer}");
        assert!(answer.contains("(0.0.0-skew) is not yardd's"), "{answer}");
    }

    /// A worker from before t-960 still sends a `protocol`: at yardd's
    /// version it registers, the field ignored, its build shown as unknown.
    #[test]
    fn a_register_with_a_protocol_at_yardds_version_registers() {
        let (dir, addr, shared, _config) = issued_listener("old-protocol", true);
        let answer = register(&addr, "lane-host", TOKEN);
        assert!(answer.contains("registered"), "{answer}");
        wait_until("the lane host's worker noted", || {
            shared.workers.sent("lane-host").is_some()
        });
        let sent = shared.workers.sent("lane-host").unwrap();
        assert_eq!(sent.build.as_deref(), Some(UNKNOWN_BUILD));
        assert_eq!(sent.refused, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A worker at another version is refused once its token is proven,
    /// with both builds and versions named, and the host shows it as not
    /// connected with that reason and the worker's build (t-719, t-960).
    #[test]
    fn a_register_of_another_version_is_refused_naming_both_builds() {
        let (dir, addr, shared, config) = issued_listener("other-version", true);
        let clock: Arc<dyn crate::ports::clock::Clock> = Arc::new(SystemClock);
        let status = || crate::service::server::status(&config, &clock, &shared).unwrap();
        let other = "0.1.0+170a8577aaaa";
        let answer = register_as(&addr, "lane-host", TOKEN, other, "170a8577");
        let wanted = format!(
            "worker build 170a8577 ({other}) is not yardd's {BUILD} ({VERSION}): \
             upgrade the worker"
        );
        assert!(answer.contains("\"type\":\"refused\""), "{answer}");
        assert!(answer.contains(&wanted), "{answer}");
        assert!(shared.workers.get("lane-host").is_none());
        let sent = shared
            .workers
            .sent("lane-host")
            .expect("the refused worker is noted");
        assert_eq!(sent.build.as_deref(), Some("170a8577"));
        assert_eq!(sent.refused.as_deref(), Some(wanted.as_str()));
        let (value, text) = status();
        assert!(
            text.contains(&format!("; worker build 170a8577; refused: {wanted}")),
            "{text}"
        );
        assert!(!text.contains("protocol"), "{text}");
        let lane = |value: &serde_json::Value| {
            value["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|host| host["name"] == "lane-host")
                .unwrap()
                .clone()
        };
        assert_eq!(lane(&value)["connected"], serde_json::json!(false));
        assert_eq!(
            lane(&value)["worker"]["build"],
            serde_json::json!("170a8577")
        );
        assert_eq!(lane(&value)["worker"]["refused"], serde_json::json!(wanted));
        assert!(lane(&value)["worker"].get("protocol").is_none());
        // A worker of this build registers, and the refusal is gone.
        assert!(register_now(&addr, "lane-host", TOKEN).contains("registered"));
        // yardd notes the worker just after its `registered` goes out.
        wait_until("the lane host's new worker noted", || {
            shared
                .workers
                .sent("lane-host")
                .is_some_and(|sent| sent.refused.is_none())
        });
        let sent = shared.workers.sent("lane-host").unwrap();
        assert_eq!(sent.build.as_deref(), Some(BUILD));
        assert_eq!(sent.refused, None);
        let (_, text) = status();
        assert!(text.contains(&format!("; worker build {BUILD}")), "{text}");
        assert!(!text.contains("refused:"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The version is read only after the token: an old worker with a wrong
    /// token is told only `refused`, and the host notes nothing of it.
    #[test]
    fn an_old_worker_with_a_wrong_token_is_told_only_refused() {
        let (dir, addr, shared, _config) = issued_listener("old-wrong-token", true);
        let answer = register(&addr, "lane-host", "a-wrong-token");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(answer.contains("\"type\":\"refused\""), "{answer}");
        assert!(!answer.contains("upgrade"), "{answer}");
        assert_eq!(shared.workers.sent("lane-host"), None);
    }

    /// A line yardd cannot read names the message type it carried, for the
    /// log line that says why the connection closed; silence says silence.
    #[test]
    fn why_a_connection_closed_names_the_message_or_the_silence() {
        let line = "{\"type\":\"no_such_call\",\"id\":3}\n";
        let error = read_message(&mut line.as_bytes(), MAX_LINE).unwrap_err();
        let why = closed_by(&error);
        assert!(
            why.contains("a `no_such_call` message it could not read"),
            "{why}"
        );
        let error = read_message(&mut "not json\n".as_bytes(), MAX_LINE).unwrap_err();
        assert!(closed_by(&error).contains("a line that is no message"));
        let silent = std::io::Error::from(std::io::ErrorKind::WouldBlock);
        assert!(
            closed_by(&silent).contains("silent"),
            "{}",
            closed_by(&silent)
        );
    }

    /// A line over `MAX_REGISTER` that is no register at all is refused.
    #[test]
    fn a_long_line_that_is_not_a_register_is_refused() {
        let (dir, addr) = listening("long-garbage", TOKEN);
        let mut line = "x".repeat(MAX_REGISTER as usize * 2);
        line.push('\n');
        let mut stream = connect(&addr);
        stream.write_all(line.as_bytes()).unwrap();
        refused_and_closed(&mut BufReader::new(stream), "refusal of the long line");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_register_head_is_what_comes_before_its_jobs() {
        let line = long_register(TOKEN, 3);
        let cut = line.find("job-directory-key-00000001").unwrap();
        let Some(Message::Register { token, jobs, .. }) = register_head(&line.as_bytes()[..cut])
        else {
            panic!("no head in {line}");
        };
        assert_eq!(token, TOKEN);
        assert!(jobs.is_empty());
        assert!(register_head(b"{\"type\":\"heartbeat\",\"jobs\":[").is_none());
        assert!(register_head(b"xxxx").is_none());
    }

    /// A register that lists `keys` as running jobs: the keys the answer
    /// tells the worker to stop.
    fn stopped_of(name: &str, keys: &[&str]) -> Vec<String> {
        let (dir, addr) = listening(name, TOKEN);
        let message = Message::Register {
            host: "lane-host".to_string(),
            token: TOKEN.to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
            guards: Some(Vec::new()),
            update: None,
            jobs: keys
                .iter()
                .map(|key| JobEntry {
                    key: key.to_string(),
                    state: JobDirState::Running,
                    tools: None,
                })
                .collect(),
            pinned: false,
            tools: None,
            scope: Default::default(),
        };
        let mut stream = connect(&addr);
        stream.write_all(message.line().as_bytes()).unwrap();
        let line = reply(&mut BufReader::new(stream), "answer to the register");
        let _ = std::fs::remove_dir_all(&dir);
        match serde_json::from_str::<Message>(&line).unwrap() {
            Message::Registered { stop, .. } => stop,
            other => panic!("{other:?}"),
        }
    }

    /// Send the review worker's `register`, with `scope.review`, and return
    /// yardd's answer line.
    fn register_review(addr: &str, token: &str) -> String {
        let mut stream = connect(addr);
        let message = Message::Register {
            host: "review".to_string(),
            token: token.to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("review"),
            guards: Some(Vec::new()),
            update: None,
            jobs: Vec::new(),
            pinned: false,
            tools: None,
            scope: crate::worker::protocol::Scope { review: true },
        };
        stream.write_all(message.line().as_bytes()).unwrap();
        reply(&mut BufReader::new(stream), "answer to the register")
    }

    /// A `worker:review` token in the store of the listener in `dir`.
    fn review_token(dir: &Path, addr: &str) -> String {
        let store = Store::open_configured(&config(dir, addr, TOKEN), Arc::new(SystemClock));
        let token = "yard_worker_review-token-for-the-listener-test";
        let new = crate::store::NewToken {
            identity: REVIEW_WORKER.to_string(),
            hash: super::super::actor::hash(token),
            scope: serde_json::json!({"review": true}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        store.unwrap().issue_token(&new, "admin").unwrap();
        token.to_string()
    }

    /// A listener for `name` with its shared state and config. Without
    /// `file`, yardd's host holds no token file for the lane host.
    fn issued_listener(name: &str, file: bool) -> (PathBuf, String, Arc<Shared>, Config) {
        let dir = crate::testing::temp_path(&format!("yard-issued-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let config = config(&dir, &addr, TOKEN);
        if !file {
            std::fs::remove_file(dir.join("yardd.token")).unwrap();
        }
        let shared = Arc::new(Shared::new(1));
        let listener = serving(config.clone().into(), shared.clone());
        std::thread::spawn(move || listener.serve(tcp));
        (dir, addr, shared, config)
    }

    fn store_of(config: &Config) -> Store {
        Store::open_configured(config, Arc::new(SystemClock)).unwrap()
    }

    /// Issue `token` to `identity`, expiring `expires_at` ms from now.
    fn issue(config: &Config, identity: &str, token: &str, expires_in: Option<i64>) -> i64 {
        let store = store_of(config);
        let now = store.now().0;
        let new = crate::store::NewToken {
            identity: identity.to_string(),
            hash: super::super::actor::hash(token),
            scope: serde_json::json!({}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: expires_in.map(|ms| crate::types::Timestamp(now + ms)),
        };
        store.issue_token(&new, "admin").unwrap().id
    }

    /// A worker link to `addr` registered for the lane host with `token`:
    /// the stream, its reader and yardd's answer line.
    fn link(addr: &str, token: &str) -> (TcpStream, BufReader<TcpStream>, String) {
        link_with(addr, token, Vec::new())
    }

    /// [`link`], with `jobs` in the worker's job directories.
    fn link_with(
        addr: &str,
        token: &str,
        jobs: Vec<JobEntry>,
    ) -> (TcpStream, BufReader<TcpStream>, String) {
        let mut stream = connect(addr);
        let message = Message::Register {
            host: "lane-host".to_string(),
            token: token.to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
            guards: Some(Vec::new()),
            update: None,
            jobs,
            pinned: false,
            tools: None,
            scope: Default::default(),
        };
        stream.write_all(message.line().as_bytes()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let line = reply(&mut reader, "answer to the register");
        (stream, reader, line)
    }

    fn beat(seq: u64) -> String {
        Message::Heartbeat {
            seq,
            running: 0,
            gauges: None,
            guards: None,
        }
        .line()
    }

    /// The link sent `refused` and then closed.
    fn refused_and_closed(reader: &mut BufReader<TcpStream>, what: &str) {
        let line = reply(reader, what);
        assert!(line.contains("\"type\":\"refused\""), "{line}");
        let mut rest = String::new();
        assert_eq!(reader.read_line(&mut rest).unwrap(), 0, "{rest}");
    }

    /// The lane host's link, once yardd has put it in the table.
    fn held(shared: &Shared) -> Arc<Connection> {
        wait_until("the lane host's link in the table", || {
            shared.workers.get("lane-host").is_some()
        });
        shared.workers.get("lane-host").unwrap()
    }

    /// A `finished` about `key`, as the worker sends it.
    fn finished(key: &str) -> String {
        use crate::ports::job_runner::JobOutput;
        use crate::worker::protocol::Ended;
        Message::Finished {
            key: key.to_string(),
            ended: Ended {
                manifest: None,
                state: crate::ports::job_runner::JobState::Failed,
                exit: "exit 1".to_string(),
                log: "stdout".to_string(),
                tokens: None,
                usage: Default::default(),
                cut: false,
                output: JobOutput::Check {
                    failed: Vec::new(),
                    failed_on_base: Vec::new(),
                    exit: "exit 1".to_string(),
                    flaky: Vec::new(),
                    running: Vec::new(),
                    base_timed_out: false,
                    token_lost: false,
                    test_report: None,
                },
                files: Vec::new(),
            },
        }
        .line()
    }

    fn gone(shared: &Shared) {
        wait_until("the lane host's link to leave the table", || {
            shared.workers.get("lane-host").is_none()
        });
    }

    /// A server over `shared`, for `yard` commands as the caller would send them.
    fn server(config: &Config, shared: &Arc<Shared>) -> crate::service::server::Server {
        let lanes = crate::service::LiveLanes {
            config: config.clone().into(),
            yard: PathBuf::from("yard"),
            workers: shared.workers.clone(),
            tokens: Default::default(),
            lane_tokens: Default::default(),
        };
        crate::service::server::Server {
            config: config.clone().into(),
            clock: Arc::new(SystemClock),
            lanes: Arc::new(lanes),
            shared: shared.clone(),
            request_timeout: Duration::from_secs(30),
            response_timeout: Duration::from_secs(30),
        }
    }

    fn request(argv: &[&str]) -> crate::service::server::Request {
        let cli = <crate::cli::Cli as clap::Parser>::try_parse_from(argv).unwrap();
        crate::cli::request(&cli.command).unwrap()
    }

    const ISSUED: &str = "yard_worker_lane-host-issued-token-for-tests";
    const DAY: i64 = 24 * 60 * 60 * 1000;

    /// Identities 22: `register` takes a live `worker:<host>` token for its
    /// own host and answers with its expiry. Once a row exists the file is
    /// refused, and so are another identity's token, another host's, and a
    /// revoked one.
    #[test]
    fn register_takes_the_host_s_issued_token_and_refuses_others() {
        let (_dir, addr, shared, config) = issued_listener("register", true);
        let (_s, _r, line) = link(&addr, TOKEN);
        assert!(line.contains("registered"), "{line}");
        assert!(!line.contains("token_expires_at"), "{line}");
        held(&shared);
        drop((_s, _r));
        gone(&shared);

        let id = issue(&config, "worker:lane-host", ISSUED, Some(30 * DAY));
        let line = register_now(&addr, "lane-host", TOKEN);
        assert!(
            line.contains("refused"),
            "the file, once a row exists: {line}"
        );
        let (_s, _r, line) = link(&addr, ISSUED);
        assert!(line.contains("registered"), "{line}");
        assert!(line.contains("token_expires_at"), "{line}");
        held(&shared);
        drop((_s, _r));
        gone(&shared);

        let other = "yard_worker_other-host-token-for-the-tests";
        issue(&config, "worker:other-host", other, None);
        assert!(register_now(&addr, "lane-host", other).contains("refused"));
        let role = "yard_role_flywheel-token-for-the-worker-tests";
        issue(&config, "role:flywheel", role, None);
        assert!(register_now(&addr, "lane-host", role).contains("refused"));

        store_of(&config)
            .revoke_tokens(&crate::store::Revoke::Id(id), "admin")
            .unwrap();
        assert!(register_now(&addr, "lane-host", ISSUED).contains("refused"));
    }

    /// yardd starts with no token file; with no row either, every register
    /// is refused until a token is issued.
    #[test]
    fn with_no_file_yardd_starts_and_registers_once_a_token_is_issued() {
        let (_dir, addr, _shared, config) = issued_listener("no-file", false);
        check_tokens(&config, &store_of(&config)).unwrap();
        assert!(register_now(&addr, "lane-host", TOKEN).contains("refused"));
        assert_eq!(
            token_state(&store_of(&config), "lane-host").unwrap(),
            Some(TokenState::NotIssued)
        );
        issue(&config, "worker:lane-host", ISSUED, None);
        assert!(register_now(&addr, "lane-host", ISSUED).contains("registered"));
    }

    /// A link taken on the file keeps its acks until a row appears, and
    /// closes at the next heartbeat after.
    #[test]
    fn a_link_on_the_file_closes_at_the_heartbeat_after_a_token_is_issued() {
        let (_dir, addr, shared, config) = issued_listener("file-link", true);
        let (mut stream, mut reader, line) = link(&addr, TOKEN);
        assert!(line.contains("registered"), "{line}");
        stream.write_all(beat(1).as_bytes()).unwrap();
        assert!(reply(&mut reader, "ack").contains("heartbeat_ack"));
        issue(&config, "worker:lane-host", ISSUED, None);
        stream.write_all(beat(2).as_bytes()).unwrap();
        refused_and_closed(&mut reader, "refusal after the issue");
        gone(&shared);
    }

    /// After a revoke no line is taken: the heartbeat gets no ack and a
    /// `finished` sent before it is not recorded.
    #[test]
    fn after_a_revoke_no_line_from_the_worker_is_taken() {
        let (_dir, addr, shared, config) = issued_listener("revoked", true);
        let id = issue(&config, "worker:lane-host", ISSUED, None);
        let (mut stream, mut reader, line) = link(&addr, ISSUED);
        assert!(line.contains("registered"), "{line}");
        stream.write_all(beat(1).as_bytes()).unwrap();
        assert!(reply(&mut reader, "ack").contains("heartbeat_ack"));
        let connection = held(&shared);

        store_of(&config)
            .revoke_tokens(&crate::store::Revoke::Id(id), "admin")
            .unwrap();
        let finished = finished("t-1-check-1-1");
        stream
            .write_all(format!("{finished}{}", beat(2)).as_bytes())
            .unwrap();
        refused_and_closed(&mut reader, "refusal of the finished");
        assert!(!connection.has_finished("t-1-check-1-1"));
        gone(&shared);
    }

    /// `yard token revoke --identity worker:<host>` closes the link before
    /// it returns, with no line from the worker.
    #[test]
    fn a_revoke_closes_the_link_at_once() {
        let (_dir, addr, shared, config) = issued_listener("revoke-now", true);
        issue(&config, "worker:lane-host", ISSUED, None);
        let (mut stream, mut reader, line) = link(&addr, ISSUED);
        assert!(line.contains("registered"), "{line}");
        let connection = held(&shared);
        let revoke = request(&["yard", "token", "revoke", "--identity", "worker:lane-host"]);
        let answer =
            server(&config, &shared).answer_from(&revoke, crate::service::actor::own_uid());
        assert!(
            matches!(answer, crate::service::server::Response::Ok(_)),
            "{answer:?}"
        );
        assert!(!connection.alive(), "closed before the revoke returned");
        refused_and_closed(&mut reader, "refusal at the revoke");
        stream.write_all(finished("t-1-check-1-1").as_bytes()).ok();
        assert!(!connection.has_finished("t-1-check-1-1"));
        gone(&shared);
    }

    /// A worker's `finished` raises the dispatcher's wake, so the next tick
    /// need not wait out `tick_secs` (pipeline.md, "Tick cadence").
    #[test]
    fn a_finished_wakes_the_dispatcher() {
        let (_dir, addr, shared, config) = issued_listener("finished-wakes", true);
        issue(&config, "worker:lane-host", ISSUED, None);
        let (mut stream, mut reader, line) = link(&addr, ISSUED);
        assert!(line.contains("registered"), "{line}");
        stream.write_all(beat(1).as_bytes()).unwrap();
        assert!(reply(&mut reader, "ack").contains("heartbeat_ack"));
        let connection = held(&shared);
        assert!(!shared.wake.raised(), "a heartbeat wakes nothing");

        let finished = finished("t-1-check-1-1");
        stream
            .write_all(format!("{finished}{}", beat(2)).as_bytes())
            .unwrap();
        // The heartbeat after it is answered once the finished is taken.
        assert!(reply(&mut reader, "ack").contains("heartbeat_ack"));
        assert!(connection.has_finished("t-1-check-1-1"));
        assert!(shared.wake.raised());
    }

    /// A `register` in a deploy orders nothing and ends no job, since a store
    /// restored from before the deploy would not know of it. Once the deploy
    /// is confirmed the link is closed, so that the worker registers again
    /// and its jobs are taken as at any start (docs/design/worker.md, 9a).
    #[test]
    fn a_register_in_a_deploy_ends_and_stops_no_job_until_it_is_confirmed() {
        let (_dir, addr, shared, config) = issued_listener("deploy-register", true);
        issue(&config, "worker:lane-host", ISSUED, None);
        let store = store_of(&config);
        let id = crate::store::testing::ticket(&store, "Build the widget", &[]).id;
        let run = store.start_run(id, "lane-host").unwrap();
        let job = store
            .new_job(run, id, crate::ports::job_runner::JobKind::Build)
            .unwrap();
        store.set_job_handle(job.id, &job.key).unwrap();
        let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
        store
            .deploy_step(deploy.id, crate::store::DeployStep::Workers)
            .unwrap();
        shared.lock().awaiting.insert("lane-host".to_string());
        // The job died with its supervisor, and another is of no ticket.
        let entry = |key: &str, state| JobEntry {
            key: key.to_string(),
            state,
            tools: None,
        };
        let jobs = vec![
            entry(&job.key, JobDirState::Lost),
            entry("t-99-build-1-1", JobDirState::Running),
        ];
        let stop_of = |line: &str| match serde_json::from_str::<Message>(line).unwrap() {
            Message::Registered { stop, .. } => stop,
            other => panic!("{other:?}"),
        };
        let ended = || store.jobs(id).unwrap()[0].ended_at.is_some();

        let (_stream, mut reader, line) = link_with(&addr, ISSUED, jobs.clone());
        assert_eq!(stop_of(&line), Vec::<String>::new());
        held(&shared);
        // Nothing follows the answer: no cancel, no removal, no ask for a
        // result.
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut more = String::new();
        assert!(reader.read_line(&mut more).is_err(), "{more}");
        assert!(!ended());
        assert!(shared.lock().awaiting.contains("lane-host"));

        store.confirm_deploy(deploy.id).unwrap();
        shared.workers.close_deferred();
        gone(&shared);
        let (_stream, mut reader, line) = link_with(&addr, ISSUED, jobs);
        assert_eq!(stop_of(&line), ["t-99-build-1-1"]);
        // The lost job is taken up: what is left of it is stopped first.
        let mut order = String::new();
        reader.read_line(&mut order).unwrap();
        assert!(order.contains(&job.key), "{order}");
        // A link made after the deploy is not closed again.
        shared.workers.close_deferred();
        assert!(shared.workers.get("lane-host").is_some());
    }

    /// A connection to a socket pair: yardd's end, for [`Connection`], and the
    /// worker's end, read to the end once yardd closes it.
    fn pair() -> (
        Arc<Connection>,
        TcpStream,
        Arc<std::sync::atomic::AtomicBool>,
    ) {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let worker = TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
        let (yardd, _) = tcp.accept().unwrap();
        let connection = Arc::new(Connection::new("lane-host", yardd));
        let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let seen = live.clone();
        connection.set_token_check(Arc::new(move || seen.load(Ordering::SeqCst)));
        (connection, worker, live)
    }

    /// A revoke that commits while a `finished` is being handled leaves the
    /// whole effect recorded before it commits: its commit runs with the
    /// connection's gate held, so the line in flight ends first, and the
    /// line after it is not taken.
    #[test]
    fn a_revoke_waits_for_a_finished_in_flight_and_commits_after_it() {
        let (connection, _worker, live) = pair();
        let workers = Arc::new(crate::ports::job_runner::remote::Workers::default());
        assert!(workers.insert(connection.clone()));
        let key = "t-1-check-1-1";
        let message: Message = serde_json::from_str(finished(key).trim()).unwrap();
        let (started, in_flight) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let taking = {
            let connection = connection.clone();
            std::thread::spawn(move || {
                connection.gated(|| {
                    started.send(()).unwrap();
                    released.recv().unwrap();
                    connection.receive(message);
                })
            })
        };
        in_flight.recv().unwrap();
        let revoking = {
            let (workers, connection, live) = (workers.clone(), connection.clone(), live.clone());
            std::thread::spawn(move || {
                workers.revoking(|| {
                    // The commit runs under the gate, after the line.
                    assert!(connection.gate_held(), "committed without the gate");
                    let recorded = connection.has_finished(key);
                    live.store(false, Ordering::SeqCst);
                    recorded
                })
            })
        };
        release.send(()).unwrap();
        assert_eq!(taking.join().unwrap(), Some(()));
        assert!(
            revoking.join().unwrap(),
            "the revoke committed before the line was recorded"
        );
        assert!(!connection.alive(), "closed before the revoke returned");
        // A line after the revoke is not taken.
        let after: Message = serde_json::from_str(finished("t-1-check-1-2").trim()).unwrap();
        assert_eq!(connection.gated(|| connection.receive(after)), None);
        assert!(!connection.has_finished("t-1-check-1-2"));
    }

    /// A connection that starts its registration while a revoke is between
    /// its snapshot and its commit waits for the revoke, so it checks its
    /// token after the commit: it is never left out of the revoke's gates
    /// with a token the commit killed.
    #[test]
    fn a_registration_starting_during_a_revoke_waits_for_its_commit() {
        let (connection, _worker, live) = pair();
        let workers = Arc::new(crate::ports::job_runner::remote::Workers::default());
        let (in_commit, committing) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let revoking = {
            let (workers, live) = (workers.clone(), live.clone());
            std::thread::spawn(move || {
                workers.revoking(|| {
                    in_commit.send(()).unwrap();
                    released.recv().unwrap();
                    live.store(false, Ordering::SeqCst);
                })
            })
        };
        committing.recv().unwrap();
        let (joined, registered) = std::sync::mpsc::channel();
        let registering = {
            let (workers, connection) = (workers.clone(), connection.clone());
            std::thread::spawn(move || {
                let _pending = workers.register_pending(&connection);
                joined.send(()).unwrap();
            })
        };
        assert!(
            registered
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "joined the registration while a revoke was between snapshot and commit"
        );
        release.send(()).unwrap();
        revoking.join().unwrap();
        registered.recv().unwrap();
        registering.join().unwrap();
        // It checks its token after the commit: the token is dead.
        assert_eq!(connection.gated(|| ()), None);
    }

    /// A revoke racing an order leaves the order written before the revoke
    /// returned, or no order: whichever won, the worker reads at most one
    /// order and then `refused`, and a later order is never written.
    #[test]
    fn a_revoke_racing_an_order_leaves_the_order_or_nothing() {
        use std::io::Read;
        for round in 0..20 {
            let (connection, mut worker, live) = pair();
            let workers = Arc::new(crate::ports::job_runner::remote::Workers::default());
            assert!(workers.insert(connection.clone()));
            let start = Arc::new(std::sync::Barrier::new(2));
            let ordering = {
                let (connection, start) = (connection.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    connection.call(|id| Message::Cancel {
                        id,
                        key: "t-1-check-1-1".to_string(),
                        kind: JobKind::Check,
                    })
                })
            };
            start.wait();
            workers.revoking(|| live.store(false, Ordering::SeqCst));
            // The revoke returned: the link is closed, and an order now is
            // refused before a byte is written.
            assert!(!connection.alive(), "round {round}: still open");
            let late = connection.call(|id| Message::Cancel {
                id,
                key: "t-1-check-1-2".to_string(),
                kind: JobKind::Check,
            });
            assert!(late.is_err(), "round {round}: {late:?}");
            let first = ordering.join().unwrap();
            let mut seen = String::new();
            worker.read_to_string(&mut seen).unwrap();
            let orders = seen.matches("\"type\":\"cancel\"").count();
            assert!(orders <= 1, "round {round}: {seen}");
            assert!(!seen.contains("t-1-check-1-2"), "round {round}: {seen}");
            // An order that was not written failed its call.
            if orders == 0 {
                assert!(first.is_err(), "round {round}: {first:?}");
            }
            assert_eq!(seen.matches("refused").count(), 1, "round {round}: {seen}");
        }
    }

    /// An order for a host whose token expired is not sent: the call fails
    /// and the link closes. The token's life ends by the store's own expiry,
    /// set past, not by waiting on the clock.
    #[test]
    fn an_order_to_a_host_whose_token_expired_is_not_sent() {
        let (_dir, addr, shared, config) = issued_listener("expired", true);
        let id = issue(&config, "worker:lane-host", ISSUED, Some(30 * DAY));
        let (_stream, mut reader, line) = link(&addr, ISSUED);
        assert!(line.contains("registered"), "{line}");
        let connection = held(&shared);
        store_of(&config).expire_now(id).unwrap();
        assert_eq!(
            token_state(&store_of(&config), "lane-host").unwrap(),
            Some(TokenState::Expired)
        );
        let answer = connection.call(|id| Message::Cancel {
            id,
            key: "t-1-check-1-1".to_string(),
            kind: JobKind::Check,
        });
        assert!(
            matches!(answer, Err(crate::ports::PortError::HostDown { .. })),
            "{answer:?}"
        );
        refused_and_closed(&mut reader, "refusal in place of the order");
        gone(&shared);
    }

    /// A call with the rotated token, before the worker registers with it,
    /// revokes the old one: the link on the old one closes and a register
    /// with the new one is accepted.
    #[test]
    fn a_call_with_the_rotated_token_closes_the_old_link() {
        let (_dir, addr, shared, config) = issued_listener("rotated", true);
        let old = issue(&config, "worker:lane-host", ISSUED, Some(30 * DAY));
        let (_stream, mut reader, line) = link(&addr, ISSUED);
        assert!(line.contains("registered"), "{line}");
        let next = "yard_worker_lane-host-rotated-token-for-tests";
        let new = crate::store::NewToken {
            identity: "worker:lane-host".to_string(),
            hash: super::super::actor::hash(next),
            scope: serde_json::json!({}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        store_of(&config)
            .rotate_token(old, &new, "worker:lane-host")
            .unwrap()
            .unwrap();
        let mut gone_ = || false;
        let (taken, ..) = server(&config, &shared).answer_bearer(
            &request(&["yard", "status"]),
            next,
            "127.0.0.1",
            &mut gone_,
        );
        assert!(taken);
        refused_and_closed(&mut reader, "refusal after the rotated token's use");
        gone(&shared);
        assert!(register_now(&addr, "lane-host", next).contains("registered"));
    }

    /// `yard status` gives each worker host's token one line and a
    /// `worker_token` field: not issued, under seven days left, expired, and
    /// nothing with more left.
    #[test]
    fn status_says_how_each_worker_host_s_token_stands() {
        let (_dir, _addr, shared, config) = issued_listener("status", true);
        let clock: Arc<dyn crate::ports::clock::Clock> = Arc::new(SystemClock);
        let host = |value: &serde_json::Value| {
            value["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|host| host["name"] == "lane-host")
                .unwrap()["worker_token"]
                .clone()
        };
        let (value, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
        assert!(
            text.contains("worker token not issued: its pushes are refused"),
            "{text}"
        );
        assert_eq!(host(&value), serde_json::json!({"state": "not_issued"}));

        let id = issue(
            &config,
            "worker:lane-host",
            ISSUED,
            Some(3 * DAY + 60 * 60 * 1000),
        );
        let (value, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
        assert!(text.contains("worker token expires in 3 days"), "{text}");
        assert_eq!(
            host(&value),
            serde_json::json!({"state": "expires_soon", "days": 3})
        );

        store_of(&config)
            .revoke_tokens(&crate::store::Revoke::Id(id), "admin")
            .unwrap();
        let (value, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
        assert!(
            text.contains(
                "worker token expired: issue a new one with `yard token issue --identity \
                 worker:lane-host` and write it to the worker's `token_file`"
            ),
            "{text}"
        );
        assert_eq!(host(&value), serde_json::json!({"state": "expired"}));

        issue(
            &config,
            "worker:lane-host",
            "yard_worker_lane-host-long-lived-token",
            Some(30 * DAY),
        );
        let (value, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
        assert!(!text.contains("worker token"), "{text}");
        assert_eq!(host(&value), serde_json::Value::Null);
    }

    /// A replacement the worker never used (its reply was lost, or `.next`
    /// was not written) does not hide the warning of the token it holds, nor
    /// the expiry of that token.
    #[test]
    fn an_unused_replacement_does_not_hide_the_held_tokens_state() {
        let (_dir, _addr, _shared, config) = issued_listener("unused-replacement", true);
        let old = issue(
            &config,
            "worker:lane-host",
            ISSUED,
            Some(3 * DAY + 60 * 60 * 1000),
        );
        let next = crate::store::NewToken {
            identity: "worker:lane-host".to_string(),
            hash: super::super::actor::hash("yard_worker_lane-host-unused-replacement"),
            scope: serde_json::json!({}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: Some(crate::types::Timestamp(
                store_of(&config).now().0 + 30 * DAY,
            )),
        };
        let store = store_of(&config);
        store
            .rotate_token(old, &next, "worker:lane-host")
            .unwrap()
            .unwrap();
        assert_eq!(
            token_state(&store, "lane-host").unwrap(),
            Some(TokenState::ExpiresSoon { days: 3 })
        );
        store.expire_now(old).unwrap();
        assert_eq!(
            token_state(&store, "lane-host").unwrap(),
            Some(TokenState::Expired)
        );
    }

    /// Identities 6: the review worker registers with `scope.review` and a
    /// `worker:review` token from the store, and only once review trust is
    /// on; it connects as the host `worker:review`. A lane host's token
    /// with `scope.review` is refused.
    #[test]
    fn the_review_worker_registers_with_its_scope_only_after_trust_on() {
        let (dir, addr) = listening("review-untrusted", TOKEN);
        let token = review_token(&dir, &addr);
        let answer = register_review(&addr, &token);
        assert!(answer.contains("trust-on"), "{answer}");
        let _ = std::fs::remove_dir_all(&dir);

        let dir = crate::testing::temp_path("listen-review");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let shared = Arc::new(Shared::new(1));
        let listener = serving(config(&dir, &addr, TOKEN).into(), shared.clone());
        std::thread::spawn(move || listener.serve(tcp));
        let store = Store::open_configured(&config(&dir, &addr, TOKEN), Arc::new(SystemClock));
        store.unwrap().trust_reviews("admin").unwrap();
        let answer = register_review(&addr, TOKEN);
        assert_eq!(answer, "{\"type\":\"refused\",\"reason\":\"refused\"}\n");
        let token = review_token(&dir, &addr);
        let answer = register_review(&addr, &token);
        assert!(answer.contains("registered"), "{answer}");
        assert!(answer.contains("\"stop\":[]"), "{answer}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// worker.md section 6a: after a restart the review worker registers with
    /// a review running and another pending; each holds a job slot before
    /// the connection is anyone's to call through, so no review is admitted
    /// beside them. An unfinished review it does not list holds none.
    #[test]
    fn the_review_worker_s_listed_jobs_hold_job_slots_before_it_is_connected() {
        let dir = crate::testing::temp_path("listen-review-jobs");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let shared = Arc::new(Shared::new(1));
        let listener = serving(config(&dir, &addr, TOKEN).into(), shared.clone());
        std::thread::spawn(move || listener.serve(tcp));
        let store =
            Store::open_configured(&config(&dir, &addr, TOKEN), Arc::new(SystemClock)).unwrap();
        store.trust_reviews("admin").unwrap();
        let id = crate::store::testing::ticket(&store, "t", &[]).id;
        let run = store.start_run(id, "lane-host").unwrap();
        let mut keys = Vec::new();
        for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
            let job = store.new_job(run, id, kind).unwrap();
            let head = crate::types::CommitSha("c1".to_string());
            store.order_review(&job.key, &head).unwrap();
            keys.push(job.key);
        }
        let token = review_token(&dir, &addr);
        let entry = |key: &String, state| JobEntry {
            key: key.clone(),
            state,
            tools: None,
        };
        let register = Message::Register {
            host: "review".to_string(),
            token,
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("review"),
            guards: Some(Vec::new()),
            update: None,
            // The third is not listed: the worker has no such job.
            jobs: vec![
                entry(&keys[0], JobDirState::Running),
                entry(&keys[1], JobDirState::Pending),
            ],
            pinned: false,
            tools: None,
            scope: crate::worker::protocol::Scope { review: true },
        };
        let mut stream = connect(&addr);
        stream.write_all(register.line().as_bytes()).unwrap();
        let line = reply(
            &mut BufReader::new(stream.try_clone().unwrap()),
            "answer to the register",
        );
        assert!(line.contains("registered"), "{line}");
        // The connection is inserted after the slots are held.
        wait_until("the review worker to be in the table", || {
            shared.workers.get(REVIEW_WORKER).is_some()
        });
        // The version its `register` gave, which `yard settings` prints.
        let connection = shared.workers.get(REVIEW_WORKER).unwrap();
        assert_eq!(connection.version().as_deref(), Some(VERSION));
        let slots = shared.slots(REVIEW_WORKER);
        assert_eq!(slots.jobs_in_use(), 2);
        assert_eq!(slots.job_tickets(), std::collections::BTreeSet::from([id]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Identities 6: the review worker's token is checked at every message,
    /// not only at register. Revoked while the connection is live, the next
    /// message is answered `refused`, never acked, and the connection leaves
    /// the table, so what it sent does not reach the conductor.
    #[test]
    fn a_review_token_revoked_while_connected_ends_the_connection() {
        let dir = crate::testing::temp_path("listen-revoked");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let shared = Arc::new(Shared::new(1));
        let listener = serving(config(&dir, &addr, TOKEN).into(), shared.clone());
        std::thread::spawn(move || listener.serve(tcp));
        let store =
            Store::open_configured(&config(&dir, &addr, TOKEN), Arc::new(SystemClock)).unwrap();
        store.trust_reviews("admin").unwrap();
        let token = review_token(&dir, &addr);
        let mut stream = connect(&addr);
        let register = Message::Register {
            host: "review".to_string(),
            token,
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("review"),
            guards: Some(Vec::new()),
            update: None,
            jobs: Vec::new(),
            pinned: false,
            tools: None,
            scope: crate::worker::protocol::Scope { review: true },
        };
        stream.write_all(register.line().as_bytes()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let line = reply(&mut reader, "answer to the register");
        assert!(line.contains("registered"), "{line}");
        let beat = |seq| Message::Heartbeat {
            seq,
            running: 0,
            gauges: None,
            guards: None,
        };
        // Live: acked.
        stream.write_all(beat(1).line().as_bytes()).unwrap();
        let line = reply(&mut reader, "heartbeat_ack to the live heartbeat");
        assert!(line.contains("heartbeat_ack"), "{line}");
        assert!(shared.workers.get(REVIEW_WORKER).is_some());

        store
            .revoke_tokens(&crate::store::Revoke::Identity(REVIEW_WORKER), "admin")
            .unwrap();
        stream.write_all(beat(2).line().as_bytes()).unwrap();
        let mut line = reply(&mut reader, "refusal of the revoked token's heartbeat");
        assert!(line.contains("refused"), "{line}");
        assert!(!line.contains("heartbeat_ack"), "{line}");
        line.clear();
        assert_eq!(reader.read_line(&mut line).unwrap(), 0, "{line}");
        wait_until("the revoked connection to leave the table", || {
            shared.workers.get(REVIEW_WORKER).is_none()
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_register_stops_a_job_of_no_ticket_but_not_a_running_activation_or_helper() {
        let stop = stopped_of(
            "activation-keep",
            &[
                "t-0-activation-1000-9",
                "t-0-helper-1000-4",
                "t-0-build-1000-1",
            ],
        );
        assert_eq!(stop, ["t-0-build-1000-1"]);
    }

    #[test]
    fn a_worker_that_registers_closes_its_hosts_build_slots_until_its_capacity() {
        let dir = crate::testing::temp_path("listen-slots");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let shared = Arc::new(Shared::new(1));
        shared.slots("lane-host").set_cap(1);
        let listener = serving(config(&dir, &addr, TOKEN).into(), shared.clone());
        std::thread::spawn(move || listener.serve(tcp));
        // The answer comes after the slots close, so the cap is 0 by now.
        let answer = register_now(&addr, "lane-host", TOKEN);
        assert!(answer.contains("registered"), "{answer}");
        assert_eq!(shared.slots("lane-host").cap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_endless_first_line_is_cut_off_before_it_is_buffered() {
        let (dir, addr) = listening("endless", TOKEN);
        let mut stream = TcpStream::connect(&addr).unwrap();
        let chunk = vec![b'x'; 1 << 20];
        let written = (0..128).try_for_each(|_| stream.write_all(&chunk));
        assert!(written.is_err(), "yardd took 128 MiB with no newline");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refusal_before_the_token_is_proven_says_only_refused() {
        let (dir, addr) = listening("refusals", TOKEN);
        let known = register_now(&addr, "lane-host", "a-wrong-token");
        let unknown = register_now(&addr, "no-such-host", "a-wrong-token");
        assert_eq!(known, "{\"type\":\"refused\",\"reason\":\"refused\"}\n");
        assert_eq!(known, unknown);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_or_short_token_file_accepts_no_token() {
        let (dir, addr) = listening("empty-token", "\n");
        let answer = register_now(&addr, "lane-host", "");
        assert_eq!(answer, "{\"type\":\"refused\",\"reason\":\"refused\"}\n");
        let short = config(&dir, "127.0.0.1:1", "short\n");
        let store = store_of(&short);
        let error = check_tokens(&short, &store).unwrap_err();
        assert!(error.contains("at least 32"), "{error}");
        let long = config(&dir, "127.0.0.1:1", &format!("{TOKEN}\n"));
        assert_eq!(check_tokens(&long, &store_of(&long)), Ok(()));
        // Once the host has an issued row the file is not read for it.
        std::fs::write(dir.join("yardd.token"), "short\n").unwrap();
        issue(&short, "worker:lane-host", ISSUED, None);
        assert_eq!(check_tokens(&short, &store), Ok(()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn peers_whose_token_is_being_checked_still_count_against_the_cap() {
        let dir = crate::testing::temp_path("listen-fifo");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let mut config = config(&dir, &addr, TOKEN);
        // A token file that is a FIFO with no writer: each check blocks
        // reading it.
        let fifo = dir.join("slow.token");
        let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        config.hosts.get_mut("lane-host").unwrap().worker_token = Some(fifo);
        let listener = serving(config.into(), Arc::new(Shared::new(1)));
        let open = Arc::new(AtomicUsize::new(0));
        let counting = open.clone();
        std::thread::spawn(move || listener.serve_counting(tcp, counting));
        let message = Message::Register {
            host: "lane-host".to_string(),
            token: TOKEN.to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("worktrees"),
            guards: Some(Vec::new()),
            update: None,
            jobs: Vec::new(),
            pinned: false,
            tools: None,
            scope: Default::default(),
        };
        let checking: Vec<TcpStream> = (0..MAX_UNREGISTERED)
            .map(|_| {
                let mut stream = TcpStream::connect(&addr).unwrap();
                stream.write_all(message.line().as_bytes()).unwrap();
                stream
            })
            .collect();
        wait_until(
            "the listener to take a place for every checked peer",
            || open.load(Ordering::SeqCst) == MAX_UNREGISTERED,
        );
        let started = Instant::now();
        let mut over = TcpStream::connect(&addr).unwrap();
        over.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut byte = [0_u8; 1];
        assert!(matches!(over.read(&mut byte), Ok(0) | Err(_)));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "a peer over the cap was admitted"
        );
        drop(checking);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_place_is_freed_only_after_its_connection_is_shut() {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut peer = TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
        let (stream, _) = tcp.accept().unwrap();
        let open = Arc::new(AtomicUsize::new(1));
        let place = Unregistered {
            open: open.clone(),
            stream: Some(stream.try_clone().unwrap()),
        };
        drop(place);
        assert_eq!(open.load(Ordering::SeqCst), 0);
        // `stream` is still held here, yet the peer sees the end.
        peer.set_read_timeout(Some(wait::bound())).unwrap();
        let mut byte = [0_u8; 1];
        assert_eq!(peer.read(&mut byte).unwrap(), 0);
        drop(stream);
    }

    #[test]
    fn a_failed_reservation_is_tried_again_while_the_connection_lives() {
        let tries = Cell::new(0);
        let done = retry_while(
            || true,
            Duration::ZERO,
            "reserving",
            || {
                tries.set(tries.get() + 1);
                match tries.get() {
                    1 => Err("a transient error"),
                    _ => Ok(()),
                }
            },
        );
        assert!(done);
        assert_eq!(tries.get(), 2);
    }

    #[test]
    fn a_reservation_stops_trying_once_the_connection_is_gone() {
        let tries = Cell::new(0);
        let alive = || tries.get() < 3;
        let done = retry_while(alive, Duration::ZERO, "reserving", || {
            tries.set(tries.get() + 1);
            Err("still failing")
        });
        assert!(!done);
        assert_eq!(tries.get(), 3);
    }

    /// The review worker's connection, registered and with its capacity
    /// sent, as a stream to write its answers to and a reader of yardd's
    /// calls.
    fn review_worker(
        addr: &str,
        token: &str,
        shared: &Shared,
    ) -> (TcpStream, BufReader<TcpStream>) {
        let mut stream = connect(addr);
        let message = Message::Register {
            host: "review".to_string(),
            token: token.to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("clones"),
            worktrees: PathBuf::from("review"),
            guards: Some(Vec::new()),
            update: None,
            jobs: Vec::new(),
            pinned: false,
            tools: None,
            scope: crate::worker::protocol::Scope { review: true },
        };
        stream.write_all(message.line().as_bytes()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let line = reply(&mut reader, "answer to the register");
        assert!(line.contains("registered"), "{line}");
        let capacity = Message::Capacity {
            lanes: None,
            builds: None,
            jobs: None,
            repos: Vec::new(),
            only_marked: false,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
            os: None,
            split: false,
        };
        stream.write_all(capacity.line().as_bytes()).unwrap();
        wait_until(
            "the review worker to be connected with its capacity",
            || {
                shared
                    .workers
                    .get(REVIEW_WORKER)
                    .is_some_and(|connection| connection.capacity().is_some())
            },
        );
        (stream, reader)
    }

    /// yardd's next call on the review worker's connection.
    fn call_of(reader: &mut BufReader<TcpStream>) -> Message {
        loop {
            match read_message(reader, MAX_LINE).unwrap() {
                Some(Message::HeartbeatAck { .. }) => continue,
                Some(message) => return message,
                None => panic!("yardd closed the review worker's connection"),
            }
        }
    }

    fn answer(stream: &mut TcpStream, message: &Message) {
        stream.write_all(message.line().as_bytes()).unwrap();
    }

    /// Identities 21: a job's receipt is written only by yardd's handler of
    /// the review worker's own answer, a `started`, a `find` with a handle or
    /// a `result`, when its nonce and head are the job row's; each is driven
    /// through the review worker's runner as a pass drives it, and no row is
    /// written by hand. No receipt, no token and no count: for a job reserved
    /// and never sent, before the worker's answer, for a `started` replayed
    /// from an earlier launch, for a `find` that answers for an earlier order
    /// or an earlier head, and for a launch whose answer never came before
    /// yardd's connection dropped, until the next connection's `find` gives
    /// it. A job that ended meanwhile gets its receipt from the `result`, and
    /// its `review.done` then counts.
    #[test]
    fn a_receipt_comes_only_from_the_review_workers_matching_answer() {
        use crate::ports::job_runner::remote::{RemoteJobRunner, no_lane_token, order_review_in};
        use crate::ports::job_runner::{JobHandle, JobOutput, JobRunner, JobSpec, JobState};
        use crate::store::{REVIEW_RECEIPT_REFUSED, Receipt};
        use crate::types::{CommitSha, Tier};
        use crate::worker::protocol::Ended;

        let dir = crate::testing::temp_path("receipts");
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let mut config = config(&dir, &addr, TOKEN);
        config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let shared = Arc::new(Shared::new(1));
        let listener = serving(config.clone().into(), shared.clone());
        std::thread::spawn(move || listener.serve(tcp));
        let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
        store.trust_reviews("admin").unwrap();
        let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
        let repo = store.ticket(ticket).unwrap().repo;
        let run = store.start_run(ticket, "lane-host").unwrap();
        let token = review_token(&dir, &addr);
        let (mut stream, mut reader) = review_worker(&addr, &token, &shared);

        let tokens = TokenCache::default();
        let policy = crate::cli::live_ports(&config, Path::new("yard"), Some(&repo), &tokens)
            .unwrap()
            .jobs;
        let runner = RemoteJobRunner {
            workers: shared.workers.clone(),
            host: REVIEW_WORKER.to_string(),
            lane_token: no_lane_token(),
            policy,
            review: Some(repo.clone()),
            order_review: Some(order_review_in(&config)),
            send_mid_run: true,
        };
        let head = "0123456789abcdef";
        let spec = |kind: JobKind| JobSpec {
            edit: false,
            command: None,
            models: None,
            quota: Default::default(),
            head: Some(CommitSha(head.to_string())),
            builds: None,
            ticket,
            ticket_kind: crate::store::TicketKind::Task,
            kind,
            worktree: dir.join("lane"),
            brief: "Review it.".to_string(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: Tier::Normal,
            repair: None,
            conflict: None,
            merge_review: None,
            docs: String::new(),
            activation: None,
            not_harness: Vec::new(),
            token: None,
            slot: None,
            lane: Default::default(),
            token_limit: None,
            build_only: false,
            failed_first: Vec::new(),
        };
        let receipt = |key: &str| -> Option<Receipt> { store.review_receipt_of(key).unwrap() };
        let granted = |key: &str| store.review_grant(&repo, Some(key)).unwrap().is_ok();
        let refusals = || {
            store
                .events(ticket)
                .unwrap()
                .into_iter()
                .filter(|row| row.name == REVIEW_RECEIPT_REFUSED)
                .map(|row| row.payload["key"].as_str().unwrap_or_default().to_string())
                .collect::<Vec<_>>()
        };
        let found = |handle: &str, nonce: &str, at: &str| serde_json::json!({"handle": handle, "nonce": nonce, "head": at});

        // A job reserved and never sent has no receipt and gets no token.
        let reserved = store.new_job(run, ticket, JobKind::Review).unwrap();
        assert!(receipt(&reserved.key).is_none());
        assert!(!granted(&reserved.key));

        // A `started` no launch on this connection asked for: refused.
        let unknown = format!("{ticket}-review-5-5");
        let stray = Message::Started {
            id: 900,
            key: unknown.clone(),
            handle: unknown.clone(),
            tools: None,
            nonce: Some("00".to_string()),
            head: Some(head.to_string()),
        };
        answer(&mut stream, &stray);
        wait_until("the stray started to be refused", || {
            refusals().contains(&unknown)
        });
        assert!(receipt(&unknown).is_none());

        // A launch: no receipt before the answer, one from the `started`.
        let launched = store.new_job(run, ticket, JobKind::Review).unwrap();
        let nonce = std::thread::scope(|scope| {
            let start = scope.spawn(|| runner.start(&launched.key, &spec(JobKind::Review)));
            let Message::Find { id, .. } = call_of(&mut reader) else {
                panic!("no find first");
            };
            let null = serde_json::Value::Null;
            answer(&mut stream, &Message::Reply { id, ok: null });
            let Message::Launch { id, key, order, .. } = call_of(&mut reader) else {
                panic!("no launch");
            };
            let review = order.review.unwrap();
            let nonce = review.nonce.unwrap();
            assert_eq!(review.commit.0, head);
            assert!(receipt(&key).is_none(), "a receipt before the answer");
            assert!(!granted(&key), "a token before the answer");
            let started = Message::Started {
                id,
                handle: key.clone(),
                key,
                tools: None,
                nonce: Some(nonce.clone()),
                head: Some(head.to_string()),
            };
            answer(&mut stream, &started);
            start.join().unwrap().unwrap();
            nonce
        });
        let written = receipt(&launched.key).expect("the started's receipt");
        assert_eq!(
            (written.head.0.as_str(), written.answer.as_str()),
            (head, "started")
        );
        assert!(written.connection.starts_with(REVIEW_WORKER));
        assert_eq!(nonce.len(), 32);
        assert!(granted(&launched.key));
        assert!(
            store
                .review_grant("example/other", Some(&launched.key))
                .unwrap()
                .is_err()
        );

        // A `started` replayed from an earlier launch carries that launch's
        // nonce: the start returns, and nothing is granted.
        let replayed = store.new_job(run, ticket, JobKind::Verify).unwrap();
        std::thread::scope(|scope| {
            let start = scope.spawn(|| runner.start(&replayed.key, &spec(JobKind::Verify)));
            let Message::Find { id, .. } = call_of(&mut reader) else {
                panic!("no find first");
            };
            let null = serde_json::Value::Null;
            answer(&mut stream, &Message::Reply { id, ok: null });
            let Message::Launch { id, key, .. } = call_of(&mut reader) else {
                panic!("no launch");
            };
            let started = Message::Started {
                id,
                handle: key.clone(),
                key,
                tools: None,
                nonce: Some(nonce.clone()),
                head: Some(head.to_string()),
            };
            answer(&mut stream, &started);
            start.join().unwrap().unwrap();
        });
        assert!(receipt(&replayed.key).is_none());
        assert!(!granted(&replayed.key));
        assert!(refusals().contains(&replayed.key));

        // A start that returns early on `find`: a job left from an earlier
        // order, then one for an earlier head, give none; the answer for
        // this order and head gives it.
        let early = store.new_job(run, ticket, JobKind::Behaviour).unwrap();
        let ordered = store
            .order_review(&early.key, &CommitSha(head.to_string()))
            .unwrap();
        for (nonce, at, receipted) in [
            ("an-earlier-order", head, false),
            (ordered.as_str(), "fedcba9876543210", false),
            (ordered.as_str(), head, true),
        ] {
            std::thread::scope(|scope| {
                let start = scope.spawn(|| runner.start(&early.key, &spec(JobKind::Behaviour)));
                let Message::Find { id, key } = call_of(&mut reader) else {
                    panic!("no find");
                };
                answer(
                    &mut stream,
                    &Message::Reply {
                        id,
                        ok: found(&key, nonce, at),
                    },
                );
                assert_eq!(start.join().unwrap().unwrap().0, early.key);
            });
            assert_eq!(receipt(&early.key).is_some(), receipted, "{nonce} {at}");
            assert_eq!(granted(&early.key), receipted, "{nonce} {at}");
        }

        // yardd's connection drops between a launch and its answer: no
        // receipt; the next connection's `find` gives it.
        let dropped = store.new_job(run, ticket, JobKind::Review).unwrap();
        let ended = store.new_job(run, ticket, JobKind::Review).unwrap();
        for job in [&dropped, &ended] {
            std::thread::scope(|scope| {
                let start = scope.spawn(|| runner.start(&job.key, &spec(JobKind::Review)));
                let Message::Find { id, .. } = call_of(&mut reader) else {
                    panic!("no find first");
                };
                let null = serde_json::Value::Null;
                answer(&mut stream, &Message::Reply { id, ok: null });
                let Message::Launch { .. } = call_of(&mut reader) else {
                    panic!("no launch");
                };
                stream.shutdown(std::net::Shutdown::Both).unwrap();
                assert!(start.join().unwrap().is_err());
            });
            assert!(receipt(&job.key).is_none());
            assert!(!granted(&job.key));
            wait_until("the dropped connection to go", || {
                shared.workers.get(REVIEW_WORKER).is_none()
            });
            (stream, reader) = review_worker(&addr, &token, &shared);
        }
        let nonce_of = |key: &str| store.review_order_of(key).unwrap().unwrap().0;
        for no_handle in [
            serde_json::Value::Null,
            serde_json::json!(false),
            serde_json::json!({}),
        ] {
            // A `find` with the right nonce and head but no job (a null or a non-string handle)
            // is no positive answer: it writes no receipt.
            let kept = nonce_of(&dropped.key);
            std::thread::scope(|scope| {
                let start = scope.spawn(|| runner.start(&dropped.key, &spec(JobKind::Review)));
                let Message::Find { id, .. } = call_of(&mut reader) else {
                    panic!("no find");
                };
                let no_job = serde_json::json!({"handle": no_handle, "nonce": kept, "head": head});
                answer(&mut stream, &Message::Reply { id, ok: no_job });
                let Message::Launch { .. } = call_of(&mut reader) else {
                    panic!("no launch");
                };
                stream.shutdown(std::net::Shutdown::Both).unwrap();
                assert!(start.join().unwrap().is_err());
            });
            assert!(receipt(&dropped.key).is_none());
            assert!(!granted(&dropped.key));
            wait_until("the dropped connection to go", || {
                shared.workers.get(REVIEW_WORKER).is_none()
            });
            (stream, reader) = review_worker(&addr, &token, &shared);
        }
        // The launch above gave the order a new nonce.
        let kept = nonce_of(&dropped.key);
        std::thread::scope(|scope| {
            let start = scope.spawn(|| runner.start(&dropped.key, &spec(JobKind::Review)));
            let Message::Find { id, key } = call_of(&mut reader) else {
                panic!("no find");
            };
            answer(
                &mut stream,
                &Message::Reply {
                    id,
                    ok: found(&key, &kept, head),
                },
            );
            start.join().unwrap().unwrap();
        });
        assert_eq!(receipt(&dropped.key).unwrap().answer, "find");
        assert!(granted(&dropped.key));

        // The other ended while yardd was away: its `result` gives the
        // receipt, and its `review.done` then counts; one on another head
        // does not.
        let kept = nonce_of(&ended.key);
        std::thread::scope(|scope| {
            let handle = JobHandle(ended.key.clone());
            let wait = scope.spawn(move || runner.wait_for(&handle, wait::bound()));
            let Message::Result { id, .. } = call_of(&mut reader) else {
                panic!("no result");
            };
            let how = Ended {
                manifest: None,
                state: JobState::Succeeded,
                exit: "0".to_string(),
                log: "text".to_string(),
                tokens: None,
                usage: Default::default(),
                output: JobOutput::Review {
                    findings: Vec::new(),
                    blocks_main: Vec::new(),
                    notes: Vec::new(),
                },
                files: Vec::new(),
                cut: false,
            };
            let mut ok = serde_json::to_value(how).unwrap();
            ok["nonce"] = kept.clone().into();
            ok["head"] = head.into();
            answer(&mut stream, &Message::Reply { id, ok });
            assert_eq!(wait.join().unwrap().unwrap(), Some(JobState::Succeeded));
        });
        assert_eq!(receipt(&ended.key).unwrap().answer, "result");
        let record = |commit: &str| {
            serde_json::json!({
                "job": ended.id.0, "review": 1, "commit": commit, "findings": [],
                "by": REVIEW_WORKER,
            })
        };
        store
            .append_event(ticket, "review.done", &record(head))
            .unwrap();
        store
            .append_event(ticket, "review.done", &record("fedcba9876543210"))
            .unwrap();
        let counted: Vec<String> = store
            .counting(store.events(ticket).unwrap())
            .unwrap()
            .into_iter()
            .filter(|row| row.name == "review.done")
            .map(|row| row.payload["commit"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(counted, [head]);
        // Once yardd records the job's end, its token goes.
        store
            .finish_job(ended.id, JobState::Succeeded, "", None)
            .unwrap();
        assert!(!granted(&ended.key));
    }
}
