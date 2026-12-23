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
mod tests;
